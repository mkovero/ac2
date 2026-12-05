//! A measurement-only shadow of a capture line built from callback wake times, journalled
//! beside today's capture stamps so a night's records can decide whether such a line is
//! worth building.
//!
//! # Why
//!
//! A capture stamp is the audio server's filtered cycle time. That filter follows the level
//! of the host's callback wake lateness, so the stamps can move by a hundred microseconds
//! over a second or two while neither the audio clock nor system time moved. A device's
//! sample clock cannot do that against a host crystal (100 µs in 2 s is 50 ppm held for
//! 2 s), so such a move is latency. Whether any line built from wake times is steadier than
//! the stamps is open; this module only records the evidence.
//!
//! # What is recorded
//!
//! Per capture stream (not a replay, whose stamps are its sample index), fed once per block
//! on the fan-out thread, after the hand-off's pops, with the block's first frame, its
//! callback entry time and its capture stamp (both on the stream's stamp clock) and the
//! daemon's wall clock when the block was popped:
//!
//! - a **frozen reference line**: stamp-clock time against frame index, least squares over
//!   the least-late wake of each of the first 60 whole seconds after the stream opened or
//!   after a discontinuity, then never updated, so every later figure is against one fixed
//!   line. A notice names it when it freezes (`line N of the stream opened at` a Unix
//!   second: the counter starts at 1 on each stream open); every minute row names it by
//!   that counter, its epoch (frame, the integer host ns of the line's origin and the
//!   fitted offset from it) and its rate against nominal;
//! - **per second**: the least-late wake ("floor"), the mean wake, the mean capture stamp
//!   and the mean of stamp minus wake, each against the frozen line; the shadow fitter's
//!   ([`CaptureLine`]) line at the second's first block against the frozen line; the
//!   fitter's lag and uncertainty. A backend with no capture stamp of its own (its stamp is
//!   the wake) reads `stamp -` and `srv-cb -`, said once when the line freezes;
//! - a **minute row** of those seconds' spreads (fitter line included), the fitter's state,
//!   this minute's floor slope against the frozen line, and counts of blocks, breaks and
//!   blocks without a wake time (skipped);
//! - a **seconds row** each minute, after its minute row (`wake shadow, seconds:`): the
//!   Unix second of the wall minute's first second, the line as its counter and the Unix
//!   second its stream opened (`line 3/1764892801`: the counter starts at 1 on every open,
//!   so only the pair names one frozen line), then for floor, stamp and fitter line in
//!   turn the 60 per-second residuals against the frozen line in whole tenths of a µs,
//!   written as the minute's median followed by each second's difference from it (value =
//!   median + difference), in wall-second order; a second with no value reads `-`, a
//!   median beyond ±9 999 999 (1 s) or a difference beyond ±9 999 (1 ms, 25 times the step
//!   rule's gate) reads `over`. A minute cut short ends its seconds row as its minute row
//!   ends (`; ended by a break (flag)`, `; stream stopped`, `; wall time and frame count
//!   disagree by N s`);
//! - **second rows only around an event**: a floor, stamp or fitter line more than
//!   [`EVENT_NS`] off the least-squares trend of its previous 30 s (extrapolated to the
//!   second) opens a window of the 10 s before and 20 s after; a trend, not a level, so a
//!   crystal's steady offset rate against the frozen line never trips it. The gate sits
//!   just under the step rule's of about 50 µs, so every would-be trip lies inside a window.
//!   The event's header names all three series' distance from their trends, whichever
//!   tripped it;
//! - an **hourly row**: per series, after one straight line per 10 minutes per frozen line
//!   is taken out (see below), the robust spread, the peak-to-peak, the signed least and
//!   most, and the longest run of consecutive seconds beyond ±40 µs; per series how often
//!   it stood beyond the event gate; events, the fitter's settled share, the shadow's own
//!   cost, the rows it withheld and the bytes it journalled. Each figure is taken twice,
//!   with the 10-minute pieces on the wall's 10 minutes and with them 5 minutes off, and
//!   the larger is printed: a level step on a piece's edge is otherwise absorbed by the
//!   two lines either side of it. The hour's edge is a piece's edge on the wall's 10
//!   minutes, so the placement 5 minutes off takes the last hour's last 5 minutes of
//!   seconds into its first piece (fixed storage): the hourly figures then have every edge,
//!   the hour's included, mid-piece once (only a close for a disagreement, a break and the
//!   stream's start and stop still cut a piece in both);
//! - a **notice** at every discontinuity (the line that ended, when, why), at a line's
//!   freeze, and when a whole minute brought no wake time.
//!
//! Seconds, minutes and hours are cut on the daemon's wall clock, so two hosts' rows cover
//! the same wall seconds to within their system-time agreement; residuals stay on the
//! stamp clock, only the bucketing uses wall time. A hand-off pops its blocks at one
//! instant, so the shadow reads each block's wall time from its frames: the newest block's
//! end at the least pop lateness seen over the last 10 to 20 s of audio, earlier blocks by
//! the audio captured after them. A batch of blocks then spreads over the seconds it was
//! captured in, and no second is left empty because its blocks were popped in the next.
//! Each minute row and event header carries the Unix time of its first block (`at s.ms`),
//! each second row its wall second. Wall time and frame count disagreeing by more than
//! [`STEP_NS`] (a stepped clock, or a fan-out stalled that long: the shadow cannot tell
//! them apart) closes the buckets, marked `wall time and frame count disagree by N s`, at
//! most once per [`BREAK_GAP_S`] of audio; disagreements in between are counted in the next
//! such close, and their blocks are placed by the frames. A minute cut short (a line's
//! first, a break, a disagreement, the stream's stop) says how many seconds it holds
//! (`n s`), as every minute row does, and its minute and seconds rows end with what cut it.
//! The first and last seconds of such a minute hold fewer blocks than a whole second: the
//! floor of fewer blocks is a minimum over fewer wakes, biased late. The minute after a
//! disagreement starts on a second cut short the same way. A wall clock stepped back
//! files later seconds under wall seconds already written, so two seconds rows of one
//! line can cover the same wall seconds; the later row is the one to keep.
//!
//! Nothing here reaches a stamp, a relation, a meter or the wire: [`WakeShadow::block`]
//! reads a block and returns nothing, and the module's only output is journal lines.
//!
//! # Its cost inside the fan-out's load figure
//!
//! The shadow runs inside the fan-out's pass, after every pop of it, so a pass in which it
//! writes rows delays no block's wall reading; its time is part of the pass-load figure on
//! the health meter. In an optimised build, over a simulated hour of 256-frame blocks at
//! 48 kHz, it costs about 50 ns a block on the mean, fitter included. A pass that closes a
//! second adds the second's figures and three 30-point trend fits; the first pass of a
//! wall hour carries the closing hour's statistics over its 3600 seconds twice (once with
//! the 300 carried in from the hour before), about
//! 0.4 ms: the hourly row prints the close that began its hour (`hour close µs`) apart
//! from the per-block mean and maximum of its other blocks (`cost per block`).
//!
//! The passes that write rows cost more, and they come exactly at the events under study:
//! an event writes its header and 11 second rows in one pass, and every row is one journal
//! entry plus one line in the daemon's log file. The write is measured live, and the
//! hourly row reports it (`rows N longest write µs`). So the load figure's peak rises at
//! the shadow's own events; a reader of that figure during the night subtracts the hourly
//! row's longest write before reading a peak at an event as the fan-out's own.
//!
//! # Journal volume
//!
//! Text bytes per row as written (the simulated stream's rows): a minute row 350 to 410
//! (bounded under 600 for any input, by test), a seconds row about 450 on a quiet stream
//! and about 870 where the residuals move by tens of µs within a minute (bounded at 1300
//! for any input, by test: 73 of prefix with both Unix seconds at their 11 digits and the
//! line counter at 10, 19 of series names, three medians of at most 8 characters, 180
//! differences of at most 6 and the longest end, 102: 1298), an hourly row about 600
//! (bounded under 900), a second row about 160, an
//! event header about 210, a capped-event line about 105, a break notice about 95, a
//! freeze notice 140 (240 naming a backend without capture stamps). Every row also costs a
//! prefix of about 55 B (time, level, target) and, in the journal, an entry's overhead of
//! a few hundred bytes (its fields and indices; about 550 B taken here); a second copy,
//! text plus prefix, goes to the daemon's own capped log file.
//!
//! Steady, per stream: 1440 minute rows, 1440 seconds rows and 24 hourly rows a day are
//! 1.2 MB of text (1.8 MB where the residuals move), 1.4 MB (2.0 MB) in the log file, and
//! in the journal about 2.8 MB a day (3.4 MB; 1.0 to 1.2 kB a row).
//!
//! Worst case an hour, on top of that, in the journal: [`MAX_EVENTS_PER_HOUR`] event
//! windows of 32 rows (960 rows, about 0.7 MB); past them, or between two windows less
//! than a minute apart, one event line per [`AFTER_S`] s at most, 180 (about 0.12 MB); one
//! break notice per [`BREAK_GAP_S`] s at most, 360 (about 0.23 MB; more breaks are counted
//! in the next notice and the hourly row); a line needs 61 s to freeze, so at most 59
//! minute and seconds rows cut short by a break and 59 freeze notices (about 0.17 MB).
//! About 1.2 MB an hour, 29 MB a day per stream in the journal and 9 MB a day in the log
//! file, against the steady 2.8 MB a day of a quiet host. A wall clock that keeps
//! disagreeing with the frames adds at most one close per [`BREAK_GAP_S`] s, three rows
//! each, about 1.2 MB an hour more.
//!
//! A journal may drop, silently, every message of a service beyond a rate (100 per 30 s is
//! common), and the daemon's own messages share it. So the shadow counts its own rows per
//! [`BUDGET_S`] s of audio against a budget of [`BUDGET`]. A journal counts wall time and
//! the budget audio: after a stall shorter than the disagreement threshold the queued
//! audio pops at once, and the capture ring holds about 2 s of it, so 30 s of wall time
//! pops at most about 32 s of audio. With spans of 30 s that could touch three spans, 120
//! rows; spans of 35 s keep it to two, at most 80 rows per 30 s of wall time, under the
//! 100. (A longer stall overruns the ring; what it lost is a gap in the frames, not audio
//! popped.) Minute, seconds and hourly rows are never
//! withheld; [`RESERVE`] of the budget is theirs, the most a span can bring of them: one
//! wall-minute turn (minute, seconds and hourly rows, 3; turns are 60 s apart on the wall
//! clock as the frames carry it, more than a span), one frozen line's minute cut by a
//! break (minute and seconds rows, 2; a line needs 61 s to freeze) and the stream's stop
//! (3). A close for a
//! disagreement of wall time and frames is made only while [`STEP_ROWS`] of the rest are
//! free, its own three rows and those of a turn it may bring forward; otherwise it waits
//! and is counted. Every other row (notices, second rows, event lines) is withheld once
//! [`BUDGET`] − [`RESERVE`] = 32 of them were written in the span, a close counting
//! [`STEP_ROWS`]; one event window fits. The hourly row says how many were withheld.
//! Event windows open at least [`WINDOW_GAP_S`] s of audio apart, so two never share a
//! span; a move between them writes its one line.
//!
//! # What a night must show
//!
//! Two hosts share one audio clock but not one crystal. Each host's residuals are on its
//! own stamp clock, which runs on its own bare crystal; so host A minus host B carries
//! crystal A minus crystal B in stamp, floor and fitter line alike. A straight line taken
//! out per hour is not enough: a 0.05 ppm change of rate across an hour leaves about 22 µs
//! of curvature (Δf·T/8), which would fail every candidate. Crystals move slowly and
//! smoothly while latency levels move in seconds, so the difference is judged after one
//! straight line per 10 minutes per pair of frozen lines (one of each host) is taken out:
//! a relative crystal change of 0.01 ppm across 10 minutes leaves under 1 µs (Δf·T/8). A
//! wake-based candidate (the floor, or the fitter's line) is worth building only if, over a
//! night, its A−B difference so detrended
//!
//! - (a) stays within ±20 µs peak (7° at 1 kHz), and
//! - (b) has no excursion beyond 40 µs lasting 4 consecutive seconds (what trips the step
//!   rule),
//!
//! while today's stamp fails (a) or (b) in the same night. If no candidate meets both, the
//! stamps of that host carry the measured spread as their stated uncertainty and the line
//! is not built.
//!
//! The rule is decided offline from the two hosts' `seconds:` rows, by
//! `tools/experiments/wake_shadow/night.py` (its `--selftest` judges rows this module's
//! simulation wrote). Per host it reads each row's Unix second S, its line (counter and
//! stream-open second: the pair is the line's key) and, per series, the median M and the
//! 60 differences; the value of second S + k is (M + d_k) / 10 µs, none where either reads
//! `-`. A difference reading `over` is a second more than a millisecond off its minute's
//! median: it stays out of the fits below and counts as beyond both gates. Of a row whose
//! minute was cut short (it ends with what cut it) the first and last seconds with a value
//! are dropped, as is the first of the row after a disagreement; where two rows of one key
//! cover the same seconds, the later row's are kept.
//!
//! It pairs host A's and host B's values of the same Unix second, series by series, within
//! each pair of keys (one of each host), and subtracts. Pairing by Unix second holds only
//! while the two hosts' system clocks agree well under a second: a second's values are
//! means and minima over that wall second's blocks, and a level that moved during it is
//! split differently on two hosts whose seconds start apart. It cuts the differences into
//! pieces of 10 wall minutes per pair of keys, fits one straight line per piece against
//! the Unix second and takes it out; a piece of under 120 paired seconds is not judged.
//! It does so twice, with the pieces on the wall's 10 minutes and with them 5 minutes off,
//! as the hourly row does, and takes the worse of the two: (a) is the largest absolute
//! value left and (b) the longest run of consecutive seconds beyond ±40 µs.

//! Each host's hourly row gives the per-host reading of the same figures before any
//! difference is taken: the detrended least and most, the peak-to-peak and the longest run
//! beyond ±40 µs per series, and how often each series stood beyond the event gate (so a
//! candidate holding while the stamp fails stays countable past the shown windows). A
//! series that already fails on one host fails the difference too, unless the other host
//! moved with it the same second; a series that holds on both hosts within ±10 µs holds
//! the difference within ±20 µs.
//!
//! The comparison is biased towards today's stamp: the stamp series is a per-second MEAN of
//! the blocks' stamps and the floor a per-second MINIMUM of their wakes, so the stamps'
//! block-to-block jitter is averaged out of the stamp series and never counted against it,
//! while the floor keeps the scatter of a minimum. A candidate that wins against that
//! handicap wins. The rate in ppm, printed to 3 decimals in the epoch, is there to identify
//! a line; it vanishes in the 10-minute detrend and is no figure of merit.
//!
//! Movement slower than the 10-minute window cannot be told from crystal wander by this
//! record. The limit: through the audio server only a thread's wake time is visible, never
//! the interrupt's own time, so a floor that moves cannot be split into an interrupt-level
//! and a scheduling-level part.

use std::fmt;

use ac2_core::capture_line::{CaptureLine, CaptureLineConfig, CaptureLineState, LineMode};

use crate::fanout::Block;

mod events;
mod feed;
mod place;
mod rows;
mod stats;
#[cfg(test)]
mod tests;

use place::WallMap;
use rows::Fit;

/// A move larger than this against a series' own trend of the previous [`TREND_S`] opens
/// an event window. Just under the step rule's gate of about 50 µs.
pub(crate) const EVENT_NS: f64 = 40_000.0;
/// Event windows shown an hour; more are written one line each.
pub(crate) const MAX_EVENTS_PER_HOUR: u32 = 30;
/// Wall time and frames that disagree this far: a stepped clock or a fan-out stalled
/// longer than the capture ring holds. Wider than an ordinary stall, which delays a
/// hand-off's wall reading by up to a second.
pub(crate) const STEP_NS: f64 = 2e9;
/// Least seconds of audio between two break notices, and between two closes for a
/// disagreement of wall time and frames; those in between are counted.
pub(crate) const BREAK_GAP_S: u64 = 10;
/// Least seconds of audio between the triggers of two event windows.
const WINDOW_GAP_S: u64 = 60;
/// Rows written per [`BUDGET_S`] of audio, at most. The span is longer than a journal's
/// 30 s by more than the capture ring's 2 s of backlog, so 30 s of wall time pops audio
/// from two spans at most.
const BUDGET: u32 = 40;
const BUDGET_S: u64 = 35;
/// The budget kept for the rows never withheld (see the module's journal volume).
const RESERVE: u32 = 8;
/// Budget a close for a disagreement of wall time and frames needs free.
const STEP_ROWS: u32 = 6;
/// Seconds of audio over which the wall map takes its least pop lateness; the map follows
/// a wall clock running slow of the frames within two of them.
const MAP_SPAN_S: u64 = 10;
/// Seconds per minute row, and of least-late wakes the frozen line is fitted on.
const MINUTE_S: usize = 60;
/// Seconds an hourly row covers.
const HOUR_S: usize = 3600;
/// Seconds per piece of the hourly detrend: a crystal's change of rate across it leaves
/// well under a µs of curvature.
const PIECE_S: u64 = 600;
/// Seconds of an hour carried into the next for the pieces 5 minutes off the wall's
/// 10 minutes, so the piece across the hour's edge is whole there.
const CARRY_S: usize = PIECE_S as usize / 2;
/// Seconds kept for the event windows: the trend's span and the window's lead.
const RING_S: usize = 40;
const TREND_S: usize = 30;
/// Least seconds a trend is drawn through.
const TREND_MIN_S: usize = 20;
const BEFORE_S: usize = 10;
const AFTER_S: u32 = 20;

/// Which kind of journal row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Notice,
    Break,
    Minute,
    Seconds,
    Second,
    Event,
    Hour,
}

impl Row {
    /// Rows the budget may hold back: all but the minute, seconds and hourly rows, which
    /// the reserve covers.
    fn withholdable(self) -> bool {
        !matches!(self, Self::Minute | Self::Seconds | Self::Hour)
    }
}

/// Where rows go.
pub(crate) trait Out {
    fn row(&mut self, kind: Row, text: &str);
}

/// The daemon's journal.
#[derive(Debug, Default)]
pub(crate) struct Journal;

impl Out for Journal {
    fn row(&mut self, _kind: Row, text: &str) {
        tracing::info!("{text}");
    }
}

/// The shadow of one capture stream; inert for a replay. Dropping it writes the last
/// partial minute and hour.
pub(crate) struct WakeShadow<O: Out = Journal>(Option<Box<Shadow<O>>>);

impl WakeShadow<Journal> {
    pub(crate) fn new(rate: f64, replay: bool) -> Self {
        Self::with_out(rate, replay, Journal)
    }
}

impl<O: Out> WakeShadow<O> {
    pub(crate) fn with_out(rate: f64, replay: bool, mut out: O) -> Self {
        if replay {
            return Self(None);
        }
        match CaptureLine::new(&CaptureLineConfig::new(rate)) {
            Ok(fitter) => Self(Some(Box::new(Shadow::new(rate, Box::new(fitter), out)))),
            Err(e) => {
                let text =
                    format!("wake shadow: no capture line at {rate} Hz ({e}); nothing measured");
                out.row(Row::Notice, &text);
                Self(None)
            }
        }
    }

    /// One captured block, in stream order. Reads it, returns nothing.
    pub(crate) fn block(&mut self, b: &Block) {
        if let Some(s) = &mut self.0 {
            s.block(b);
        }
    }

    #[cfg(test)]
    pub(crate) fn out(&self) -> Option<&O> {
        self.0.as_ref().map(|s| &s.out)
    }
}

/// Why a line ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The backend flagged the block as breaking continuity.
    Flag,
    /// The sample index ran backwards.
    IndexBack,
    /// The sample index skipped more than a second.
    IndexGap,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Flag => "flag",
            Self::IndexBack => "index back",
            Self::IndexGap => "index gap",
        })
    }
}

/// What closed a minute or an hour.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    /// The wall clock's turn.
    Turn,
    /// Wall time ran `by_ns` off what the frames say; `untold` more such disagreements
    /// came since the last close for one.
    Stepped {
        by_ns: f64,
        untold: u32,
    },
    Break(Reason),
    Stop,
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Turn => Ok(()),
            Self::Stepped { by_ns, untold } => {
                write!(
                    f,
                    "; wall time and frame count disagree by {} s",
                    rows::Signed(by_ns / 1e9)
                )?;
                if *untold > 0 {
                    write!(f, " ({untold} more since the last such close)")?;
                }
                Ok(())
            }
            Self::Break(r) => write!(f, "; ended by a break ({r})"),
            Self::Stop => f.write_str("; stream stopped"),
        }
    }
}

/// The series an event and the hourly figures are judged on, in the rows' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Series {
    Floor,
    Stamp,
    Fit,
}

impl Series {
    const ALL: [Self; 3] = [Self::Floor, Self::Stamp, Self::Fit];

    fn name(self) -> &'static str {
        match self {
            Self::Floor => "floor",
            Self::Stamp => "stamp",
            Self::Fit => "fit",
        }
    }

    /// The second's value against the frozen line, ns.
    fn of(self, s: &Sec, f: &Frozen) -> f64 {
        match self {
            Self::Floor => s.floor_r(f),
            Self::Stamp => s.stamp_r(f),
            Self::Fit => s.fit_r(f),
        }
    }

    /// An hour's second: frames past its first block where the evidence was, and value.
    fn hour(self, h: &HourSec) -> (f64, f64) {
        match self {
            Self::Floor => (h.floor_x, h.floor),
            Self::Stamp => (h.stamp_x, h.stamp),
            Self::Fit => (0.0, h.fit),
        }
    }
}

/// One second, residuals against the line's nominal origin (ns); NaN where absent.
#[derive(Debug, Clone, Copy, Default)]
struct Sec {
    /// Seconds since the line's origin, counted.
    seq: u64,
    /// The wall second, and the wall time of its first block (Unix ns).
    wall_s: u64,
    at_ns: u64,
    /// The second's first block's first frame.
    frame: u64,
    floor: f64,
    /// Frames from `frame` to the floor's block, to the mean block, and to the mean of
    /// the blocks with a capture stamp: the frozen line is taken where the evidence was,
    /// since its rate off nominal tilts every residual by up to 300 µs a second.
    floor_x: f64,
    mean_x: f64,
    stamp_x: f64,
    wake: f64,
    stamp: f64,
    /// Capture stamp minus callback time, mean.
    srv_cb: f64,
    /// The fitter's line at `frame`.
    fit: f64,
    lag: f64,
    unc: f64,
    mode: Fit,
    blocks: u32,
}

/// The second being gathered.
#[derive(Debug, Clone, Copy)]
struct Acc {
    wall_s: u64,
    at_ns: u64,
    frame: u64,
    floor: f64,
    floor_x: f64,
    sum_x: f64,
    wake: f64,
    stamp: f64,
    stamp_x: f64,
    srv_cb: f64,
    fit: f64,
    blocks: u32,
    stamped: u32,
}

/// The frozen line in nominal-residual space: `a + b · (frame − frame0)`, ns.
#[derive(Debug, Clone, Copy)]
struct Frozen {
    frame0: u64,
    a: f64,
    b: f64,
}

impl Frozen {
    fn at(&self, frame: u64) -> f64 {
        self.at_x(frame, 0.0)
    }

    /// The line `dx` frames after `frame`; signed, since a line's first second lies
    /// before its fit's origin.
    fn at_x(&self, frame: u64, dx: f64) -> f64 {
        self.a + self.b * (frame.wrapping_sub(self.frame0) as i64 as f64 + dx)
    }
}

impl Sec {
    /// Floor, mean wake, mean stamp and fitter line against the frozen line, ns.
    fn floor_r(&self, f: &Frozen) -> f64 {
        self.floor - f.at_x(self.frame, self.floor_x)
    }
    fn wake_r(&self, f: &Frozen) -> f64 {
        self.wake - f.at_x(self.frame, self.mean_x)
    }
    fn stamp_r(&self, f: &Frozen) -> f64 {
        self.stamp - f.at_x(self.frame, self.stamp_x)
    }
    fn fit_r(&self, f: &Frozen) -> f64 {
        self.fit - f.at(self.frame)
    }
}

/// A line: its origin (the first block after the open or a discontinuity) and, once its
/// first minute is in, the frozen fit.
#[derive(Debug, Clone, Copy)]
struct Line {
    id: u32,
    frame: u64,
    ns: u64,
    frozen: Option<Frozen>,
    /// Seconds closed on it.
    seq: u64,
    /// A block of it carried a capture stamp of the backend's own.
    stamped: bool,
}

/// An hour's second, for the hourly spreads.
#[derive(Debug, Clone, Copy, Default)]
struct HourSec {
    line: u32,
    wall_s: u64,
    frame: u64,
    floor_x: f64,
    stamp_x: f64,
    floor: f64,
    stamp: f64,
    fit: f64,
    settled: bool,
}

/// An event window being printed.
#[derive(Debug, Clone, Copy)]
struct Window {
    trigger: u64,
    left: u32,
}

/// The key and counters of the minute or hour being gathered.
#[derive(Debug, Clone, Copy, Default)]
struct Bucket {
    key: Option<u64>,
    at_ns: u64,
    blocks: u32,
    breaks: u32,
    no_wake: u32,
}

struct Shadow<O: Out> {
    out: O,
    rate: f64,
    nom_ns: f64,
    sec_frames: u64,
    fitter: Box<CaptureLine>,
    next_id: u32,
    line: Option<Line>,
    expected: Option<u64>,
    /// Frames delivered since the stream opened: the shadow's clock for spacing rows, which
    /// a stepping wall clock cannot move.
    elapsed: u64,
    /// The Unix second of the stream's first block with a wake time.
    opened_s: Option<u64>,
    /// The wall time of the newest block placed, Unix ns.
    now_ns: u64,
    /// Frames to wall time; `None` until a block with a wake time, and after a break.
    map: Option<WallMap>,
    /// `elapsed` at the last close for a disagreement, and disagreements since left
    /// unclosed.
    step_at: Option<u64>,
    steps_untold: u32,
    /// The budget span's index in `elapsed`, the rows written in it, and the rows withheld
    /// since the last hourly row.
    budget_key: u64,
    budget_n: u32,
    withheld: u32,
    acc: Option<Acc>,
    /// The line's least-late wakes for its freeze: (frames from `freeze_frame`, ns).
    freeze: [(f64, f64); MINUTE_S],
    freeze_n: usize,
    freeze_frame: u64,
    minute: [Sec; MINUTE_S],
    minute_n: usize,
    min: Bucket,
    ring: [Sec; RING_S],
    ring_head: usize,
    ring_n: usize,
    /// No trend is drawn through seconds before this one (the freeze, or the last event).
    anchor: u64,
    window: Option<Window>,
    /// `elapsed` at the last window's trigger.
    window_at: Option<u64>,
    holdoff: u32,
    /// The hour's seconds after the `hour_carry` carried from the last hour; `hour_n`
    /// counts both.
    hour: Box<[HourSec]>,
    hour_n: usize,
    hour_carry: usize,
    /// Seconds of the hour past what `hour` holds (a stream breaking constantly closes
    /// many short seconds).
    hour_lost: u32,
    hr: Bucket,
    /// Events since the last hourly row, how often each series stood beyond the gate in
    /// them, and how many were shown as windows.
    hour_events: u32,
    series_events: [u32; 3],
    hour_shown: u32,
    /// Windows shown this wall hour, against [`MAX_EVENTS_PER_HOUR`]; only the wall hour's
    /// turn starts it again, not a close for a disagreement.
    cap_shown: u32,
    limit_told: bool,
    /// `elapsed` at the last break notice, and breaks since it left unwritten.
    break_told_at: Option<u64>,
    breaks_untold: u32,
    /// Wall ns of the first block of the current run without wake times.
    no_wake_since: Option<u64>,
    no_wake_told: bool,
    cost_sum_ns: u64,
    cost_max_ns: u64,
    cost_blocks: u64,
    /// This block closed an hour; the last such block's cost.
    closed_hour: bool,
    close_ns: u64,
    rows_n: u32,
    rows_max_ns: u64,
    bytes: u64,
    text: String,
    scratch: Box<[f64]>,
}

/// The mode a fitter state is in.
fn fit_of(s: &CaptureLineState) -> Fit {
    match s {
        CaptureLineState::Gathering { .. } => Fit::Gathering,
        CaptureLineState::Tracking(f) => match f.mode {
            LineMode::Opening => Fit::Opening,
            LineMode::Settled => Fit::Settled,
            LineMode::Gliding => Fit::Gliding,
        },
    }
}

impl<O: Out> Drop for Shadow<O> {
    fn drop(&mut self) {
        self.stop();
    }
}
