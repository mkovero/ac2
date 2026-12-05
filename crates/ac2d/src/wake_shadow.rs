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
//! capture stamp, both on the stream's stamp clock:
//!
//! - a **frozen reference line**: host time against frame index, least squares over the
//!   least-late wake of each of the first 60 s after the stream opened or after a
//!   discontinuity, then never updated, so every later figure is against one fixed line.
//!   Every row names it by a counter, its epoch (frame and host ns of its origin) and its
//!   rate against nominal; a restarted daemon starts a new one with another epoch;
//! - **per second** (by frame count): the least-late wake ("floor"), the mean wake, the
//!   mean capture stamp and the mean of stamp minus wake, each against the frozen line;
//!   the shadow fitter's ([`CaptureLine`]) line at the second's first block against the
//!   frozen line; the fitter's lag and uncertainty;
//! - a **minute row** of those seconds' spreads, the fitter's state and this minute's
//!   floor slope against the frozen line (so slow crystal drift can be removed offline);
//! - **second rows only around an event**: a floor, stamp or fitter line more than
//!   [`EVENT_NS`] from its own median of the previous 30 s opens a window of the 10 s
//!   before and 20 s after; the gate sits just under the step rule's of about 50 µs, so
//!   every would-be trip lies inside a window;
//! - an **hourly row**: each series' spread after a straight line per frozen line's part
//!   of the hour is taken out (crystal drift does not count), events, the fitter's settled
//!   share, the shadow's own cost per block and the bytes it journalled.
//!
//! Nothing here reaches a stamp, a relation, a meter or the wire: [`WakeShadow::block`]
//! reads a block and returns nothing, and the module's only output is journal lines.
//!
//! # Journal volume
//!
//! A minute row is 340 to 450 bytes of text (bounded under 600 by test), plus about 100 of
//! journal metadata: 1440 a day is 0.6 to 0.8 MB a day per stream. The hourly row adds
//! about 10 kB a day. Each event window is 32 rows of about 150 bytes plus metadata, about
//! 8 kB; at most [`MAX_EVENTS_PER_HOUR`] windows an hour, so the worst case adds about
//! 240 kB an hour, 5.8 MB a day, and a quiet host stays at the steady 0.8 MB.
//!
//! # What a night must show
//!
//! Two rigs share one audio clock, so the difference of their residuals against their own
//! frozen lines (each after its own straight line per hour is taken out) is the error of
//! their stamps: the clock is common and cancels. A wake-based line is worth building only
//! if, over a night, the difference formed from the candidate (the floor, or the fitter's
//! line):
//!
//! - (a) stays within ±20 µs peak (7° at 1 kHz), and
//! - (b) has no excursion beyond 40 µs lasting 4 consecutive seconds (what trips the step
//!   rule),
//!
//! while today's stamp fails (a) or (b) in the same night. If no candidate meets both, the
//! stamps of that host carry the measured spread as their stated uncertainty and the line
//! is not built.
//!
//! The limit: through the audio server only a thread's wake time is visible, never the
//! interrupt's own time, so a floor that moves cannot be split into an interrupt-level and
//! a scheduling-level part.

use std::fmt::Write as _;
use std::time::Instant;

use ac2_core::capture_line::{CaptureLine, CaptureLineConfig, CaptureLineState, LineMode};

use crate::fanout::Block;

mod rows;
#[cfg(test)]
mod tests;

use rows::{Fit, Us};

/// A move larger than this against a series' own median of the previous [`MEDIAN_S`] opens
/// an event window. Just under the step rule's gate of about 50 µs.
pub(crate) const EVENT_NS: f64 = 40_000.0;
/// Event windows shown an hour; more are counted, not shown.
pub(crate) const MAX_EVENTS_PER_HOUR: u32 = 30;
/// Seconds per minute row, and of least-late wakes the frozen line is fitted on.
const MINUTE_S: usize = 60;
/// Seconds an hourly row covers.
const HOUR_S: usize = 3600;
/// Seconds kept for the event windows: the median's span and the window's lead.
const RING_S: usize = 40;
const MEDIAN_S: usize = 30;
const BEFORE_S: usize = 10;
const AFTER_S: u32 = 20;
/// Least seconds the frozen line is fitted on: fewer leave its rate unresolved.
const MIN_FREEZE_S: usize = 10;

/// Which kind of journal row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Notice,
    Minute,
    Second,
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

/// The shadow of one capture stream; inert for a replay.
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

/// One second, residuals against the line's nominal origin (ns); NaN where absent.
#[derive(Debug, Clone, Copy, Default)]
struct Sec {
    /// Seconds since the line's origin.
    index: u64,
    /// The second's first block's first frame.
    frame: u64,
    floor: f64,
    /// Frames from `frame` to the floor's block, and to the mean block: the frozen line
    /// is taken where the evidence was, since its rate off nominal tilts every residual
    /// by up to 300 µs a second.
    floor_x: f64,
    mean_x: f64,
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
    index: u64,
    frame: u64,
    floor: f64,
    floor_x: f64,
    sum_x: f64,
    wake: f64,
    stamp: f64,
    srv_cb: f64,
    fit: f64,
    blocks: u32,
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

    /// The line `dx` frames after `frame`.
    fn at_x(&self, frame: u64, dx: f64) -> f64 {
        self.a + self.b * (frame.saturating_sub(self.frame0) as f64 + dx)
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
        self.stamp - f.at_x(self.frame, self.mean_x)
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
}

/// An hour's second, for the hourly spreads.
#[derive(Debug, Clone, Copy, Default)]
struct HourSec {
    line: u32,
    frame: u64,
    floor_x: f64,
    mean_x: f64,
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

struct Shadow<O> {
    out: O,
    nom_ns: f64,
    sec_frames: u64,
    fitter: Box<CaptureLine>,
    /// Off for good: the stream gives no wake times.
    silent: bool,
    next_id: u32,
    line: Option<Line>,
    expected: Option<u64>,
    acc: Option<Acc>,
    minute: [Sec; MINUTE_S],
    minute_n: usize,
    /// The minute (since the line's origin) being gathered.
    minute_index: u64,
    minute_blocks: u64,
    minute_breaks: u32,
    ring: [Sec; RING_S],
    ring_head: usize,
    ring_n: usize,
    window: Option<Window>,
    holdoff: u32,
    hour: Box<[HourSec]>,
    hour_n: usize,
    hour_events: u32,
    hour_shown: u32,
    limit_told: bool,
    cost_sum_ns: u64,
    cost_max_ns: u64,
    cost_blocks: u64,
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

impl<O: Out> Shadow<O> {
    fn new(rate: f64, fitter: Box<CaptureLine>, out: O) -> Self {
        Self {
            out,
            nom_ns: 1e9 / rate,
            sec_frames: (rate.round() as u64).max(1),
            fitter,
            silent: false,
            next_id: 1,
            line: None,
            expected: None,
            acc: None,
            minute: [Sec::default(); MINUTE_S],
            minute_n: 0,
            minute_index: 0,
            minute_blocks: 0,
            minute_breaks: 0,
            ring: [Sec::default(); RING_S],
            ring_head: 0,
            ring_n: 0,
            window: None,
            holdoff: 0,
            hour: vec![HourSec::default(); HOUR_S].into_boxed_slice(),
            hour_n: 0,
            hour_events: 0,
            hour_shown: 0,
            limit_told: false,
            cost_sum_ns: 0,
            cost_max_ns: 0,
            cost_blocks: 0,
            bytes: 0,
            text: String::with_capacity(2048),
            scratch: vec![0.0; HOUR_S].into_boxed_slice(),
        }
    }

    fn block(&mut self, b: &Block) {
        if self.silent {
            return;
        }
        let t0 = Instant::now();
        self.feed(b);
        let ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.cost_sum_ns = self.cost_sum_ns.saturating_add(ns);
        self.cost_max_ns = self.cost_max_ns.max(ns);
        self.cost_blocks += 1;
    }

    fn emit(&mut self, kind: Row) {
        self.bytes += self.text.len() as u64;
        self.out.row(kind, &self.text);
    }

    fn feed(&mut self, b: &Block) {
        if b.callback_ns == 0 {
            self.silent = true;
            self.text.clear();
            self.text
                .push_str("wake shadow: no wake times on this stream; nothing measured");
            self.emit(Row::Notice);
            return;
        }
        // The flags carry what the backend knows; a sample index that runs backwards or
        // skips more than a second is a break the fitter would take as one too.
        let jumped = self
            .expected
            .is_some_and(|e| b.start_sample < e || b.start_sample - e > self.sec_frames);
        if self.line.is_some() && (b.flags.breaks_continuity() || jumped) {
            self.discontinuity();
        }
        self.expected = Some(b.end_sample());
        let line = match self.line {
            Some(l) => l,
            None => {
                let l = Line {
                    id: self.next_id,
                    frame: b.start_sample,
                    ns: b.callback_ns,
                    frozen: None,
                };
                self.next_id += 1;
                self.line = Some(l);
                l
            }
        };
        let index = (b.start_sample - line.frame) / self.sec_frames;
        let new_second = self.acc.is_none_or(|a| a.index != index);
        if new_second {
            self.close_second();
            let minute = index / MINUTE_S as u64;
            if minute != self.minute_index {
                self.close_minute(false);
                self.minute_index = minute;
            }
        }
        let cb = self.residual(&line, b.start_sample, b.callback_ns);
        let host = self.residual(&line, b.start_sample, b.host_ns);
        let srv_cb = b.host_ns.wrapping_sub(b.callback_ns) as i64 as f64;
        self.fitter.observe(b.start_sample, b.callback_ns as i64);
        if new_second {
            let fit = self
                .fitter
                .capture_ns(b.start_sample)
                .map_or(f64::NAN, |c| self.residual(&line, b.start_sample, c as u64));
            self.acc = Some(Acc {
                index,
                frame: b.start_sample,
                floor: cb,
                floor_x: 0.0,
                sum_x: 0.0,
                wake: 0.0,
                stamp: 0.0,
                srv_cb: 0.0,
                fit,
                blocks: 0,
            });
        }
        if let Some(a) = &mut self.acc {
            let x = (b.start_sample - a.frame) as f64;
            if cb < a.floor {
                a.floor = cb;
                a.floor_x = x;
            }
            a.sum_x += x;
            a.wake += cb;
            a.stamp += host;
            a.srv_cb += srv_cb;
            a.blocks += 1;
        }
        self.minute_blocks += 1;
    }

    /// `ns` at `frame` against the line's origin carried at the nominal rate.
    fn residual(&self, line: &Line, frame: u64, ns: u64) -> f64 {
        ns.wrapping_sub(line.ns) as i64 as f64
            - frame.saturating_sub(line.frame) as f64 * self.nom_ns
    }

    fn discontinuity(&mut self) {
        self.close_second();
        self.minute_breaks += 1;
        self.close_minute(true);
        self.fitter.reset();
        self.line = None;
        self.acc = None;
        self.minute_index = 0;
        self.ring_n = 0;
        self.window = None;
        self.holdoff = 0;
    }

    fn close_second(&mut self) {
        let Some(a) = self.acc.take() else {
            return;
        };
        let Some(line) = self.line else {
            return;
        };
        let n = f64::from(a.blocks.max(1));
        let (lag, unc, mode) = match self.fitter.state() {
            s @ CaptureLineState::Tracking(f) => (f.lag_ns, f.uncertainty_ns, fit_of(&s)),
            s => (f64::NAN, f64::NAN, fit_of(&s)),
        };
        let sec = Sec {
            index: a.index,
            frame: a.frame,
            floor: a.floor,
            floor_x: a.floor_x,
            mean_x: a.sum_x / n,
            wake: a.wake / n,
            stamp: a.stamp / n,
            srv_cb: a.srv_cb / n,
            fit: a.fit,
            lag,
            unc,
            mode,
            blocks: a.blocks,
        };
        if self.minute_n < MINUTE_S {
            self.minute[self.minute_n] = sec;
            self.minute_n += 1;
        }
        if let Some(f) = line.frozen {
            self.events(&line, &f, &sec);
        }
        self.ring[self.ring_head] = sec;
        self.ring_head = (self.ring_head + 1) % RING_S;
        self.ring_n = (self.ring_n + 1).min(RING_S);
        self.hour[self.hour_n] = HourSec {
            line: line.id,
            frame: sec.frame,
            floor_x: sec.floor_x,
            mean_x: sec.mean_x,
            floor: sec.floor,
            stamp: sec.stamp,
            fit: sec.fit,
            settled: mode == Fit::Settled,
        };
        self.hour_n += 1;
        if self.hour_n == HOUR_S {
            self.close_hour();
        }
    }

    /// The `k`-th newest second in the ring before the one being judged (0: the newest).
    fn ring_back(&self, k: usize) -> &Sec {
        &self.ring[(self.ring_head + RING_S - 1 - k) % RING_S]
    }

    fn events(&mut self, line: &Line, f: &Frozen, sec: &Sec) {
        if let Some(w) = &mut self.window {
            let offset = sec.index as i64 - w.trigger as i64;
            w.left -= 1;
            if w.left == 0 {
                self.window = None;
            }
            self.text.clear();
            rows::second(&mut self.text, offset, sec, f);
            self.emit(Row::Second);
            return;
        }
        if self.holdoff > 0 {
            self.holdoff -= 1;
            return;
        }
        if self.ring_n < MEDIAN_S {
            return;
        }
        let now = [sec.floor_r(f), sec.stamp_r(f), sec.fit_r(f)];
        let mut moved = None;
        for (s, (&v, name)) in now.iter().zip(["floor", "stamp", "fit"]).enumerate() {
            let mut prev = [f64::NAN; MEDIAN_S];
            let mut n = 0;
            for k in 0..MEDIAN_S {
                let p = self.ring_back(k);
                let x = [p.floor_r(f), p.stamp_r(f), p.fit_r(f)][s];
                if x.is_finite() {
                    prev[n] = x;
                    n += 1;
                }
            }
            if let Some(med) = rows::median(&mut prev[..n])
                && (v - med).abs() > EVENT_NS
            {
                moved = Some((name, v - med));
                break;
            }
        }
        let Some((name, by)) = moved else {
            return;
        };
        self.hour_events += 1;
        if self.hour_shown >= MAX_EVENTS_PER_HOUR {
            self.holdoff = AFTER_S;
            if !self.limit_told {
                self.limit_told = true;
                self.text.clear();
                let _ = write!(
                    self.text,
                    "wake shadow, second: {MAX_EVENTS_PER_HOUR} event windows this hour, the \
                     limit; more are counted in the hour's row"
                );
                self.emit(Row::Second);
            }
            return;
        }
        self.hour_shown += 1;
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, second: event on line {}: {name} moved {} µs from its median of the \
             previous {MEDIAN_S} s; rows in µs against the line, positive = later than it; \
             srv-cb = stamp minus wake",
            line.id,
            Us(by),
        );
        self.emit(Row::Second);
        for k in (0..BEFORE_S.min(self.ring_n)).rev() {
            let p = *self.ring_back(k);
            self.text.clear();
            rows::second(&mut self.text, p.index as i64 - sec.index as i64, &p, f);
            self.emit(Row::Second);
        }
        self.text.clear();
        rows::second(&mut self.text, 0, sec, f);
        self.emit(Row::Second);
        self.window = Some(Window {
            trigger: sec.index,
            left: AFTER_S,
        });
    }

    /// Ends the minute: freezes the line on its first, then writes the row. A minute cut
    /// short by a break before the line froze leaves only its counts for the next row.
    fn close_minute(&mut self, at_break: bool) {
        let Some(line) = &mut self.line else {
            return;
        };
        if line.frozen.is_none() && !at_break && self.minute_n >= MIN_FREEZE_S {
            let first = self.minute[0].frame;
            line.frozen = rows::fit(
                self.minute[..self.minute_n]
                    .iter()
                    .map(|s| ((s.frame - first) as f64 + s.floor_x, s.floor)),
            )
            .map(|(a, b)| Frozen {
                frame0: first,
                a,
                b,
            });
        }
        let line = *line;
        let Some(f) = line.frozen else {
            self.minute_n = 0;
            return;
        };
        if self.minute_n > 0 {
            self.text.clear();
            rows::minute(
                &mut self.text,
                &rows::MinuteIn {
                    secs: &self.minute[..self.minute_n],
                    line: &line,
                    frozen: &f,
                    nom_ns: self.nom_ns,
                    blocks: self.minute_blocks,
                    breaks: self.minute_breaks,
                },
            );
            self.emit(Row::Minute);
            self.minute_blocks = 0;
            self.minute_breaks = 0;
        }
        self.minute_n = 0;
    }

    fn close_hour(&mut self) {
        let n = self.hour_n;
        let settled = self.hour[..n].iter().filter(|s| s.settled).count();
        let mut spreads = [(f64::NAN, f64::NAN); 3];
        for (s, out) in spreads.iter_mut().enumerate() {
            *out = rows::hour_spread(&self.hour[..n], &mut self.scratch, |h| {
                [(h.floor_x, h.floor), (h.mean_x, h.stamp), (0.0, h.fit)][s]
            });
        }
        self.text.clear();
        rows::hour(
            &mut self.text,
            &rows::HourIn {
                seconds: n,
                spreads,
                events: self.hour_events,
                shown: self.hour_shown,
                settled_share: settled as f64 / n.max(1) as f64,
                cost_mean_ns: self.cost_sum_ns / self.cost_blocks.max(1),
                cost_max_ns: self.cost_max_ns,
                bytes: self.bytes,
            },
        );
        self.emit(Row::Hour);
        self.hour_n = 0;
        self.hour_events = 0;
        self.hour_shown = 0;
        self.limit_told = false;
        self.cost_sum_ns = 0;
        self.cost_max_ns = 0;
        self.cost_blocks = 0;
        self.bytes = 0;
    }
}
