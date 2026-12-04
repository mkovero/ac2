//! How busy the threads that must keep pace with the audio are, and what they lost.
//!
//! A thread that falls behind the audio loses blocks however idle the rest of the host is,
//! so whole-host CPU use cannot show it: each real-time thread measures its own passes.
//! A pass costs its thread two monotonic clock reads and a few relaxed atomic adds, so the
//! fan-out and the jobs can afford it every pass; no lock, allocation or other syscall.
//! The control thread reads and resets the accumulators when the health meter ends a
//! window ([`crate::health`]), off the real-time threads.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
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

/// One thread's passes since they were last read.
#[derive(Debug, Default)]
pub(crate) struct PassMeter {
    busy_ns: AtomicU64,
    /// The longest pass as a share of its budget, plus one: 0 is no pass with a budget, so
    /// a pass with a budget that took no time still reads as 0 rather than as none.
    peak_ppm: AtomicU64,
}

impl PassMeter {
    /// A pass that kept its thread busy for `busy`, with `budget` to do it in before it
    /// falls behind; `None` when the pass had no such budget (its time still counts busy).
    pub(crate) fn pass(&self, busy: Duration, budget: Option<Duration>) {
        let ns = u64::try_from(busy.as_nanos()).unwrap_or(u64::MAX);
        self.busy_ns.fetch_add(ns, Ordering::Relaxed);
        if let Some(b) = budget.filter(|b| !b.is_zero()) {
            let ppm = to_ppm(busy.as_secs_f64() / b.as_secs_f64()).saturating_add(1);
            self.peak_ppm.fetch_max(ppm, Ordering::Relaxed);
        }
    }

    /// Busy time and the longest pass's share of its budget since the last take; both
    /// start again from nothing.
    pub(crate) fn take(&self) -> (Duration, Option<f64>) {
        let busy = Duration::from_nanos(self.busy_ns.swap(0, Ordering::Relaxed));
        let peak = match self.peak_ppm.swap(0, Ordering::Relaxed) {
            0 => None,
            p => Some(from_ppm(p - 1)),
        };
        (busy, peak)
    }
}

/// `busy` as a share of the wall time `wall` it was measured over; `None` over no time.
pub(crate) fn busy_share(busy: Duration, wall: Duration) -> Option<f64> {
    (!wall.is_zero()).then(|| busy.as_secs_f64() / wall.as_secs_f64())
}

/// What one stream's fan-out and its jobs report, shared between the fan-out thread, the
/// jobs and the control thread.
#[derive(Debug)]
pub(crate) struct FanoutLoad {
    /// Every accumulator starts empty here: the first window runs from it.
    pub(crate) opened: Instant,
    /// The fan-out's passes: wake to hand-off done, budget the hand-off period.
    pub(crate) passes: PassMeter,
    /// Passes that finished more than a hand-off period after they were due.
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
    pub(crate) fanout_busy: Duration,
    pub(crate) fanout_peak: Option<f64>,
    /// The busiest job's busy time and the longest pass of any job; `None` with no job.
    pub(crate) jobs: Option<(Duration, Option<f64>)>,
    /// The fullest queue; `None` with no job.
    pub(crate) queue: Option<f64>,
    pub(crate) late: u64,
    pub(crate) lost_blocks: u64,
}

impl FanoutLoad {
    pub(crate) fn new(opened: Instant) -> Self {
        Self {
            opened,
            passes: PassMeter::default(),
            late: AtomicU64::new(0),
            lost_blocks: AtomicU64::new(0),
            queue_ppm: AtomicU64::new(0),
            jobs: Mutex::new(Vec::new()),
        }
    }

    /// A fan-out pass that woke at `woke` for the hand-off due at `due` and finished it at
    /// `done`, its hand-off period `period`. Late is more than a period after it was due:
    /// the next hand-off was then due before this one was done.
    pub(crate) fn hand_off(&self, woke: Instant, due: Instant, done: Instant, period: Duration) {
        self.passes
            .pass(done.saturating_duration_since(woke), Some(period));
        if done.saturating_duration_since(due) > period {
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

    /// Everything since the last read; the shares start again.
    pub(crate) fn read(&self) -> LoadReading {
        let (fanout_busy, fanout_peak) = self.passes.take();
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|q| q.strong_count() > 0);
        let mut busiest: Option<(Duration, Option<f64>)> = None;
        for q in jobs.iter().filter_map(Weak::upgrade) {
            let (busy, peak) = q.busy.take();
            busiest = Some(match busiest {
                None => (busy, peak),
                Some((b, p)) => (b.max(busy), max(p, peak)),
            });
        }
        let queue = self.queue_ppm.swap(0, Ordering::Relaxed);
        LoadReading {
            fanout_busy,
            fanout_peak,
            queue: busiest.is_some().then(|| from_ppm(queue)),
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

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn busy_time_adds_up_and_the_peak_is_the_worst_pass_against_its_budget() {
        let m = PassMeter::default();
        m.pass(2 * MS, Some(10 * MS));
        m.pass(6 * MS, Some(20 * MS));
        m.pass(5 * MS, None);
        let (busy, peak) = m.take();
        assert_eq!(busy, 13 * MS);
        assert_eq!(peak, Some(0.3), "6 of 20 ms is worse than 2 of 10");
        let share = busy_share(busy, 130 * MS).expect("a span");
        assert!((share - 0.1).abs() < 1e-12, "{share}");
        assert_eq!(m.take(), (Duration::ZERO, None), "a take starts again");
    }

    #[test]
    fn a_pass_with_a_budget_that_took_nothing_is_a_zero_peak_not_none() {
        let m = PassMeter::default();
        m.pass(Duration::ZERO, Some(10 * MS));
        assert_eq!(m.take().1, Some(0.0));
        m.pass(MS, Some(Duration::ZERO));
        assert_eq!(m.take().1, None, "no budget, no share of it");
    }

    #[test]
    fn a_pass_longer_than_its_budget_reads_past_one() {
        let m = PassMeter::default();
        m.pass(30 * MS, Some(20 * MS));
        assert_eq!(m.take().1, Some(1.5));
        assert_eq!(busy_share(30 * MS, Duration::ZERO), None);
    }

    #[test]
    fn the_busiest_job_and_the_fullest_queue_are_read_and_ended_jobs_dropped() {
        let l = FanoutLoad::new(Instant::now());
        assert_eq!(l.read().jobs, None, "no job");
        assert_eq!(l.read().queue, None);
        let a = Arc::new(Queue::default());
        let b = Arc::new(Queue::default());
        l.watch(&a);
        l.watch(&b);
        a.busy.pass(3 * MS, Some(4 * MS));
        b.busy.pass(7 * MS, Some(20 * MS));
        l.queue_fill(0.25);
        l.queue_fill(0.5);
        l.lost_blocks.fetch_add(4, Ordering::Relaxed);
        let r = l.read();
        assert_eq!(
            r.jobs,
            Some((7 * MS, Some(0.75))),
            "busiest job, worst pass of any"
        );
        assert_eq!(r.queue, Some(0.5));
        assert_eq!(r.lost_blocks, 4);
        assert_eq!(
            l.read().queue,
            Some(0.0),
            "the fill starts again; counts do not"
        );
        assert_eq!(l.read().lost_blocks, 4);
        drop((a, b));
        assert_eq!(l.read().jobs, None, "the jobs ended");
    }
}
