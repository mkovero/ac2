//! This rig's own block stamps around a tracked rig's step, for the journal.
//!
//! A step of the stamps the clock servo follows is told apart by clock in the step's line
//! (`remote::track`), one figure a second. What moved inside the second is not there: a
//! capture stamp is the audio server's filtered cycle time less the capture latency, and the
//! filter can hold an offset that the cycle itself never had. Each block also carries the
//! time the callback woke, read on the same clock with no filter. Both are kept here for the
//! last [`DEPTH_S`] on the fan-out thread, in storage taken once when the stream opens, and
//! given against the line of the stamps from before the step:
//!
//! - the filtered stamp displaced while the wake's least-late value stays on the line: the
//!   server's own smoothing holds the offset;
//! - both displaced: the cycle's timing against the sample count moved.
//!
//! Only this rig's stamps are here. A step whose main part was a remote rig's own stamps is
//! traced on that rig's daemon only if it trips there too: nothing tells it of this one.

use std::fmt::Write as _;

use crate::fanout::Block;
use crate::time_base::{DLine, DTrace, StampClockRuns, StampMiss};

#[path = "stamp_trace_less_d.rs"]
mod less_d;
use less_d::LessLine;

/// How far back the ring reaches: the line's seconds before a run, the run's start, and
/// the ten seconds after it that the second journal block gives.
pub(crate) const DEPTH_S: f64 = 40.0;
/// The hourly row's stamp scatter is each second against the line of this long before it,
/// as D's own detector judges each sample against the line of the seconds before it.
pub(crate) const STAMP_LINE_S: f64 = 16.0;
/// The rows reach this far either side of the first stamp beyond the gate.
const SPAN_S: f64 = 10.0;
/// Within this of the first stamp beyond the gate the rows are [`FINE_S`] long, else 1 s.
const NEAR_S: f64 = 3.0;
const FINE_S: f64 = 0.1;
/// The second journal block comes once the hold has run this long.
const LATER_S: f64 = 10.0;
/// The later block gives the first block's newest second again: D is handed to the trace
/// once a second, so that second may have lacked it.
const OVERLAP_S: f64 = 1.0;
/// The journal target of the step's own line, so the two read together.
const TARGET: &str = "ac2d::remote::track";

/// A tracked rig's step, as the fan-out learns of it from the joiner.
#[derive(Debug, Clone)]
pub(crate) struct TripNote {
    /// The tracked rig, as the journal names it.
    pub(crate) who: String,
    /// This rig's index at the start of the first second whose stamp counted towards the
    /// step (beyond the gate as it came and against the line put back, on the step's side).
    pub(crate) first: u64,
    /// This rig's index where the seconds before the run end (the split's own rule): the
    /// line is fitted on the [`TREND`](crate::remote::track::TREND) seconds before it.
    pub(crate) fit_end: u64,
}

/// One block's stamps.
#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    start: u64,
    /// The capture stamp, ns; 0 for a block without one.
    capture_ns: u64,
    callback_ns: u64,
    /// Continuity breaks (xruns among them) up to and with this block.
    breaks: u32,
}

/// The stamps' line: a capture stamp against its block's first index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    x0: u64,
    y0: u64,
    /// ns per sample and ns at `x0`.
    slope: f64,
    at0: f64,
    /// The callback's least time after the line over the fitted seconds, ns: the constant
    /// between the two clocks' readings (a period and the capture latency, and a wake's
    /// least delay).
    wake_ns: f64,
    secs: f64,
    blocks: usize,
    /// How far before the first stamp beyond the gate the fitted seconds end, s.
    before_s: f64,
    /// Continuity breaks in the seconds before the run: a break can move the stamps against
    /// the sample count, so the line is fitted only on the blocks after the last.
    cut: u32,
}

impl Line {
    /// The capture stamp less the line, ns (positive: the stamp late).
    fn stamp(&self, e: &Entry) -> f64 {
        (i128::from(e.capture_ns) - i128::from(self.y0)) as f64 - self.at(e.start)
    }

    fn at(&self, start: u64) -> f64 {
        self.at0 + self.slope * (i128::from(start) - i128::from(self.x0)) as f64
    }

    /// The index whose capture the line puts at `stamp_ns`, fractional.
    fn index_of(&self, stamp_ns: u64) -> f64 {
        let y = (i128::from(stamp_ns) - i128::from(self.y0)) as f64;
        self.x0 as f64 + (y - self.at0) / self.slope
    }

    /// The wake less the line and its constant, ns (positive: late).
    fn wake(&self, e: &Entry) -> f64 {
        (i128::from(e.callback_ns) - i128::from(self.y0)) as f64 - self.at(e.start) - self.wake_ns
    }
}

/// What a row holds: the stamp's least, sum and most, the wake's least and sum, blocks,
/// and the breaks counted before and after.
#[derive(Debug, Clone, Copy)]
struct Row {
    from_s: f64,
    to_s: f64,
    stamp: (f64, f64, f64),
    wake: (f64, f64),
    n: u32,
    breaks: Option<(u32, u32)>,
    /// D's residuals in the row: sum, ns, and count.
    d: (f64, u32),
    /// The stamps less D in the row: sum, ns, and count.
    less: (f64, u32),
}

impl Row {
    fn new(from_s: f64, to_s: f64) -> Self {
        Self {
            from_s,
            to_s,
            stamp: (f64::INFINITY, 0.0, f64::NEG_INFINITY),
            wake: (f64::INFINITY, 0.0),
            n: 0,
            breaks: None,
            d: (0.0, 0),
            less: (0.0, 0),
        }
    }

    fn add(&mut self, line: &Line, e: &Entry, before: u32) {
        let b = self.breaks.get_or_insert((before, e.breaks));
        b.1 = e.breaks;
        if e.capture_ns == 0 {
            return;
        }
        let (s, w) = (line.stamp(e), line.wake(e));
        self.stamp = (self.stamp.0.min(s), self.stamp.1 + s, self.stamp.2.max(s));
        self.wake = (self.wake.0.min(w), self.wake.1 + w);
        self.n += 1;
    }

    /// Signed as the step's split signs a part: positive places a remote capture later
    /// here, which this rig's stamp early does.
    fn text(&self, out: &mut String) {
        let us = |ns: f64| (-ns / 1e3).round() + 0.0;
        _ = write!(out, "\n  {:+6.1} s ", self.from_s);
        if self.n == 0 {
            out.push_str(" no stamped block");
        } else {
            let n = f64::from(self.n);
            _ = write!(
                out,
                " stamp {:+.0} / {:+.0} / {:+.0}   wake {:+.0} / {:+.0}",
                us(self.stamp.2),
                us(self.stamp.1 / n),
                us(self.stamp.0),
                us(self.wake.0),
                us(self.wake.1 / n),
            );
        }
        if let Some((a, b)) = self.breaks
            && b > a
        {
            _ = write!(out, "   {} break(s)", b - a);
        }
        if self.d.1 > 0 {
            _ = write!(
                out,
                "   D {:+.1}",
                (self.d.0 / f64::from(self.d.1) / 1e2).round() / 10.0 + 0.0
            );
        }
        if self.less.1 > 0 {
            _ = write!(
                out,
                "   stamp less D {:+.0}",
                us(self.less.0 / f64::from(self.less.1))
            );
        }
    }
}

/// A journal block: each line its own event under one prefix naming the rig and the step,
/// so one search for the prefix gives the whole block, and each line keeps its level and
/// target in the journal.
#[derive(Debug, Clone)]
pub(crate) struct Told {
    prefix: String,
    pub(crate) text: String,
}

impl Told {
    fn new(who: &str, first: u64, rate: f64) -> Self {
        Self {
            prefix: format!("{who}: step at {:.1} s:", first as f64 / rate),
            text: String::new(),
        }
    }

    fn log(&self) {
        for line in self.text.lines() {
            tracing::warn!(target: TARGET, "{} {}", self.prefix, line.trim_start());
        }
    }
}

/// The lines a trace's rows are read against.
struct Lines<'a> {
    stamps: &'a Line,
    less: Option<&'a LessLine>,
    d: Option<&'a DLine>,
}

/// A trip's trace still to give its later seconds.
#[derive(Debug, Clone)]
struct Pending {
    who: String,
    first: u64,
    fit_end: u64,
    line: Line,
    less: Option<LessLine>,
    /// D's line as the first block read it: the D column's for every block.
    d_line: Option<DLine>,
    /// This rig's index the first block's rows reached, and when the second is due.
    seen: u64,
    due: u64,
}

#[derive(Debug)]
struct Ring {
    entries: Vec<Entry>,
    head: usize,
    len: usize,
    rate: f64,
    breaks: u32,
    pending: Option<Pending>,
    /// The time base's D on the stamp clock, renewed each second it is read.
    d: DTrace,
}

/// The fan-out's ring of this rig's block stamps.
#[derive(Debug)]
pub(crate) struct StampTrace(Result<Ring, &'static str>);

impl StampTrace {
    /// For a stream at `rate` delivering blocks of `period` frames. A replay (`lossless`) has
    /// no capture timing, and a backend without a `stamp_clock` gives its callback times on
    /// no clock its capture stamps are on: neither is traced, and the open says so once.
    pub(crate) fn new(rate: f64, period: u32, stamp_clock: bool, lossless: bool) -> Self {
        let off = if lossless {
            Some("a replay's stamps are its sample index, no capture timing")
        } else if !stamp_clock {
            Some("the backend gives no callback time on its capture stamps' clock")
        } else if period == 0 || rate <= 0.0 {
            Some("the stream states no period to size the ring by")
        } else {
            None
        };
        if let Some(why) = off {
            tracing::info!("no trace of this rig's block stamps on a step: {why}");
            return Self(Err(why));
        }
        let cap = (DEPTH_S * rate / f64::from(period)).ceil() as usize + 1;
        tracing::debug!(
            "block stamp trace: {cap} blocks, {} bytes",
            cap * std::mem::size_of::<Entry>()
        );
        Self(Ok(Ring {
            entries: vec![Entry::default(); cap],
            head: 0,
            len: 0,
            rate,
            breaks: 0,
            pending: None,
            d: DTrace::default(),
        }))
    }

    /// A block popped: its stamps kept, and the later block of a trip given when due.
    pub(crate) fn block(&mut self, b: &Block) {
        if let Ok(r) = &mut self.0
            && let Some(told) = r.push(b)
        {
            told.log();
        }
    }

    /// A block kept as [`StampTrace::block`] keeps it, the later journal block's text
    /// returned rather than logged.
    #[cfg(test)]
    pub(crate) fn block_text(&mut self, b: &Block) -> Option<String> {
        self.0.as_mut().ok()?.push(b).map(|t| t.text)
    }

    /// The time base's D renewed by `f` (its storage reused), once a second: the newest
    /// second's stamps against the line before them, for the hourly row.
    pub(crate) fn time_base(&mut self, f: impl FnOnce(&mut DTrace)) -> Option<StampMiss> {
        let r = self.0.as_mut().ok()?;
        f(&mut r.d);
        r.second_miss()
    }

    /// A tracked rig tripped: the first journal block now, the second [`LATER_S`] into the
    /// hold. A trip while another's second block is pending gives that one now.
    pub(crate) fn trip(&mut self, t: TripNote) {
        for told in self.trip_text(t) {
            told.log();
        }
    }

    /// The journal blocks of a trip: another's later block cut short by it, if pending,
    /// and its own first block, or why there is none.
    pub(crate) fn trip_text(&mut self, t: TripNote) -> Vec<Told> {
        match &mut self.0 {
            Err(why) => {
                let mut told = Told::new(&t.who, t.first, 1.0);
                told.prefix = format!("{}:", t.who);
                told.text = format!("no trace of this rig's block stamps: {why}");
                vec![told]
            }
            Ok(r) => {
                // A step of this rig's own stamps trips every rig tracked on them at once,
                // each with the same seconds: their trace is the one already given.
                if let Some(p) = &r.pending
                    && (p.first, p.fit_end) == (t.first, t.fit_end)
                {
                    let mut told = Told::new(&t.who, t.first, r.rate);
                    told.text = format!("same trace as {}'s", p.who);
                    return vec![told];
                }
                let cut = r.later(Some(&t.who));
                cut.into_iter().chain([r.first(t)]).collect()
            }
        }
    }
}

impl Ring {
    /// Keeps `b`'s stamps; the later block of a trip once due.
    fn push(&mut self, b: &Block) -> Option<Told> {
        self.breaks += u32::from(b.flags.breaks_continuity());
        let cap = self.entries.len();
        self.entries[self.head] = Entry {
            start: b.start_sample,
            capture_ns: if b.capture_stamp { b.host_ns } else { 0 },
            callback_ns: b.callback_ns,
            breaks: self.breaks,
        };
        self.head = (self.head + 1) % cap;
        self.len = (self.len + 1).min(cap);
        let due = self
            .pending
            .as_ref()
            .is_some_and(|p| b.start_sample >= p.due);
        if due { self.later(None) } else { None }
    }

    fn iter(&self) -> impl Iterator<Item = &Entry> {
        let cap = self.entries.len();
        (0..self.len).map(move |k| &self.entries[(self.head + cap - self.len + k) % cap])
    }

    fn newest(&self) -> Option<&Entry> {
        self.iter().last()
    }

    /// Seconds of this rig's index `at` after `first`.
    fn secs(&self, at: u64, first: u64) -> f64 {
        (i128::from(at) - i128::from(first)) as f64 / self.rate
    }

    /// The line over the [`TREND`](crate::remote::track::TREND) seconds before `fit_end`,
    /// by least squares on every block with a capture stamp there.
    fn fit(&self, fit_end: u64) -> Result<Line, String> {
        let fit_s = crate::remote::track::TREND as f64;
        let min_s = crate::remote::track::TREND_MIN as f64;
        let mut from = fit_end.saturating_sub((fit_s * self.rate) as u64);
        let oldest = self.iter().next().map(|e| e.start);
        // A block flagged with a break starts after it: the fit starts at the last such block.
        let (mut cut, mut prev) = (0, None);
        let mut after = None;
        for e in self.iter().filter(|e| e.start < fit_end) {
            if e.start >= from
                && let Some(p) = prev
                && e.breaks > p
            {
                cut += e.breaks - p;
                after = Some(e.start);
            }
            prev = Some(e.breaks);
        }
        if let Some(a) = after {
            from = a;
        }
        let fitted = || {
            self.iter()
                .filter(move |e| (from..fit_end).contains(&e.start) && e.capture_ns != 0)
        };
        let Some(e0) = fitted().next() else {
            return Err(match oldest {
                Some(o) if o >= fit_end => {
                    "the ring no longer holds the seconds before the run".to_owned()
                }
                _ => "no stamped block in the seconds before the run".to_owned(),
            });
        };
        let (x0, y0) = (e0.start, e0.capture_ns);
        let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (0usize, 0.0, 0.0, 0.0, 0.0);
        let (mut lo, mut hi) = (u64::MAX, 0u64);
        for e in fitted() {
            let x = (i128::from(e.start) - i128::from(x0)) as f64;
            let y = (i128::from(e.capture_ns) - i128::from(y0)) as f64;
            n += 1;
            (sx, sy, sxx, sxy) = (sx + x, sy + y, sxx + x * x, sxy + x * y);
            (lo, hi) = (lo.min(e.start), hi.max(e.start));
        }
        let secs = (i128::from(hi) - i128::from(lo)) as f64 / self.rate;
        if secs < min_s {
            let held = if cut > 0 {
                format!(
                    "{cut} continuity break(s) in the seconds before the run leave {secs:.1} s of stamped blocks after the last"
                )
            } else {
                format!("{secs:.1} s of stamped blocks before the run held")
            };
            return Err(format!(
                "{held}, under the {min_s:.0} s a line is fitted on"
            ));
        }
        let nf = n as f64;
        let d = nf * sxx - sx * sx;
        let slope = (nf * sxy - sx * sy) / d;
        let mut line = Line {
            x0,
            y0,
            slope,
            at0: (sy - slope * sx) / nf,
            wake_ns: 0.0,
            secs,
            blocks: n,
            before_s: 0.0,
            cut,
        };
        line.wake_ns = fitted().map(|e| line.wake(e)).fold(f64::INFINITY, f64::min);
        Ok(line)
    }

    /// The first journal block of a trip.
    fn first(&mut self, t: TripNote) -> Told {
        let mut told = Told::new(&t.who, t.first, self.rate);
        let out = &mut told.text;
        out.push_str("this rig's own block stamps around the step (this rig's only: a remote rig's own stamps are traced on its daemon, which is not told of this step)");
        let Some(newest) = self.newest().map(|e| e.start) else {
            out.push_str(": not told: no block held");
            return told;
        };
        let line = match self.fit(t.fit_end) {
            Ok(l) => Line {
                before_s: self.secs(t.first, t.fit_end),
                ..l
            },
            Err(why) => {
                _ = write!(out, ": not told: {why}");
                return told;
            }
        };
        let now_s = self.secs(newest, t.first) + 1.0 / self.rate;
        let mut rows = Vec::new();
        let mut at = -SPAN_S;
        // No sliver of a row at the end: under half a fine row is left for the next block.
        while at < now_s.min(SPAN_S) - FINE_S / 2.0 {
            let len = if (-NEAR_S..NEAR_S).contains(&(at + 1e-9)) {
                FINE_S
            } else {
                1.0
            };
            rows.push(Row::new(at, (at + len).min(now_s)));
            at = ((at + len) / FINE_S).round() * FINE_S;
        }
        let less = self.less_line(&line, t.fit_end);
        let d_line = self.d.line;
        let lines = Lines {
            stamps: &line,
            less: less.as_ref(),
            d: d_line.as_ref(),
        };
        self.header(out, t.first, &lines, &rows);
        self.fill(&mut rows, &lines, t.first);
        rows.iter().for_each(|r| r.text(out));
        self.pending = Some(Pending {
            who: t.who,
            first: t.first,
            fit_end: t.fit_end,
            line,
            less,
            d_line,
            seen: rows.last().map_or(newest + 1, |r| {
                (t.first as f64 + r.to_s * self.rate).round().max(0.0) as u64
            }),
            due: newest + (LATER_S * self.rate) as u64,
        });
        told
    }

    /// The second journal block: 1 s rows over what the first could not yet see, none when
    /// there is nothing new; early when `cut_by` another rig's step. It starts a second
    /// before where the first ended: D is handed over once a second and read no further
    /// than a little past its newest read, so the first block's newest second could lack
    /// `stamp less D`, which these rows give.
    fn later(&mut self, cut_by: Option<&str>) -> Option<Told> {
        let p = self.pending.take()?;
        let newest = self.newest().map(|e| e.start)?;
        let seen = self.secs(p.seen, p.first);
        let from = seen - OVERLAP_S;
        let to = self.secs(newest, p.first) + 1.0 / self.rate;
        if seen >= to - FINE_S / 2.0 {
            return None;
        }
        let mut rows = Vec::new();
        let mut at = from;
        while at < to - FINE_S / 2.0 {
            rows.push(Row::new(at, (at + 1.0).min(to)));
            at += 1.0;
        }
        let mut told = Told::new(&p.who, p.first, self.rate);
        let out = &mut told.text;
        out.push_str(
            "this rig's own block stamps since the step's first trace, against the same lines, its first second again (then given without D's newest reads)",
        );
        if let Some(who) = cut_by {
            _ = write!(out, ", cut short by {who}'s step");
        }
        let lines = Lines {
            stamps: &p.line,
            less: p.less.as_ref(),
            d: p.d_line.as_ref(),
        };
        self.header(out, p.first, &lines, &rows);
        self.fill(&mut rows, &lines, p.first);
        rows.iter().for_each(|r| r.text(out));
        Some(told)
    }

    fn header(&self, out: &mut String, first: u64, lines: &Lines, rows: &[Row]) {
        let line = lines.stamps;
        let (from, to) = (
            rows.first().map_or(0.0, |r| r.from_s),
            rows.last().map_or(0.0, |r| r.to_s),
        );
        let (mut blocks, mut breaks) = (0usize, None::<(u32, u32)>);
        let mut before = None;
        for e in self.iter() {
            let s = self.secs(e.start, first);
            if s < from {
                before = Some(e.breaks);
            } else if s < to {
                blocks += 1;
                let b = breaks.get_or_insert((before.unwrap_or(e.breaks), e.breaks));
                b.1 = e.breaks;
            }
        }
        let ppm = ((line.slope * self.rate / 1e9 - 1.0) * 1e8).round() / 100.0 + 0.0;
        let d_line = lines.d.map_or_else(
            || "no line yet, so no D in the rows".to_owned(),
            |l| {
                format!(
                    "its line {:+.2} ppm, the same for every block of this trace",
                    l.rate_ppm()
                )
            },
        );
        let runs = self.d.runs.map_or_else(
            || "not told: no reading of the time base yet".to_owned(),
            |r| r.words(),
        );
        let meaning = match self.d.runs {
            Some(StampClockRuns::Steered) => {
                "stamp less D flat through a ramp of stamp and D: the move is the time base's and removing D removes it; the ramp still in it: the stamps moved on their own"
            }
            Some(StampClockRuns::Free) => {
                "the stamps do not move with the time base: stamp less D then shows D's move, same sign as the D column, and proves nothing about the stamps"
            }
            Some(StampClockRuns::NotMeasured(_)) | None => {
                "which clock the stamps run with is not measured, so stamp less D cannot say which moved"
            }
        };
        let less = if lines.less.is_some() {
            format!(
                "stamp less D = the stamp less D as read at its time (D read ten times a second, linearly between reads), both against their own lines over the fitted seconds, mean: the same lines for every block of this trace; {meaning}"
            )
        } else {
            format!(
                "no stamp less D in this trace: D was read near under {:.0} % of the fitted blocks (the stream's first seconds, reads refused, or no stamp clock to place them on)",
                less_d::LINE_SHARE * 100.0
            )
        };
        let gap = line.before_s;
        let cut = if line.cut > 0 {
            format!(
                ", only after the last of {} continuity break(s) there ({:.1} s of them remained)",
                line.cut, line.secs
            )
        } else {
            String::new()
        };
        _ = write!(
            out,
            "\nline: capture stamp against block index, least squares over {:.1} s ({} blocks) ending {gap:.1} s before 0 (the seconds before the run, as the step's split fits){cut}, {ppm:+.2} ppm against nominal\ntime from 0, the start of the first second whose stamp counted towards the step; {from:+.1} … {to:+.1} s: {blocks} blocks, {} continuity break(s) (xruns among them)\nµs, + = early: stamp = the line less the capture stamp, min / mean / max; wake = the line, plus the callback's least lateness over the fitted seconds, less the callback time, least late / mean (a wake is only ever late: its least-late value is the honest one)\nsigned as the split signs this rig's part: a split of \"our capture stamps −69 µs\" reads here as stamp rows about −69\nstamp displaced with the wake on the line: the server's filter holds the offset; both displaced: the cycle moved against the sample count\nD = the steered clock less the free-running one, against its line before any move ({d_line}), µs, + = the time base ahead, in the row its read falls in; stamps and D moving together = the time base moved: the time base moving +x shows as stamp rows of about −x (the stamp rows count + = early); stamps moving alone = the stamps\nblock stamps {runs}\n{less}",
            line.secs,
            line.blocks,
            breaks.map_or(0, |(a, b)| b - a),
        );
    }

    fn fill(&self, rows: &mut [Row], lines: &Lines, first: u64) {
        let (line, less) = (lines.stamps, lines.less);
        let mut before = None;
        let mut k = 0;
        for e in self.iter() {
            let s = self.secs(e.start, first);
            while k < rows.len() && s >= rows[k].to_s {
                k += 1;
            }
            if k == rows.len() {
                break;
            }
            if s >= rows[k].from_s {
                // The ring's oldest block has no block before it to count its break from.
                rows[k].add(line, e, before.unwrap_or(e.breaks));
                if let Some(c) = less.and_then(|l| self.less_d(line, l, e)) {
                    rows[k].less = (rows[k].less.0 + c, rows[k].less.1 + 1);
                }
            }
            before = Some(e.breaks);
        }
        let Some(d_line) = lines.d else { return };
        for &(stamp, at, d) in &self.d.points {
            let s = (line.index_of(stamp) - first as f64) / self.rate;
            if let Some(r) = rows.iter_mut().find(|r| (r.from_s..r.to_s).contains(&s)) {
                r.d = (r.d.0 + d - d_line.at(at), r.d.1 + 1);
            }
        }
    }
}

#[cfg(test)]
#[path = "stamp_trace_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "stamp_trace_cost.rs"]
mod cost;
