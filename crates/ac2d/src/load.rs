//! How busy the threads that must keep pace with the audio are, and what they lost.
//!
//! A thread that falls behind the audio loses blocks however idle the rest of the host is,
//! so whole-host CPU use cannot show it: each real-time thread measures its own passes.
//! A pass costs its thread the clock reads at its wake and at its end, which it makes
//! anyway, and a few relaxed atomic operations, so the fan-out and the jobs can afford it
//! every pass; no lock, allocation or other syscall. The control thread reads and resets
//! the accumulators when the health meter ends a window ([`crate::health`]), off the
//! real-time threads.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::fanout::Queue;

/// Shares are kept in millionths so the worst of many can be found with an atomic max.
const PPM: f64 = 1e6;

fn to_ppm(share: f64) -> u64 {
    (share * PPM).round().clamp(0.0, u64::MAX as f64) as u64
}

fn from_ppm(ppm: u64) -> f64 {
    ppm as f64 / PPM
}

/// The instant pass marks count from, so a mark fits one atomic word.
fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

/// `t` as a pass mark: nanoseconds since [`origin`], plus one so that no mark is [`IDLE`].
fn mark(t: Instant) -> u64 {
    u64::try_from(t.saturating_duration_since(origin()).as_nanos())
        .unwrap_or(u64::MAX - 1)
        .saturating_add(1)
}

/// No pass under way.
const IDLE: u64 = 0;

/// One thread's passes since they were last read.
///
/// A pass's busy time goes to the window it falls in, not whole to the window it ends in:
/// a pass longer than a window would otherwise read as idle windows, then as one window
/// several times busier than its wall time. The thread marks the instant its pass began;
/// a read credits the time from that mark to the read and moves the mark there; the pass's
/// end adds only what follows the mark. Each moves the mark with one atomic swap or
/// compare-and-swap, so every piece of the pass is credited by exactly one of the two.
#[derive(Debug, Default)]
pub(crate) struct PassMeter {
    busy_ns: AtomicU64,
    /// Up to where the pass under way is credited ([`mark`]); [`IDLE`] between passes.
    counted_to: AtomicU64,
    /// Passes ended since the last read.
    passes: AtomicU64,
    /// The longest pass as a share of its budget, plus one: 0 is no pass with a budget, so
    /// a pass with a budget that took no time still reads as 0 rather than as none.
    peak_ppm: AtomicU64,
}

impl PassMeter {
    /// The thread woke for a pass at `at`.
    pub(crate) fn begin(&self, at: Instant) {
        self.counted_to.store(mark(at), Ordering::Relaxed);
    }

    /// The pass begun at `began` ended at `ended`, with `budget` to do it in before it falls
    /// behind; `None` when it had no such budget (its time still counts busy).
    pub(crate) fn end(&self, began: Instant, ended: Instant, budget: Option<Duration>) {
        let from = self.counted_to.swap(IDLE, Ordering::Relaxed);
        if from != IDLE {
            self.busy_ns
                .fetch_add(mark(ended).saturating_sub(from), Ordering::Relaxed);
        }
        self.passes.fetch_add(1, Ordering::Relaxed);
        let busy = ended.saturating_duration_since(began);
        if let Some(b) = budget.filter(|b| !b.is_zero()) {
            let ppm = to_ppm(busy.as_secs_f64() / b.as_secs_f64()).saturating_add(1);
            self.peak_ppm.fetch_max(ppm, Ordering::Relaxed);
        }
    }

    /// A whole pass, begun at `began` and ended at `ended`.
    #[cfg(test)]
    pub(crate) fn pass(&self, began: Instant, ended: Instant, budget: Option<Duration>) {
        self.begin(began);
        self.end(began, ended, budget);
    }

    /// Busy time up to `now` and the longest pass's share of its budget since the last
    /// take, both started again; `None` when no pass ran (none ended, none under way).
    pub(crate) fn take(&self, now: Instant) -> Option<(Duration, Option<f64>)> {
        let to = mark(now);
        let running = self
            .counted_to
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |m| {
                (m != IDLE && m < to).then_some(to)
            });
        if let Ok(from) = running {
            self.busy_ns.fetch_add(to - from, Ordering::Relaxed);
        }
        let under_way = self.counted_to.load(Ordering::Relaxed) != IDLE;
        let busy = Duration::from_nanos(self.busy_ns.swap(0, Ordering::Relaxed));
        let passes = self.passes.swap(0, Ordering::Relaxed);
        let peak = match self.peak_ppm.swap(0, Ordering::Relaxed) {
            0 => None,
            p => Some(from_ppm(p - 1)),
        };
        (passes > 0 || under_way).then_some((busy, peak))
    }
}

/// `busy` as a share of the wall time `wall` it was measured over; `None` over no time.
/// One thread cannot be busy for longer than the wall time: what a reading has past it is
/// the read's own clock running ahead of the thread's last mark by microseconds, so it is
/// cut at 1.0.
pub(crate) fn busy_share(busy: Duration, wall: Duration) -> Option<f64> {
    (!wall.is_zero()).then(|| (busy.as_secs_f64() / wall.as_secs_f64()).min(1.0))
}

/// What one stream's fan-out and its jobs report, shared between the fan-out thread, the
/// jobs and the control thread.
#[derive(Debug)]
pub(crate) struct FanoutLoad {
    /// Every accumulator starts empty here: the first window runs from it.
    pub(crate) opened: Instant,
    /// A replay's fan-out pops only what every job has room for: a full queue there is back
    /// pressure, never a loss, so it is no share of load.
    lossless: bool,
    /// The fan-out's passes: wake to hand-off done, budgeted the interval to the next
    /// hand-off; and the control messages it handles between them, without a budget.
    pub(crate) passes: PassMeter,
    /// Hand-offs that finished after the next one was due.
    pub(crate) late: AtomicU64,
    /// Device blocks a job did not receive because its queue was full.
    pub(crate) lost_blocks: AtomicU64,
    /// The fullest job queue at a hand-off since the last read, millionths of its bound.
    queue_ppm: AtomicU64,
    /// The queues of the jobs attached. Only the control thread takes this lock, as it
    /// attaches a job and as it reads; the fan-out and the jobs never do.
    jobs: Mutex<Vec<Weak<Queue>>>,
}

/// One read of a [`FanoutLoad`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LoadReading {
    /// The fan-out's busy time and longest pass; `None` when it ran no pass.
    pub(crate) fanout: Option<(Duration, Option<f64>)>,
    /// The busiest job's busy time and the longest pass of any job; `None` when no job ran
    /// a pass.
    pub(crate) jobs: Option<(Duration, Option<f64>)>,
    /// The fullest queue; `None` with no job, or on a replay.
    pub(crate) queue: Option<f64>,
    pub(crate) late: u64,
    pub(crate) lost_blocks: u64,
}

impl FanoutLoad {
    pub(crate) fn new(opened: Instant, lossless: bool) -> Self {
        // Fixes the pass-mark origin here, on the control thread, not on a real-time one.
        origin();
        Self {
            opened,
            lossless,
            passes: PassMeter::default(),
            late: AtomicU64::new(0),
            lost_blocks: AtomicU64::new(0),
            queue_ppm: AtomicU64::new(0),
            jobs: Mutex::new(Vec::new()),
        }
    }

    /// A fan-out pass that woke at `woke` for the hand-off due at `due`, finished it at
    /// `done`, and scheduled the next one for `next`. Its budget is the interval it
    /// scheduled, counted from its wake: from the due time when it woke on time, and from
    /// the wake when an overslept schedule starts again there. Late is done more than that
    /// interval after it was due, so an overslept wake counts as well as a slow pass.
    pub(crate) fn hand_off(&self, woke: Instant, due: Instant, done: Instant, next: Instant) {
        let budget = next.saturating_duration_since(woke);
        self.passes.end(woke, done, Some(budget));
        if done.saturating_duration_since(due) > budget {
            self.late.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The fullest queue at one hand-off, as a share of its bound.
    pub(crate) fn queue_fill(&self, share: f64) {
        self.queue_ppm.fetch_max(to_ppm(share), Ordering::Relaxed);
    }

    /// A job's queue, read from now on until the job ends.
    pub(crate) fn watch(&self, queue: &Arc<Queue>) {
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|q| q.strong_count() > 0);
        jobs.push(Arc::downgrade(queue));
    }

    /// Everything up to `now` since the last read; the shares start again.
    pub(crate) fn read(&self, now: Instant) -> LoadReading {
        let fanout = self.passes.take(now);
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|q| q.strong_count() > 0);
        let any_job = !jobs.is_empty();
        let mut busiest: Option<(Duration, Option<f64>)> = None;
        for (busy, peak) in jobs
            .iter()
            .filter_map(Weak::upgrade)
            .filter_map(|q| q.busy.take(now))
        {
            busiest = Some(match busiest {
                None => (busy, peak),
                Some((b, p)) => (b.max(busy), max(p, peak)),
            });
        }
        let queue = self.queue_ppm.swap(0, Ordering::Relaxed);
        LoadReading {
            fanout,
            queue: (any_job && !self.lossless).then(|| from_ppm(queue)),
            jobs: busiest,
            late: self.late.load(Ordering::Relaxed),
            lost_blocks: self.lost_blocks.load(Ordering::Relaxed),
        }
    }
}

pub(crate) fn max(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Now, after the pass-mark origin: a meter's owner fixes the origin before any pass, and
/// a test's instants must come after it too.
#[cfg(test)]
pub(crate) fn test_now() -> Instant {
    origin();
    Instant::now()
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
