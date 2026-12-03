//! The time base against the free-running clock, measured on this host.
//!
//! On Linux D = `CLOCK_MONOTONIC` − `CLOCK_MONOTONIC_RAW` changes only when the kernel steers
//! the system time: `CLOCK_MONOTONIC` and `CLOCK_REALTIME` are steered together, the raw
//! clock never is. A move of the time base is a move of D off its own line by as much, read
//! with no audio in it. Neither a peer's view of this rig's stamps nor the stamp map can see
//! such a move when the stamps and the system time move together; D sees it directly.
//!
//! Sampled once a second on the fan-out thread, beside the stamp map's pairs, never in the
//! audio callback. The state is held here, in the fan-out's [`TimeBase`], for the stream's
//! clock report to read. Other OSes are not measured, and say so.

mod detect;
mod follow;
mod hour;
mod runs;

use std::collections::VecDeque;
use std::sync::Arc;

use ac2_audio::StampClock;

pub(crate) use detect::{Detector, TimeBaseState};
pub(crate) use follow::{Follow, Widening};
pub(crate) use runs::{Runs, RunsNotMeasured, StampClockRuns};

/// D is read this often.
const SAMPLE_NS: u64 = 1_000_000_000;

/// D around a step, for the step's trace: each sample's place on the stamp clock and its
/// residual against the line D is judged by, and that line's rate.
#[derive(Debug, Clone, Default)]
pub(crate) struct DTrace {
    pub(crate) rate_ppm: Option<f64>,
    /// Stamp clock, ns; D less the line, ns (+: the time base ahead of the line).
    pub(crate) points: Vec<(u64, f64)>,
}

/// The fan-out's view of the time base.
#[derive(Debug)]
pub(crate) struct TimeBase {
    stamps: Option<Arc<dyn StampClock>>,
    next: Option<u64>,
    detector: Detector,
    runs: Runs,
    told_runs: Option<StampClockRuns>,
    /// The stamp clock at each D sample: raw time, stamp clock, ns.
    on_stamps: VecDeque<(u64, u64)>,
    follow: Follow,
    /// What the newest sample tells the tracked rigs' servos, until taken.
    widening: Option<Widening>,
}

impl TimeBase {
    /// For a stream whose stamp clock is `stamps` (`None`: the backend gives none to read
    /// outside its callback).
    pub(crate) fn new(stamps: Option<Arc<dyn StampClock>>) -> Self {
        Self {
            stamps,
            next: None,
            detector: Detector::new(),
            runs: Runs::new(),
            told_runs: None,
            on_stamps: VecDeque::with_capacity(2 * detect::RING_S as usize),
            follow: Follow::default(),
            widening: None,
        }
    }

    /// Called on every fan-out wake: reads D (and the stamp clock beside both clocks) once a
    /// second; whether it read.
    pub(crate) fn tick(&mut self) -> bool {
        let Some(now) = os::free_now() else {
            return false;
        };
        if self.next.is_some_and(|n| now < n) {
            return false;
        }
        // Keep the cadence; start over after a wait longer than a second.
        self.next = Some(match self.next {
            Some(n) if now < n + SAMPLE_NS => n + SAMPLE_NS,
            _ => now + SAMPLE_NS,
        });
        let Some(r) = os::read(self.stamps.as_deref()) else {
            return false;
        };
        let at = r.at;
        if let Some(told) = self.detector.push(at, r.d.map(|d| d as f64)) {
            told.log(self.detector.last_hour().0);
        }
        if let Some((steered, free)) = r.offsets {
            self.runs.push(at, steered, free, r.d);
            while self
                .on_stamps
                .front()
                .is_some_and(|&(t, _)| at.saturating_sub(t) > detect::RING_S * SAMPLE_NS)
            {
                self.on_stamps.pop_front();
            }
            if let Some(f) = free {
                self.on_stamps.push_back((at, at.saturating_add_signed(f)));
            }
            self.tell_runs();
        }
        self.widening = self
            .follow
            .next(self.detector.open_move(), self.stamp_clock_runs());
        if let Some(f) = self.detector.take_hour(at) {
            let row = hour::text(
                &f,
                self.state(),
                self.last_hour().0,
                self.stamp_clock_runs(),
                self.runs.drifts(),
            );
            tracing::info!("{row}");
        }
        true
    }

    /// The widening the newest sample adds to every tracked rig's servo, once: taken by
    /// the fan-out before it places the stamps of the same wake.
    pub(crate) fn take_widening(&mut self) -> Option<Widening> {
        self.widening.take()
    }

    /// One journal line when the measured run of the stamp clock changes.
    fn tell_runs(&mut self) {
        let now = self.runs.runs();
        let kind = |r: &StampClockRuns| std::mem::discriminant(r);
        let changed = match (&self.told_runs, &now) {
            (None, StampClockRuns::NotMeasured(_)) => false,
            (None, _) => true,
            (Some(a), b) => kind(a) != kind(b),
        };
        if !changed {
            return;
        }
        match now {
            StampClockRuns::Steered => tracing::info!(
                "block stamps run with the steered time base: a move of the time base moves them"
            ),
            StampClockRuns::Free => tracing::info!(
                "block stamps run with the free-running clock: a move of the time base leaves them"
            ),
            StampClockRuns::NotMeasured(why) => {
                tracing::info!("which clock the block stamps run with: can't tell ({why:?})")
            }
        }
        self.told_runs = Some(now);
    }

    /// The time base now.
    pub(crate) fn state(&self) -> TimeBaseState {
        if os::FREE_RUNNING {
            self.detector.state()
        } else {
            TimeBaseState::NotMeasured(detect::NotMeasured::NoFreeRunningClock)
        }
    }

    /// The clock the block stamps run with.
    pub(crate) fn stamp_clock_runs(&self) -> StampClockRuns {
        if !os::FREE_RUNNING {
            StampClockRuns::NotMeasured(RunsNotMeasured::NoFreeRunningClock)
        } else if self.stamps.is_none() {
            StampClockRuns::NotMeasured(RunsNotMeasured::NoStampClock)
        } else {
            self.runs.runs()
        }
    }

    /// Disturbances begun in the last hour, and the newest.
    pub(crate) fn last_hour(&self) -> (usize, Option<detect::Disturbance>) {
        self.detector.last_hour()
    }

    /// D on the stamp clock against its reference line, into `out` (its storage reused).
    pub(crate) fn trace(&self, out: &mut DTrace) {
        out.points.clear();
        let line = self.detector.reference();
        out.rate_ppm = line.map(|l| l.rate_ppm());
        let Some(line) = line else { return };
        let mut stamps = self.on_stamps.iter().peekable();
        for (at, d) in self.detector.samples() {
            while stamps.next_if(|&&(t, _)| t < at).is_some() {}
            if let Some(&&(t, s)) = stamps.peek()
                && t == at
            {
                out.points.push((s, d - line.at(at)));
            }
        }
    }
}

/// One second's reads: raw time (midpoint of the raw reads) and D, ns, and the stamp clock
/// less the steered and less the free-running clock, ns, where there is a stamp clock; each
/// `None` where its read was refused.
#[derive(Debug, Clone, Copy)]
struct Reads {
    at: u64,
    d: Option<i64>,
    offsets: Option<(Option<i64>, Option<i64>)>,
}

/// These OSes give no free-running clock beside the steered one that is read here.
#[cfg(not(target_os = "linux"))]
mod os {
    use ac2_audio::StampClock;

    pub(super) const FREE_RUNNING: bool = false;

    pub(super) fn free_now() -> Option<u64> {
        None
    }

    pub(super) fn read(_stamps: Option<&dyn StampClock>) -> Option<super::Reads> {
        None
    }
}

#[cfg(target_os = "linux")]
mod os {
    use ac2_audio::{MAX_BRACKET_NS, StampClock};

    /// D is read against `CLOCK_MONOTONIC_RAW`.
    pub(super) const FREE_RUNNING: bool = true;

    /// `CLOCK_MONOTONIC_RAW` now, ns.
    pub(super) fn free_now() -> Option<u64> {
        Some(clock_ns(libc::CLOCK_MONOTONIC_RAW))
    }

    /// D, then the stamp clock between steered reads and between free-running ones.
    pub(super) fn read(stamps: Option<&dyn StampClock>) -> Option<super::Reads> {
        let (at, d) = read_d();
        let offsets = stamps.map(|c| {
            (
                stamp_less(c, libc::CLOCK_MONOTONIC),
                stamp_less(c, libc::CLOCK_MONOTONIC_RAW),
            )
        });
        Some(super::Reads { at, d, offsets })
    }

    /// `clock` now, ns.
    pub(super) fn clock_ns(clock: libc::clockid_t) -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writes one timespec through a valid pointer; a vDSO read, no syscall.
        #[allow(unsafe_code)]
        unsafe {
            libc::clock_gettime(clock, &mut ts)
        };
        (ts.tv_sec.max(0) as u64) * 1_000_000_000 + ts.tv_nsec.max(0) as u64
    }

    /// Raw time (midpoint of the raw reads) and D, ns. Refused (`None`) when the raw reads
    /// lie farther apart than the stamp map's pairs may: the thread was preempted between
    /// them, and the midpoint no longer says when the steered clock was read, so the reading
    /// would carry the preemption as a move.
    pub(super) fn read_d() -> (u64, Option<i64>) {
        let a = clock_ns(libc::CLOCK_MONOTONIC_RAW);
        let m = clock_ns(libc::CLOCK_MONOTONIC);
        let b = clock_ns(libc::CLOCK_MONOTONIC_RAW);
        let mid = a + b.saturating_sub(a) / 2;
        let d = (b >= a && b - a <= MAX_BRACKET_NS).then(|| m as i64 - mid as i64);
        (mid, d)
    }

    /// The stamp clock less `clock`, ns, read between two reads of `clock`; refused as
    /// [`read_d`] is, or when the stream is gone.
    pub(super) fn stamp_less(stamps: &dyn StampClock, clock: libc::clockid_t) -> Option<i64> {
        let a = clock_ns(clock);
        let s = stamps.now_ns()?;
        let b = clock_ns(clock);
        (b >= a && b - a <= MAX_BRACKET_NS).then(|| s as i64 - (a + (b - a) / 2) as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_reads_nothing_is_told_and_without_a_clock_that_is_said() {
        let tb = TimeBase::new(None);
        let (state, runs) = if os::FREE_RUNNING {
            (
                TimeBaseState::CannotTell(detect::CannotTell::FewSamples {
                    held: 0,
                    need: detect::MIN_FIT,
                }),
                RunsNotMeasured::NoStampClock,
            )
        } else {
            (
                TimeBaseState::NotMeasured(detect::NotMeasured::NoFreeRunningClock),
                RunsNotMeasured::NoFreeRunningClock,
            )
        };
        assert_eq!(tb.state(), state);
        assert_eq!(tb.stamp_clock_runs(), StampClockRuns::NotMeasured(runs));
        assert_eq!(tb.last_hour(), (0, None));
        let mut d = DTrace::default();
        tb.trace(&mut d);
        assert!(d.rate_ppm.is_none() && d.points.is_empty());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    /// A stamp clock on the free-running clock, as JACK2's is with its default source.
    #[derive(Debug)]
    struct Raw;

    impl StampClock for Raw {
        fn pair(&self) -> Option<ac2_audio::ClockPair> {
            None
        }
        fn now_ns(&self) -> Option<u64> {
            Some(os::clock_ns(libc::CLOCK_MONOTONIC_RAW))
        }
        fn system_pair(&self) -> ac2_audio::SystemRead {
            ac2_audio::SystemRead::Gone
        }
        fn refuses_late_reads(&self) -> bool {
            true
        }
    }

    /// Its offset from the clock it is read between is the bracket's half at most; from the
    /// steered clock it is D's opposite.
    #[test]
    fn a_stamp_read_between_its_own_clock_lies_on_it() {
        let free = (0..100)
            .find_map(|_| os::stamp_less(&Raw, libc::CLOCK_MONOTONIC_RAW))
            .expect("one unpreempted read in a hundred");
        assert!(
            free.unsigned_abs() <= ac2_audio::MAX_BRACKET_NS / 2,
            "{free}"
        );
        let steered = (0..100)
            .find_map(|_| os::stamp_less(&Raw, libc::CLOCK_MONOTONIC))
            .expect("held");
        let d = (0..100).find_map(|_| os::read_d().1).expect("held");
        assert!(
            (steered + d).unsigned_abs() <= ac2_audio::MAX_BRACKET_NS,
            "{steered} {d}"
        );
    }

    /// D read here: a refusal is rare, a kept read lies on a line within the floor.
    #[test]
    fn d_reads_on_this_host_are_mostly_kept_and_near_their_neighbours() {
        let reads: Vec<_> = (0..200).map(|_| os::read_d()).collect();
        let kept: Vec<_> = reads
            .iter()
            .filter_map(|&(t, d)| d.map(|d| (t, d)))
            .collect();
        assert!(kept.len() >= 150, "{} of 200 kept", kept.len());
        // Back to back, D moves by the steered rate times microseconds: nanoseconds.
        let spread = kept.iter().map(|k| k.1).max().expect("held")
            - kept.iter().map(|k| k.1).min().expect("held");
        assert!(
            (spread as f64) < detect::FLOOR_NS,
            "D spread {spread} ns over back-to-back reads"
        );
    }
}
