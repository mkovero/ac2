//! Standing evidence (`docs/design/remote-auto.md` §5.1): the clocks between this rig and a
//! paired one from the timing mark on every `source/levels` frame, with no audio between
//! the rigs.
//!
//! A mark is a block's sample index with its capture time on the source's system time. This
//! rig's own mark (its newest stamped block, its stamp clock's line onto its system clock)
//! puts that system time on this rig's sample index, the quantity the joined feed measures
//! per audio block ([`local_at`] for both); the cross-rig rate is fitted over the same 60 s
//! and 40 s windows and judged by the same judge. Only the feed differs, so the relation is
//! there whether or not any audio streams. The bounds the windows are judged by widen by the
//! marks' own spread ([`super::standing_spread`]): their stamps swing with both hosts' wake
//! latency.
//!
//! Either rig's new incarnation or reopened stream starts the windows again: a sample index
//! then means something new. A hole in the marks themselves (by their own sample index and
//! system time, not by when they arrive: a link that stalls and then delivers everything
//! late has lost nothing) is a break in the windows: both sample indices kept counting
//! through it, but either system clock may have moved meanwhile, so the fit takes the two
//! sides as segments of their own, and the minute open at the hole counts again. A hole of
//! over a minute ([`Minutes::holes`]) also starts the count of marks again: minutes on
//! either side of it are not minutes in a row. What the closed minutes may say is
//! [`super::standing_verdict`]'s.
//!
//! A move of either side's capture stamps that its own watch told (`LevelsMark::moves`) is a
//! break like any other in the 40 s and 60 s windows, and starts the slow window again: the
//! marks of the seconds the watch needed to tell it were stamped on the line from before.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_core::clock_map::StampLine;
use ac2_core::clock_rate::RateWindow;
use ac2_proto::frame::{FrameStamp, SourceLevelsFrame};
use ac2_proto::model::{CantTellReason, Clocks};
use ac2_proto::units::{DaemonIncarnation, RigId, StreamEpoch};

use super::join::{CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S};
use super::peer_clock::{Evidence, Feed, SLOW_S};
use super::standing_spread::{MarkSpread, WindowSpread};
use super::standing_verdict::late;
use crate::jobs::meters::source_period;

/// A mark waits up to one `source/levels` period for its frame beside the link offset's
/// transit and periods; the late side allows it.
fn source_period_s() -> f64 {
    source_period().as_secs_f64()
}

/// This rig's own mark is taken as gone this long after the fan-out last wrote it (it
/// writes at every hand-off, tens of times a second): the stream stopped.
const LOCAL_STALE: Duration = Duration::from_secs(1);
/// No frame, or no mark paired, for this long by arrival: the feed is shown absent. The
/// link reports once a second, so one second of silence must not flip on a report's
/// timing.
pub(crate) const LAPSED: Duration = Duration::from_secs(2);
/// Marks this far apart by their own sample index or system time leave a hole in the
/// evidence: frames come 15 a second, so this is some thirty missing, not a late one.
const HOLE_S: f64 = 2.0;
/// A hole this long, s, is a whole minute missing.
const LONG_HOLE_S: f64 = 60.0;
/// A point a half-second in the slow window: its slope's error falls with the span, so a
/// coarser step than the minute's loses nothing, and the store stays the minute's size.
const SLOW_STEP_S: f64 = 0.5;
/// The slow window counts once its fit spans this much, and goes on counting while it spans
/// [`SLOW_KEEPS_S`]. The fit pools segments, each about its own mean, so a span a few seconds
/// short is still ten minutes of evidence: a capture break costs it up to a point's step, and
/// a hole of a few seconds its own length, and neither moves the slope, since a level that
/// moved across one lands in another segment. A hole longer than the margin ends the counting
/// until it has passed out of the window: what is left is then measurably less than ten
/// minutes.
const SLOW_SPANS_S: f64 = SLOW_S - 2.0 * SLOW_STEP_S;
const SLOW_KEEPS_S: f64 = SLOW_S - 10.0 * SLOW_STEP_S;
/// A mark's age says something about the system clocks only when it holds this long: transit
/// and credit only ever add age, so the least age over it bounds the late side, and one
/// stamp's jitter must not read as a clock ahead, so the greatest bounds the early side.
const AGE_WINDOW: Duration = Duration::from_secs(1);

/// Local sample index (fractional) captured at system time `system_ns`, given a reference
/// block `(sample, stamp)` and this rig's stamp clock on its system clock.
pub(crate) fn local_at(reference: (u64, u64), line: StampLine, rate: f64, system_ns: f64) -> f64 {
    let (ref_sample, ref_stamp) = reference;
    let ours = line.stamp_of(system_ns);
    ref_sample as f64 + (ours - ref_stamp as f64) * rate / 1e9
}

/// This rig's side of the pairing, as the fan-out last saw it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LocalMark {
    pub(crate) epoch: StreamEpoch,
    pub(crate) rate: u32,
    /// The newest stamped block: its first frame's index and capture stamp.
    pub(crate) reference: (u64, u64),
    pub(crate) line: StampLine,
    /// One past the newest captured sample when written.
    pub(crate) latest: u64,
    /// How far behind the present `latest` may lie when written (blocks wait for the
    /// hand-off) plus a device period of stamp jitter, frames.
    pub(crate) slack: u64,
    /// This rig's device period, frames.
    pub(crate) period: u32,
    /// Continuity breaks of the capture so far.
    pub(crate) breaks: u64,
    /// Of those, moves of the capture stamps the stream's own watch flagged (see
    /// [`ac2_proto::frame::LevelsMark::moves`]).
    pub(crate) moves: u64,
    pub(crate) at: Instant,
}

/// The cell the fan-out writes this rig's mark into and every link reads.
#[derive(Debug, Default)]
pub(crate) struct LocalClock(Mutex<Option<LocalMark>>);

impl LocalClock {
    pub(crate) fn set(&self, m: Option<LocalMark>) {
        if let Ok(mut g) = self.0.lock() {
            *g = m;
        }
    }

    /// The mark, unless the stream stopped writing it.
    pub(crate) fn get(&self, now: Instant) -> Option<LocalMark> {
        let m = (*self.0.lock().ok()?)?;
        (now.saturating_duration_since(m.at) < LOCAL_STALE).then_some(m)
    }
}

/// Why no marks feed the windows now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Absent {
    /// This rig has no stream (or its stream stopped).
    OurStream,
    /// No frame from the other rig.
    TheirFrames,
    /// Frames come without marks, or none could be paired.
    Marks,
}

/// The whole minutes of marks closed since the windows last started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Minutes {
    /// Counts the starts: a new one is a new count.
    pub(crate) series: u64,
    /// Holes in the marks (over 2 s, or a step back) in this series: the minute open at
    /// one was dropped.
    pub(crate) gaps: u64,
    /// Of those, holes of over a minute (or a step back): one more is a new count.
    pub(crate) holes: u64,
    pub(crate) closed: u64,
    /// The long window's figure as the newest closed, ppm; `None`: too thin to fit.
    pub(crate) last: Option<f64>,
}

/// What the standing feed reports, once a second.
#[derive(Debug, Clone)]
pub(crate) struct StandingReport {
    /// The cross-rig rate over the long and the short window: (ppm, span s).
    pub(crate) long: Option<(f64, f64)>,
    pub(crate) short: Option<(f64, f64)>,
    /// Over the slow window, while it counts (see [`SLOW_SPANS_S`]) and marks feed it.
    pub(crate) slow: Option<(f64, f64)>,
    /// Whether the slow window counts, fed now or not.
    pub(crate) slow_full: bool,
    /// How long marks were paired, from the first since the windows (re)started or the last
    /// hole of over a minute, to the newest.
    pub(crate) marks_for: Option<Duration>,
    /// The marks held in this rig's future over a second: the other rig's system clock is
    /// ahead by at least this, s.
    pub(crate) ahead: Option<f64>,
    /// The least age of the marks over a second, s, and what the link offset in force may
    /// leave beside it (this rig's hand-off lag, a period of jitter, a frame period); the
    /// device periods (ours, theirs), s, for the default link offset.
    pub(crate) least_age: Option<f64>,
    pub(crate) allow: f64,
    pub(crate) periods: (f64, f64),
    /// While fed.
    pub(crate) minutes: Option<Minutes>,
    pub(crate) absent: Option<Absent>,
    /// The two streams' nominal rates differ: (theirs, ours).
    pub(crate) other_rate: Option<(u32, u32)>,
    /// The other rig's newest frame, while frames come.
    pub(crate) levels: Option<Arc<SourceLevelsFrame>>,
    /// The marks' spread each window is judged by.
    pub(crate) spread: WindowSpread,
}

/// The run both sample indices belong to: either side's new one starts the windows again.
type Run = (DaemonIncarnation, StreamEpoch, StreamEpoch);

/// The standing feed of one paired rig.
pub(crate) struct StandingFeed {
    long: RateWindow,
    short: RateWindow,
    slow: RateWindow,
    run: Option<Run>,
    rate: u32,
    since: Option<Instant>,
    last_frame: Option<Instant>,
    last_mark: Option<Instant>,
    /// The newest mark's sample index and system time, for holes.
    newest: Option<(u64, u64)>,
    /// A hole came at a mark that was not pushed: the next pushed one breaks the windows.
    unpushed_hole: bool,
    breaks: Option<(u64, u64)>,
    /// Flagged moves of the stamps, (theirs, ours), as the newest mark said.
    moves: Option<(u64, u64)>,
    /// Ages of the marks over the last [`AGE_WINDOW`], s, and since when they are kept.
    ages: VecDeque<(Instant, f64)>,
    ages_since: Option<Instant>,
    /// This rig's hand-off lag and a period of stamp jitter, s, as its last mark said.
    slack: f64,
    periods: (f64, f64),
    /// The minutes closed, and the other rig's sample index the open one began at.
    minutes: Minutes,
    minute_from: Option<u64>,
    other_rate: Option<(u32, u32)>,
    no_local: bool,
    levels: Option<Arc<SourceLevelsFrame>>,
    spread: MarkSpread,
    /// The slow window counts (see [`SLOW_SPANS_S`]).
    slow_full: bool,
}

impl Default for StandingFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl StandingFeed {
    pub(crate) fn new() -> Self {
        Self {
            long: RateWindow::new(1.0, CROSS_LONG_S, CROSS_STEP_S),
            short: RateWindow::new(1.0, CROSS_SHORT_S, CROSS_STEP_S),
            slow: RateWindow::new(1.0, SLOW_S, SLOW_STEP_S),
            run: None,
            rate: 0,
            since: None,
            last_frame: None,
            last_mark: None,
            newest: None,
            unpushed_hole: false,
            breaks: None,
            moves: None,
            ages: VecDeque::new(),
            ages_since: None,
            slack: 0.0,
            periods: (0.0, 0.0),
            minutes: Minutes {
                series: 0,
                gaps: 0,
                holes: 0,
                closed: 0,
                last: None,
            },
            minute_from: None,
            other_rate: None,
            no_local: false,
            levels: None,
            spread: MarkSpread::new(),
            slow_full: false,
        }
    }

    /// The windows and everything counted with them start again.
    fn restart(&mut self, run: Run, rate: u32) {
        let r = f64::from(rate);
        self.long = RateWindow::new(r, CROSS_LONG_S, CROSS_STEP_S);
        self.short = RateWindow::new(r, CROSS_SHORT_S, CROSS_STEP_S);
        self.slow = RateWindow::new(r, SLOW_S, SLOW_STEP_S);
        self.run = Some(run);
        self.rate = rate;
        self.since = None;
        self.last_mark = None;
        self.newest = None;
        self.unpushed_hole = false;
        self.breaks = None;
        self.moves = None;
        self.ages.clear();
        self.ages_since = None;
        self.minutes = Minutes {
            series: self.minutes.series + 1,
            gaps: 0,
            holes: 0,
            closed: 0,
            last: None,
        };
        self.minute_from = None;
        self.spread.restart();
    }

    /// One frame of the other rig as received at `now`, stamped `stamp`; `local`: this
    /// rig's mark; `their_period`: the other rig's device period, frames, when known.
    pub(crate) fn frame(
        &mut self,
        stamp: &FrameStamp,
        f: Arc<SourceLevelsFrame>,
        local: Option<LocalMark>,
        their_period: Option<u32>,
        now: Instant,
    ) {
        self.last_frame = Some(now);
        let mark = f.meta.mark;
        let theirs = f.meta.sample_rate_hz;
        self.levels = Some(f);
        self.no_local = local.is_none();
        let Some(local) = local else {
            // Without a stream here there is no rate of this rig's to differ from.
            self.other_rate = None;
            return;
        };
        if theirs != local.rate {
            // Rates apart are two clocks the transfer functions cannot join, whatever the
            // marks would say: nothing is fitted.
            self.other_rate = Some((theirs, local.rate));
            self.run = None;
            return;
        }
        self.other_rate = None;
        let Some(mark) = mark else {
            return;
        };
        let run = (stamp.daemon_incarnation, stamp.stream_epoch, local.epoch);
        if self.run != Some(run) {
            self.restart(run, local.rate);
        }
        let rate = f64::from(local.rate);
        // A frame whose block had no capture stamp carries the mark before it again.
        if self
            .newest
            .is_some_and(|(sample, _)| sample == mark.sample.0)
        {
            return;
        }
        // Seconds of the marks' own time missing; a step back is a hole of unknown length.
        let missing = self.newest.map(|(sample, system)| {
            if mark.sample.0 < sample || mark.system_ns <= system {
                f64::INFINITY
            } else {
                ((mark.sample.0 - sample) as f64 / rate)
                    .max((mark.system_ns - system) as f64 * 1e-9)
            }
        });
        let hole = missing.is_some_and(|s| s > HOLE_S);
        if hole {
            // The open minute spans the hole: it counts again from here.
            self.minute_from = None;
            self.ages.clear();
            self.ages_since = None;
            self.minutes.gaps += 1;
        }
        if missing.is_some_and(|s| s > LONG_HOLE_S) {
            self.minutes.holes += 1;
            self.since = None;
        }
        self.newest = Some((mark.sample.0, mark.system_ns));
        let at = local_at(local.reference, local.line, rate, mark.system_ns as f64);
        if at < 0.0 {
            self.unpushed_hole |= hole;
            return;
        }
        let breaks = (mark.breaks, local.breaks);
        let broke = hole
            || std::mem::take(&mut self.unpushed_hole)
            || self.breaks.is_some_and(|b| b != breaks);
        self.breaks = Some(breaks);
        let moves = (mark.moves, local.moves);
        if self.moves.is_some_and(|m| m != moves) {
            self.restart_slow(rate);
        }
        self.moves = Some(moves);
        let ns = (at * 1e9 / rate) as u64;
        self.long.push(mark.sample.0, ns, broke);
        self.short.push(mark.sample.0, ns, broke);
        self.slow.push(mark.sample.0, ns, broke);
        self.spread.mark(mark.sample.0, ns, local.rate, broke, now);
        self.since.get_or_insert(now);
        self.last_mark = Some(now);
        self.minute(mark.sample.0, rate);
        self.age(local, at, their_period, now);
    }

    /// A side's stamps moved against its count and its watch told it: the marks of the
    /// seconds before it told slid from the old line to the new, a ramp the segment break
    /// leaves in the old segment. On the 40 s and 60 s windows it rolls out within a minute;
    /// on the slow window it would pull the fit for ten (a ramp over the last share `a` of a
    /// segment tilts the segment's slope by 3a² times the ramp's: 20 ms over 10 s of ten
    /// minutes reads 1.7 ppm), so that window starts again empty, its figure withheld until
    /// it spans its length wholly after the move.
    fn restart_slow(&mut self, rate: f64) {
        self.slow = RateWindow::new(rate, SLOW_S, SLOW_STEP_S);
        self.slow_full = false;
    }

    /// Closes a whole minute of marks at the other rig's sample `sample`, keeping the long
    /// window's figure then.
    fn minute(&mut self, sample: u64, rate: f64) {
        let from = *self.minute_from.get_or_insert(sample);
        if (sample.saturating_sub(from) as f64) < CROSS_LONG_S * rate {
            return;
        }
        self.minute_from = Some(sample);
        self.minutes.closed += 1;
        self.minutes.last = self.long.rate().map(|r| r.ppm);
    }

    /// How long before the present the mark was captured, by system time: transit only ever
    /// adds to it, this rig's hand-off lag and a period of stamp jitter may take from it.
    fn age(&mut self, local: LocalMark, at: f64, their_period: Option<u32>, now: Instant) {
        let rate = f64::from(local.rate);
        let present =
            local.latest as f64 + now.saturating_duration_since(local.at).as_secs_f64() * rate;
        while self
            .ages
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > AGE_WINDOW)
        {
            self.ages.pop_front();
        }
        self.ages.push_back((now, (present - at) / rate));
        self.ages_since.get_or_insert(now);
        self.slack = local.slack as f64 / rate;
        let ours = f64::from(local.period) / rate;
        self.periods = (ours, their_period.map_or(ours, |p| f64::from(p) / rate));
    }

    /// The feed as it stands at `now`.
    pub(crate) fn report(&mut self, now: Instant) -> StandingReport {
        let fresh =
            |t: Option<Instant>| t.is_some_and(|t| now.saturating_duration_since(t) < LAPSED);
        let absent = if !fresh(self.last_frame) {
            Some(Absent::TheirFrames)
        } else if self.no_local {
            Some(Absent::OurStream)
        } else if self.other_rate.is_some() {
            None
        } else if !fresh(self.last_mark) {
            Some(Absent::Marks)
        } else {
            None
        };
        let cross = |r: ac2_core::clock_rate::ClockRate| (r.ppm, r.span_s);
        let fed = self.run.is_some() && absent.is_none() && self.other_rate.is_none();
        let settled = fed
            && self
                .ages_since
                .is_some_and(|t| now.saturating_duration_since(t) >= AGE_WINDOW);
        let ages = || self.ages.iter().map(|(_, a)| *a);
        let greatest = ages().fold(f64::NEG_INFINITY, f64::max);
        let slack = self.slack;
        let slow = self.slow.rate();
        let need = if self.slow_full {
            SLOW_KEEPS_S
        } else {
            SLOW_SPANS_S
        };
        self.slow_full = slow.is_some_and(|r| r.span_s >= need);
        StandingReport {
            long: self.long.rate().filter(|_| fed).map(cross),
            short: self.short.rate().filter(|_| fed).map(cross),
            slow: slow.filter(|_| fed && self.slow_full).map(cross),
            slow_full: self.slow_full,
            marks_for: self
                .since
                .zip(self.last_mark)
                .filter(|_| fed)
                .map(|(s, l)| l.saturating_duration_since(s)),
            ahead: (settled && greatest < -slack).then(|| -greatest - slack),
            least_age: settled.then(|| ages().fold(f64::INFINITY, f64::min)),
            allow: slack + source_period_s(),
            periods: self.periods,
            minutes: fed.then_some(self.minutes),
            absent,
            other_rate: self.other_rate.filter(|_| fresh(self.last_frame)),
            levels: self.levels.clone().filter(|_| fresh(self.last_frame)),
            spread: self.spread.windows(CROSS_LONG_S, CROSS_SHORT_S),
        }
    }
}

/// Both rigs as the judge sees them beside a standing report: (rig, clocks) each (the other's
/// `None` until heard), whether both capture with stamps, the link offset set (s), whether
/// the link is up and whether the operator states one sample clock.
pub(crate) struct Sides<'a> {
    pub(crate) ours: (RigId, &'a Clocks),
    pub(crate) theirs: (RigId, Option<&'a Clocks>),
    pub(crate) capture_stamps: bool,
    pub(crate) set_offset: Option<f64>,
    pub(crate) up: bool,
    /// The operator states the two share one sample clock.
    pub(crate) stated: bool,
}

/// The evidence the judge reads from `report` (`None`: none heard yet); `absent`: why no marks
/// feed it, if so, which leaves the windows unread.
pub(crate) fn evidence<'a>(
    sides: Sides<'a>,
    report: Option<&StandingReport>,
    absent: Option<CantTellReason>,
) -> Evidence<'a> {
    let fed = report.filter(|_| absent.is_none());
    Evidence {
        ours: sides.ours,
        theirs: sides.theirs,
        capture_stamps: sides.capture_stamps,
        long: fed.and_then(|r| r.long),
        short: fed.and_then(|r| r.short),
        feed: Feed::Standing {
            spread: report.map_or_else(WindowSpread::unmeasured, |r| r.spread),
            slow: fed.and_then(|r| r.slow),
            full: report.is_some_and(|r| r.slow_full),
        },
        streaming_for: fed.and_then(|r| r.marks_for),
        disagree: fed.and_then(|r| r.ahead),
        agree_again: false,
        late: fed.and_then(|r| late(r, sides.set_offset)),
        absent: absent.unwrap_or(CantTellReason::NoMarks),
        other_rate: report.and_then(|r| r.other_rate).filter(|_| sides.up),
        track: None,
        sent: false,
        stated: sides.stated,
    }
}

/// [`evidence`] of report `r` with both rigs' clocks, linked, no link offset set, absent as
/// the report says.
#[cfg(test)]
pub(crate) fn evidence_of<'a>(
    ours: &'a Clocks,
    theirs: &'a Clocks,
    r: &StandingReport,
) -> Evidence<'a> {
    let sides = Sides {
        ours: (RigId(1), ours),
        theirs: (RigId(2), Some(theirs)),
        capture_stamps: true,
        set_offset: None,
        up: true,
        stated: false,
    };
    evidence(sides, Some(r), r.absent.map(|_| CantTellReason::NoMarks))
}

#[cfg(test)]
#[path = "standing_tests.rs"]
mod tests;
