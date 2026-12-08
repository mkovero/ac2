//! The time base against the free-running clock, measured on this host.
//!
//! On Linux D = `CLOCK_MONOTONIC` − `CLOCK_MONOTONIC_RAW` changes only when the kernel steers
//! the system time: `CLOCK_MONOTONIC` and `CLOCK_REALTIME` are steered together, the raw
//! clock never is. A move of the time base is a move of D off its own line by as much, read
//! with no audio in it. Neither a peer's view of this rig's stamps nor the stamp map can see
//! such a move when the stamps and the system time move together; D sees it directly.
//!
//! Read on the fan-out thread, never in the audio callback: D ten times a second, so the
//! trace of this rig's block stamps can take D out of them between its reads (read once a
//! second, a ramp of a second or two leaves a ramp's worth between reads); the detector, the
//! stamp clock and the stamp map's pairs once a second. All of it belongs to the open
//! stream: a reopened stream starts the detector, L(D) and the hour anew, and a replay is not
//! measured. Nothing here changes what any relation does. Other OSes are not measured, and
//! say so.

mod clocks;
mod detect;
mod hour;
mod minutes;
mod runs;

use std::collections::VecDeque;
use std::sync::Arc;

use ac2_audio::StampClock;

pub(crate) use clocks::Clocks;
#[cfg(test)]
pub(crate) use detect::fit as fit_d;
pub(crate) use detect::{Detector, Line as DLine, TimeBaseState};
pub(crate) use hour::{SecondMean, StampMiss, SystemHour};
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
/// L(D) is fitted only once its reads span this much: [`LONG_NS`] but for a few reads
/// refused at its old end.
const LONG_MIN_NS: u64 = LONG_NS - 10 * SAMPLE_NS;

/// D around a step, for the step's trace: each once-a-second sample on the stamp clock and
/// the line D is judged by now (a trace keeps the one it began with); D's reads ten a
/// second, as read; and the clock the block stamps run with.
#[derive(Debug, Clone, Default)]
pub(crate) struct DTrace {
    pub(crate) line: Option<DLine>,
    /// Stamp clock, ns; raw time, ns; D, ns.
    pub(crate) points: Vec<(u64, u64, f64)>,
    /// Every read of D (ten a second): stamp clock, ns, and D as read, ns.
    pub(crate) fine: Vec<(u64, f64)>,
    pub(crate) runs: Option<StampClockRuns>,
}

/// The fan-out's view of the time base.
#[derive(Debug)]
pub(crate) struct TimeBase {
    /// `None`: the OS gives no free-running clock to read D against.
    clocks: Option<Box<dyn Clocks>>,
    stamps: Option<Arc<dyn StampClock>>,
    next: Option<u64>,
    next_fine: Option<u64>,
    /// Raw time of the stream's first read, and of the newest once-a-second one.
    opened: Option<u64>,
    newest: Option<u64>,
    rows: u32,
    detector: Detector,
    runs: Runs,
    held: runs::Held,
    /// The stamp clock at each D sample: raw time, stamp clock, ns.
    on_stamps: VecDeque<(u64, u64)>,
    /// D's reads ten a second: raw time and D, ns.
    fine: VecDeque<(u64, f64)>,
    /// D's reads once a second for L(D): raw time and D, ns.
    long: VecDeque<(u64, f64)>,
    /// The hour's one-second stamp misses.
    stamp_hour: hour::StampHour,
    minutes: minutes::Gather,
    /// The system clock's largest stated error over the hour.
    system: SystemHour,
}

impl TimeBase {
    /// For a stream whose stamp clock is `stamps` (`None`: the backend gives none to read
    /// outside its callback), on the kernel's clocks.
    pub(crate) fn new(stamps: Option<Arc<dyn StampClock>>) -> Self {
        Self::with_clocks(stamps, clocks::kernel())
    }

    pub(crate) fn with_clocks(
        stamps: Option<Arc<dyn StampClock>>,
        clocks: Option<Box<dyn Clocks>>,
    ) -> Self {
        Self {
            clocks,
            stamps,
            next: None,
            next_fine: None,
            opened: None,
            newest: None,
            rows: 0,
            detector: Detector::new(),
            runs: Runs::new(),
            held: runs::Held::default(),
            on_stamps: VecDeque::with_capacity(2 * detect::RING_S as usize),
            fine: VecDeque::with_capacity(2 * (FINE_KEEP_NS / FINE_NS) as usize),
            long: VecDeque::with_capacity(2 * (LONG_NS / SAMPLE_NS) as usize),
            stamp_hour: hour::StampHour::new(),
            minutes: minutes::Gather::new(),
            system: SystemHour::default(),
        }
    }

    /// The system clock's status as the control thread read it, for the hour's row.
    pub(crate) fn system_clock(&mut self, c: ac2_proto::model::SystemClock) {
        self.system.push(c);
    }

    /// Called on every fan-out wake: reads D ten times a second, and once a second the
    /// stamp clock beside both clocks too; whether it read the once-a-second set. `own`
    /// gives the words the hourly row ends with on the stream's own capture stamps.
    pub(crate) fn tick(&mut self, own: impl FnOnce() -> String) -> bool {
        let Some(c) = &self.clocks else {
            return false;
        };
        let now = c.free_now();
        if !due(&mut self.next_fine, now, FINE_NS) {
            return false;
        }
        let (at, d) = c.d();
        let d = d.map(|d| d as f64);
        if let Some(d) = d {
            keep(&mut self.fine, (at, d), FINE_KEEP_NS);
        }
        if !due(&mut self.next, now, SAMPLE_NS) {
            return false;
        }
        let offsets = self.stamps.as_deref().map(|s| c.stamp_less(s));
        self.opened.get_or_insert(at);
        self.newest = Some(at);
        if let Some(d) = d {
            keep(&mut self.long, (at, d), LONG_NS);
        }
        // A move of the time base is an event of its own only where the block stamps move
        // with it; where they run with the free-running clock it changes nothing measured,
        // and the hour's row counts it with its size.
        if let Some(told) = self.detector.push(at, d)
            && self.stamp_clock_runs() == StampClockRuns::Steered
        {
            told.log(self.detector.last_hour().0);
        }
        if let Some((steered, free)) = offsets {
            self.runs.push(at, steered, free, d.map(|d| d as i64));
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
            if let Some(now) = self.held.push(self.runs.runs(), at) {
                tracing::info!("block stamps {}", runs_told(now));
            }
        }
        if let Some(f) = self.detector.take_hour(at) {
            let first = (self.rows == 0)
                .then(|| self.opened.map(|o| at.saturating_sub(o) / 1_000_000_000))
                .flatten();
            self.rows += 1;
            let row = hour::text(
                &f,
                &hour::Stamps {
                    scatter: self.stamp_hour.take(),
                    minutes: self.minutes.take(),
                },
                self.state(),
                (self.last_hour().0, self.detector.largest_in_hour()),
                self.stamp_clock_runs(),
                self.runs.drifts(),
                first,
            );
            let system = std::mem::take(&mut self.system).words();
            tracing::info!("{row}; {system}{}", own());
        }
        true
    }

    /// One second's block stamps against the line of the seconds before it, as they came
    /// and with D taken out, and their mean, for the hour's row.
    pub(crate) fn stamp_miss(&mut self, m: StampMiss) {
        self.stamp_hour.push(m);
        if let Some(mean) = m.mean {
            let raw = self.stamp_to_raw(mean.stamp_ns);
            let (minutes, long) = (&mut self.minutes, &self.long);
            minutes.push(raw, mean, || long_line(long));
        }
    }

    /// Stamp-clock time `stamp_ns` as raw time, by the newest once-a-second offset.
    fn stamp_to_raw(&self, stamp_ns: u64) -> Option<u64> {
        let &(t, s) = self.on_stamps.back()?;
        u64::try_from(i128::from(stamp_ns) - (i128::from(s) - i128::from(t))).ok()
    }

    /// Whether it logs an hourly row: only with a free-running clock to read.
    pub(crate) fn rows_hourly(&self) -> bool {
        self.clocks.is_some()
    }

    /// The time base now.
    pub(crate) fn state(&self) -> TimeBaseState {
        if self.clocks.is_some() {
            self.detector.state()
        } else {
            TimeBaseState::NotMeasured(detect::NotMeasured::NoFreeRunningClock)
        }
    }

    /// The clock the block stamps run with: a class once it has held a minute.
    pub(crate) fn stamp_clock_runs(&self) -> StampClockRuns {
        if self.clocks.is_none() {
            StampClockRuns::NotMeasured(RunsNotMeasured::NoFreeRunningClock)
        } else if self.stamps.is_none() {
            StampClockRuns::NotMeasured(RunsNotMeasured::NoStampClock)
        } else {
            self.held.runs(self.newest)
        }
    }

    /// Disturbances begun in the last hour, and the newest.
    pub(crate) fn last_hour(&self) -> (usize, Option<detect::Disturbance>) {
        self.detector.last_hour()
    }

    /// D on the stamp clock, into `out` (its storage reused): against its reference line
    /// once a second, and as read ten times a second.
    pub(crate) fn trace(&self, out: &mut DTrace) {
        out.points.clear();
        out.fine.clear();
        out.runs = Some(self.stamp_clock_runs());
        // A read between the once-a-second ones is put on the stamp clock by the offset of
        // the newest once-a-second read before it (the first, before those): that offset
        // moves by the time base's rate, nanoseconds a second, and by a move's size, which
        // puts the read microseconds off in time: nanoseconds of D.
        let mut on = self.on_stamps.iter().peekable();
        let mut off = on.peek().map(|&&(t, s)| i128::from(s) - i128::from(t));
        for &(at, d) in &self.fine {
            while let Some(&&(t, s)) = on.peek()
                && t <= at
            {
                off = Some(i128::from(s) - i128::from(t));
                on.next();
            }
            if let Some(o) = off
                && let Ok(s) = u64::try_from(i128::from(at) + o)
            {
                out.fine.push((s, d));
            }
        }
        out.line = self.detector.reference();
        let mut stamps = self.on_stamps.iter().peekable();
        for (at, d) in self.detector.samples() {
            while stamps.next_if(|&&(t, _)| t < at).is_some() {}
            if let Some(&&(t, s)) = stamps.peek()
                && t == at
            {
                out.points.push((s, at, d));
            }
        }
    }
}

/// L(D) over the reads `long`, once they span [`LONG_MIN_NS`].
fn long_line(long: &VecDeque<(u64, f64)>) -> Option<detect::Line> {
    let span = long.back()?.0.saturating_sub(long.front()?.0);
    (span >= LONG_MIN_NS)
        .then(|| detect::fit(long.iter().copied()))
        .flatten()
}

/// The journal's words for a newly held class of the stamp clock's run.
fn runs_told(r: StampClockRuns) -> String {
    match r {
        StampClockRuns::Steered => {
            "run with the steered time base: a move of the time base moves them".to_owned()
        }
        StampClockRuns::Free => {
            "run with the free-running clock: a move of the time base leaves them".to_owned()
        }
        StampClockRuns::NotMeasured(why) => {
            format!("on a clock not measured: {}", why.words())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_reads_nothing_is_told_and_without_a_clock_that_is_said() {
        let tb = TimeBase::new(None);
        let (state, runs) = if clocks::kernel().is_some() {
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
        assert!(d.line.is_none() && d.points.is_empty() && d.fine.is_empty());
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

#[cfg(test)]
#[path = "time_base/trace_tests.rs"]
mod trace_tests;
