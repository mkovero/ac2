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

/// `t` as a pass mark: nanoseconds since [`origin`], plus one so that no mark is [`IDLE`],
/// and below [`ENDING`] so that no mark carries it.
fn mark(t: Instant) -> u64 {
    u64::try_from(t.saturating_duration_since(origin()).as_nanos())
        .unwrap_or(u64::MAX)
        .saturating_add(1)
        .min(ENDING - 1)
}

/// No pass under way.
const IDLE: u64 = 0;
/// Set on the mark while the thread ends its pass: the read waits the few atomic operations
/// until the pass's time is added, so a read sees a pass either under way or wholly added.
const ENDING: u64 = 1 << 63;

/// One thread's passes since they were last read.
///
/// A pass's busy time goes to the window it falls in, not whole to the window it ends in:
/// a pass longer than a window would otherwise read as idle windows, then as one window
/// several times busier than its wall time. The thread marks the instant its pass began;
/// a read credits the time from that mark to the read and moves the mark there; the pass's
/// end adds what follows the mark.
///
/// Exactly one of the two credits each piece. The end first claims the mark (a
/// compare-and-swap setting [`ENDING`] on the value it read), adds from it, and only then
/// clears it (release). A read moves the mark only by a compare-and-swap from a value
/// without [`ENDING`]: if it moved first, the end's claim fails and it claims the moved
/// mark, adding only what follows the read; if the end claimed first, the read waits for
/// the clear (acquire), after which the pass's time, its count and its peak are all in the
/// accumulators the read then takes. A read therefore never sees a pass that ran as none.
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
        self.counted_to.store(mark(at), Ordering::Release);
    }

    /// The pass begun at `began` ended at `ended`, with `budget` to do it in before it falls
    /// behind; `None` when it had no such budget (its time still counts busy).
    pub(crate) fn end(&self, began: Instant, ended: Instant, budget: Option<Duration>) {
        let mut from = self.counted_to.load(Ordering::Acquire);
        // Only this thread sets ENDING, so a failed claim is a read having moved the mark:
        // one retry per read that runs meanwhile.
        while from != IDLE {
            match self.counted_to.compare_exchange(
                from,
                from | ENDING,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(now) => from = now,
            }
        }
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
        if from != IDLE {
            self.counted_to.store(IDLE, Ordering::Release);
        }
    }

    /// Ends a pass left under way when its thread leaves its loop by any path: a stop or a
    /// closed channel, and a panic where it unwinds (test builds; a release build aborts on
    /// panic). A mark left set would read as busy for ever after.
    pub(crate) fn ends_on_exit(&self) -> EndOnExit<'_> {
        EndOnExit(self)
    }

    /// A whole pass, begun at `began` and ended at `ended`.
    #[cfg(test)]
    pub(crate) fn pass(&self, began: Instant, ended: Instant, budget: Option<Duration>) {
        self.begin(began);
        self.end(began, ended, budget);
    }

    /// Busy time up to `now` and the longest pass's share of its budget since the last
    /// take, both started again; `None` when nothing was counted since the last take (no
    /// pass ended or under way, no busy time, no peak). A pass's time may land beside the
    /// window it ran in by the few microseconds a read and an end overlap, and what lands
    /// is kept, not dropped with an empty-looking window.
    pub(crate) fn take(&self, now: Instant) -> Option<(Duration, Option<f64>)> {
        let to = mark(now);
        let mut m = self.counted_to.load(Ordering::Acquire);
        loop {
            if m & ENDING != 0 {
                // The thread is between its claim and its clear: a few atomic operations,
                // unless it was preempted, so let it run.
                std::thread::yield_now();
                m = self.counted_to.load(Ordering::Acquire);
                continue;
            }
            if m == IDLE || m >= to {
                break;
            }
            match self
                .counted_to
                .compare_exchange_weak(m, to, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    self.busy_ns.fetch_add(to - m, Ordering::Relaxed);
                    break;
                }
                Err(now) => m = now,
            }
        }
        let under_way = m != IDLE;
        let busy = Duration::from_nanos(self.busy_ns.swap(0, Ordering::Relaxed));
        let passes = self.passes.swap(0, Ordering::Relaxed);
        let peak = match self.peak_ppm.swap(0, Ordering::Relaxed) {
            0 => None,
            p => Some(from_ppm(p - 1)),
        };
        (passes > 0 || under_way || !busy.is_zero() || peak.is_some()).then_some((busy, peak))
    }
}

/// Ends its meter's pass under way, if any, when dropped ([`PassMeter::ends_on_exit`]).
pub(crate) struct EndOnExit<'a>(&'a PassMeter);

impl Drop for EndOnExit<'_> {
    fn drop(&mut self) {
        if self.0.counted_to.load(Ordering::Acquire) != IDLE {
            let now = Instant::now();
            self.0.end(now, now, None);
        }
    }
}

/// `busy` as a share of the wall time `wall` it was measured over; `None` over no time.
/// One thread cannot be busy for longer than the wall time: a read that credits a running
/// pass up to its own clock, read just before the thread's end clock, can leave the end
/// nothing to add while having counted a few microseconds past it; the cut at 1.0 absorbs
/// that.
pub(crate) fn busy_share(busy: Duration, wall: Duration) -> Option<f64> {
    (!wall.is_zero()).then(|| (busy.as_secs_f64() / wall.as_secs_f64()).min(1.0))
}

/// What one stream's fan-out and its jobs report, shared between the fan-out thread, the
/// jobs and the control thread.
#[derive(Debug)]
pub(crate) struct FanoutLoad {
    /// Every accumulator starts empty here: the first window runs from it.
    pub(crate) opened: Instant,
    /// The fan-out's passes: wake to hand-off done, against the hand-off cadence; and the
    /// control messages it handles between them, without a budget.
    pub(crate) passes: PassMeter,
    /// Hand-offs that finished after the next one at the cadence was due.
    pub(crate) late: AtomicU64,
    /// Device blocks a job did not receive because its queue was full.
    pub(crate) lost_blocks: AtomicU64,
    /// Capture discontinuities nothing else counts ([`crate::fanout`]'s `Breaks`).
    pub(crate) discontinuities: AtomicU64,
    /// Wall time of the last of them, ns; 0 for none.
    pub(crate) last_discontinuity: AtomicU64,
    /// The fullest job queue at a hand-off since the last read, millionths of its bound,
    /// plus one: 0 is no fill recorded.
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
    /// a pass. The stream meters' workers ([`crate::stream_meters`]) count as jobs here and
    /// their queues as job queues in `queue`: the health frame has no owner of their own
    /// for them.
    pub(crate) jobs: Option<(Duration, Option<f64>)>,
    /// The fullest queue; `None` when no fill was recorded (no job, or only queues that
    /// cannot lose audio).
    pub(crate) queue: Option<f64>,
    pub(crate) late: u64,
    pub(crate) lost_blocks: u64,
    pub(crate) discontinuities: u64,
    /// `None`: none yet.
    pub(crate) last_discontinuity: Option<u64>,
}

impl FanoutLoad {
    pub(crate) fn new(opened: Instant) -> Self {
        // Fixes the pass-mark origin here, on the control thread, not on a real-time one.
        origin();
        Self {
            opened,
            passes: PassMeter::default(),
            late: AtomicU64::new(0),
            lost_blocks: AtomicU64::new(0),
            discontinuities: AtomicU64::new(0),
            last_discontinuity: AtomicU64::new(0),
            queue_ppm: AtomicU64::new(0),
            jobs: Mutex::new(Vec::new()),
        }
    }

    /// A fan-out pass that woke at `woke` for the hand-off due at `due` and finished it at
    /// `done`, handing off every `cadence`. Its peak is its time against the cadence. It is
    /// late when done after the next hand-off at the cadence was due: a slow pass, or a
    /// wake a whole cadence late. A wake the scheduler moved on purpose (onto a block's
    /// end) is judged against the same cadence, as is a wake only a little late, which
    /// leaves the next hand-off its time. So hop wakes inside a cadence are not judged on
    /// their own: the peak there is a lower bound, and a missed hop wake adds no late
    /// count; the busy share stays right.
    pub(crate) fn hand_off(&self, woke: Instant, due: Instant, done: Instant, cadence: Duration) {
        self.passes.end(woke, done, Some(cadence));
        if done.saturating_duration_since(due) > cadence {
            self.late.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A capture discontinuity at wall time `at_ns`.
    pub(crate) fn discontinuity(&self, at_ns: u64) {
        self.last_discontinuity.store(at_ns, Ordering::Relaxed);
        self.discontinuities.fetch_add(1, Ordering::Release);
    }

    /// The fullest queue at one hand-off, as a share of its bound.
    pub(crate) fn queue_fill(&self, share: f64) {
        self.queue_ppm
            .fetch_max(to_ppm(share).saturating_add(1), Ordering::Relaxed);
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
        let queue = match self.queue_ppm.swap(0, Ordering::Relaxed) {
            0 => None,
            q => Some(from_ppm(q - 1)),
        };
        // Before its time, which the fan-out stores first: a count never comes without one.
        let discontinuities = self.discontinuities.load(Ordering::Acquire);
        LoadReading {
            fanout,
            queue,
            jobs: busiest,
            late: self.late.load(Ordering::Relaxed),
            lost_blocks: self.lost_blocks.load(Ordering::Relaxed),
            discontinuities,
            last_discontinuity: (discontinuities > 0)
                .then(|| self.last_discontinuity.load(Ordering::Relaxed)),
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
