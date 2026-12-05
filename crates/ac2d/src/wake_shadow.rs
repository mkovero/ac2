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
//! on the fan-out thread with the block's first frame, its callback entry time and its
//! capture stamp (both on the stream's stamp clock) and the daemon's wall clock at the
//! fan-out:
//!
//! - a **frozen reference line**: stamp-clock time against frame index, least squares over
//!   the least-late wake of each of the first 60 whole seconds after the stream opened or
//!   after a discontinuity, then never updated, so every later figure is against one fixed
//!   line. A notice names it when it freezes; every minute row names it by a counter, its
//!   epoch (frame, the integer host ns of the line's origin and the fitted offset from it)
//!   and its rate against nominal; a restarted daemon starts a new one with another epoch;
//! - **per second**: the least-late wake ("floor"), the mean wake, the mean capture stamp
//!   and the mean of stamp minus wake, each against the frozen line; the shadow fitter's
//!   ([`CaptureLine`]) line at the second's first block against the frozen line; the
//!   fitter's lag and uncertainty. A backend with no capture stamp of its own (its stamp is
//!   the wake) reads `stamp -` and `srv-cb -`, said once when the line freezes;
//! - a **minute row** of those seconds' spreads (fitter line included), the fitter's state,
//!   this minute's floor slope against the frozen line, and counts of blocks, breaks and
//!   blocks without a wake time (skipped);
//! - **second rows only around an event**: a floor, stamp or fitter line more than
//!   [`EVENT_NS`] off the least-squares trend of its previous 30 s (extrapolated to the
//!   second) opens a window of the 10 s before and 20 s after; a trend, not a level, so a
//!   crystal's steady offset rate against the frozen line never trips it. The gate sits
//!   just under the step rule's of about 50 µs, so every would-be trip lies inside a window;
//! - an **hourly row**: each series' spread after one straight line per 10 minutes per
//!   frozen line is taken out (see below), events, the fitter's settled share, the shadow's
//!   own cost and the bytes it journalled;
//! - a **notice** at every discontinuity (the line that ended, when, why), at a line's
//!   freeze, and when a whole minute brought no wake time.
//!
//! Seconds, minutes and hours are cut on the daemon's wall clock (Unix time at the
//! fan-out), so two hosts' rows cover the same wall seconds to within their system-time
//! agreement; residuals stay on the stamp clock, only the bucketing uses wall time. Each
//! minute row and event header carries the Unix time of its first block (`at s.ms`), each
//! second row its wall second. A wall clock stepping (back, or more than [`STEP_NS`] away
//! from what the frames say) closes the bucket, marked `wall time stepped`. A minute cut
//! short (a line's first, a break, a step, the stream's stop) says how many seconds it
//! holds (`n s`), as every minute row does.
//!
//! Nothing here reaches a stamp, a relation, a meter or the wire: [`WakeShadow::block`]
//! reads a block and returns nothing, and the module's only output is journal lines.
//!
//! # Its cost inside the fan-out's load figure
//!
//! The shadow runs inside the fan-out's pass, so its time is part of the pass-load figure
//! on the health meter. In an optimised build, over a simulated hour of 256-frame blocks at
//! 48 kHz, it costs about 50 ns a block on the mean, fitter included. A pass that closes a
//! second adds the second's figures and three 30-point trend fits; the first pass of a
//! wall hour carries the closing hour's statistics over its 3600 seconds, about 0.2 ms.
//!
//! The passes that write rows cost more, and they come exactly at the events under study:
//! an event writes its header and 11 second rows in one pass, and every row is one journal
//! entry plus one line in the daemon's log file. The write is measured live, and the hourly row reports it (`rows N longest write µs`)
//! beside the per-block mean and maximum (`cost per block`). So the load figure's peak
//! rises at the shadow's own events; a reader of that figure during the night subtracts
//! the hourly row's longest write before reading a peak at an event as the fan-out's own.
//!
//! # Journal volume
//!
//! Text bytes per row as written (the simulated stream's rows): a minute row 350 to 390
//! (bounded under 600 for any input, by test), an hourly row about 300, a second row about
//! 150, an event header about 195, a capped-event line about 90, a break notice about 95, a
//! freeze notice 100 (160 naming a backend without capture stamps). Every row also costs a
//! prefix of about 55 B (time, level, target) and, in the journal, an entry's overhead of
//! a few hundred bytes (its fields and indices; about 550 B taken here); a second copy,
//! text plus prefix, goes to the daemon's own capped log file.
//!
//! Steady, per stream: 1440 minute rows and 24 hourly rows a day are 0.52 MB of text, 0.6
//! MB in the log file, and in the journal about 1.4 MB a day (about 960 B a row).
//!
//! Worst case an hour, on top of that, in the journal: [`MAX_EVENTS_PER_HOUR`] event
//! windows of 32 rows (960 rows, about 0.73 MB); past them one capped-event line per
//! [`AFTER_S`] s at most, 180 (about 0.13 MB); one break notice per [`BREAK_GAP_S`] s at
//! most, 360 (about 0.25 MB; more breaks are counted in the next notice and the hourly
//! row); a line needs 61 s to freeze, so at most 59 minute rows cut short by a break and 59
//! freeze notices (about 0.1 MB). About 1.2 MB an hour, 29 MB a day per stream in the
//! journal and 7.5 MB a day in the log file, against the steady 1.4 MB a day of a quiet
//! host.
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
//! Movement slower than the 10-minute window cannot be told from crystal wander by this
//! record. Second rows exist only around an event on the host that triggered it; the other
//! host's seconds of that minute are not written unless it triggered too, so (b) for such
//! an event is judged against the other host's minute spread for that minute: flat only if
//! its max−min is a few µs.
//!
//! The limit: through the audio server only a thread's wake time is visible, never the
//! interrupt's own time, so a floor that moves cannot be split into an interrupt-level and
//! a scheduling-level part.

use std::fmt;

use ac2_core::capture_line::{CaptureLine, CaptureLineConfig, CaptureLineState, LineMode};

use crate::fanout::Block;

mod events;
mod feed;
mod rows;
mod stats;
#[cfg(test)]
mod tests;

use rows::Fit;

/// A move larger than this against a series' own trend of the previous [`TREND_S`] opens
/// an event window. Just under the step rule's gate of about 50 µs.
pub(crate) const EVENT_NS: f64 = 40_000.0;
/// Event windows shown an hour; more are written one line each.
pub(crate) const MAX_EVENTS_PER_HOUR: u32 = 30;
/// A wall clock that moves this far from what the frames say between two blocks stepped.
/// Wider than a fan-out stall, which delays a hand-off's wall reading by up to a second.
pub(crate) const STEP_NS: f64 = 2e9;
/// Least seconds between two break notices; breaks in between are counted.
pub(crate) const BREAK_GAP_S: u64 = 10;
/// Seconds per minute row, and of least-late wakes the frozen line is fitted on.
const MINUTE_S: usize = 60;
/// Seconds an hourly row covers.
const HOUR_S: usize = 3600;
/// Seconds per piece of the hourly detrend: a crystal's change of rate across it leaves
/// well under a µs of curvature.
const PIECE_S: u64 = 600;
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
    Second,
    Event,
    Hour,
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
                out.row(
                    Row::Notice,
                    &format!("wake shadow: no capture line at {rate} Hz ({e}); nothing measured"),
                );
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

/// What closed a minute or an hour, when not the wall clock's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Turn,
    Stepped,
    Break(Reason),
    Stop,
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Turn => Ok(()),
            Self::Stepped => f.write_str("; wall time stepped"),
            Self::Break(r) => write!(f, "; ended by a break ({r})"),
            Self::Stop => f.write_str("; stream stopped"),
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
    /// The last block with a wake time: wall ns and frame, to see the wall clock step.
    last_wall: Option<(u64, u64)>,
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
    holdoff: u32,
    hour: Box<[HourSec]>,
    hour_n: usize,
    hr: Bucket,
    hour_events: u32,
    hour_shown: u32,
    limit_told: bool,
    /// Wall second of the last break notice, and breaks since it left unwritten.
    break_told_s: Option<u64>,
    breaks_untold: u32,
    /// Wall ns of the first block of the current run without wake times.
    no_wake_since: Option<u64>,
    no_wake_told: bool,
    cost_sum_ns: u64,
    cost_max_ns: u64,
    cost_blocks: u64,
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
