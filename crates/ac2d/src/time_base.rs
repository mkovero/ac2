//! The time base against the free-running clock, measured on this host.
//!
//! On Linux D = `CLOCK_MONOTONIC` − `CLOCK_MONOTONIC_RAW` changes only when the kernel steers
//! the system time: `CLOCK_MONOTONIC` and `CLOCK_REALTIME` are steered together, the raw
//! clock never is. A move of the time base is a move of D off its own line by as much, read
//! with no audio in it. Neither a peer's view of this rig's stamps nor the stamp map can see
//! such a move when the stamps and the system time move together; D sees it directly.
//!
//! Read ten times a second on the fan-out thread, never in the audio callback: the trace of
//! this rig's block stamps takes D out of them between its reads, and a ramp of a second or
//! two read once a second leaves a ramp's worth between them. The detector, the stamp clock
//! and the stamp map's pairs are read once a second as before. The state is held here, in the fan-out's [`TimeBase`], for the stream's
//! clock report to read. Other OSes are not measured, and say so.

mod detect;
mod hour;
mod runs;

use std::collections::VecDeque;
use std::sync::Arc;

use ac2_audio::StampClock;

pub(crate) use detect::{Detector, TimeBaseState};
pub(crate) use hour::StampMiss;
pub(crate) use runs::{Runs, RunsNotMeasured, StampClockRuns};

/// The detector, the stamp clock and the stamp map read this often.
const SAMPLE_NS: u64 = 1_000_000_000;
/// D alone is read this often, for the trace: three reads of the clocks' shared page, no
/// system call.
const FINE_NS: u64 = 100_000_000;
/// D's ten-a-second reads are kept this long: the trace's depth and a little more.
const FINE_KEEP_NS: u64 = 45_000_000_000;
/// D's long line L(D) is fitted over this long. It sets how fast a lasting move of the
/// system time would be taken over if the stamps were fed with D less L(D) taken out: the
/// stamps would then hold the free-running clock's time for minutes and glide onto the
/// system time's over this long, so the same figure is that glide's duration.
const LONG_NS: u64 = 600_000_000_000;
/// L(D) is fitted on no fewer than this many seconds.
const LONG_MIN: usize = 60;

/// D around a step, for the step's trace: each sample's place on the stamp clock and its
/// residual against the line D is judged by, and that line's rate.
#[derive(Debug, Clone, Default)]
pub(crate) struct DTrace {
    pub(crate) rate_ppm: Option<f64>,
    /// Stamp clock, ns; D less the line, ns (+: the time base ahead of the line).
    pub(crate) points: Vec<(u64, f64)>,
    /// L(D): the seconds it was fitted over, and its rate, ppm.
    pub(crate) long: Option<(f64, f64)>,
    /// Every read of D (ten a second) on the stamp clock, ns, less L(D), ns: what removing D
    /// takes out of a stamp at that time.
    pub(crate) fine: Vec<(u64, f64)>,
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
    next_fine: Option<u64>,
    /// D's reads ten a second: raw time and D, ns.
    fine: VecDeque<(u64, f64)>,
    /// D's reads once a second for L(D): raw time and D, ns.
    long: VecDeque<(u64, f64)>,
    /// The hour's one-second stamp misses.
    stamp_hour: hour::StampHour,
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
            next_fine: None,
            fine: VecDeque::with_capacity(2 * (FINE_KEEP_NS / FINE_NS) as usize),
            long: VecDeque::with_capacity(2 * (LONG_NS / SAMPLE_NS) as usize),
            stamp_hour: hour::StampHour::new(),
        }
    }

    /// Called on every fan-out wake: reads D ten times a second, and once a second the
    /// stamp clock beside both clocks too; whether it read the once-a-second set.
    pub(crate) fn tick(&mut self) -> bool {
        let Some(now) = os::free_now() else {
            return false;
        };
        if !due(&mut self.next_fine, now, FINE_NS) {
            return false;
        }
        if !due(&mut self.next, now, SAMPLE_NS) {
            if let (at, Some(d)) = os::read_d() {
                self.keep_fine(at, d as f64);
            }
            return false;
        }
        let Some(r) = os::read(self.stamps.as_deref()) else {
            return false;
        };
        let at = r.at;
        if let Some(d) = r.d {
            self.keep_fine(at, d as f64);
            keep(&mut self.long, (at, d as f64), LONG_NS);
        }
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
        if let Some(f) = self.detector.take_hour(at) {
            let row = hour::text(
                &f,
                &self.stamp_hour.take(),
                self.state(),
                self.last_hour().0,
                self.stamp_clock_runs(),
                self.runs.drifts(),
            );
            tracing::info!("{row}");
        }
        true
    }

    fn keep_fine(&mut self, at: u64, d: f64) {
        keep(&mut self.fine, (at, d), FINE_KEEP_NS);
    }

    /// One second's mean of this rig's block stamps against the line of the seconds before
    /// it, as the stamps came and with D less L(D) taken out, for the hour's row.
    pub(crate) fn stamp_miss(&mut self, m: StampMiss) {
        self.stamp_hour.push(m);
    }

    /// L(D), once fitted on enough seconds.
    fn long_line(&self) -> Option<(detect::Line, f64)> {
        if self.long.len() < LONG_MIN {
            return None;
        }
        let span = self.long.back()?.0.saturating_sub(self.long.front()?.0) as f64 * 1e-9;
        detect::fit(self.long.iter().copied()).map(|l| (l, span))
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
        out.fine.clear();
        let long = self.long_line();
        out.long = long.map(|(l, span)| (span, l.rate_ppm()));
        if let Some((l, _)) = long {
            // A read between the once-a-second ones is put on the stamp clock by the
            // offset of the newest once-a-second read before it (the first, before those):
            // that offset moves by the time base's rate, ns per second.
            let mut on = self.on_stamps.iter().peekable();
            let mut off = on.peek().map(|&&(t, s)| s as i128 - i128::from(t));
            for &(at, d) in &self.fine {
                while let Some(&&(t, s)) = on.peek()
                    && t <= at
                {
                    off = Some(s as i128 - i128::from(t));
                    on.next();
                }
                if let Some(o) = off
                    && let Ok(s) = u64::try_from(i128::from(at) + o)
                {
                    out.fine.push((s, d - l.at(at)));
                }
            }
        }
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

/// Whether the cadence held in `next` is due at `now`, moving it on if so; it starts over
/// after a wait longer than its step.
fn due(next: &mut Option<u64>, now: u64, step: u64) -> bool {
    if next.is_some_and(|n| now < n) {
        return false;
    }
    *next = Some(match *next {
        Some(n) if now < n + step => n + step,
        _ => now + step,
    });
    true
}

/// `v` pushed onto `ring`, and what is older than `keep_ns` before it dropped.
fn keep(ring: &mut VecDeque<(u64, f64)>, v: (u64, f64), keep_ns: u64) {
    while ring
        .front()
        .is_some_and(|&(t, _)| v.0.saturating_sub(t) > keep_ns)
    {
        ring.pop_front();
    }
    ring.push_back(v);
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

#[cfg(test)]
mod cadence_tests {
    use super::*;

    /// Ten reads a second keep their cadence through a late wake, and start over after a
    /// wait longer than a step; the rings keep their span.
    #[test]
    fn reads_keep_their_cadence_and_the_rings_their_span() {
        let mut next = None;
        let at = |ms: u64| ms * 1_000_000;
        assert!(due(&mut next, at(0), FINE_NS));
        assert!(!due(&mut next, at(60), FINE_NS));
        assert!(due(&mut next, at(130), FINE_NS));
        assert_eq!(next, Some(at(200)));
        assert!(due(&mut next, at(900), FINE_NS));
        assert_eq!(next, Some(at(1_000)));
        let mut ring = VecDeque::new();
        for k in 0..1_000u64 {
            keep(&mut ring, (k * FINE_NS, 0.0), FINE_KEEP_NS);
        }
        assert_eq!(ring.len(), 451);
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
