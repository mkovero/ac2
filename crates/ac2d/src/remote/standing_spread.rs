//! The spread of the standing marks about their own recent course, measured from the marks,
//! and the least of it over each cross-rate window.
//!
//! A mark pairs the other rig's sample index with this rig's sample index at the same system
//! time; each side's stamps carry its audio callback's wake latency. On some hosts that
//! latency changes level for tens of seconds about hourly, while neither clock moves, and a
//! level change Δ inside a window tilts the window's least-squares rate by up to 1.5 Δ / span
//! (`ac2_core::stamp_spread::LEVEL_RATE_FACTOR`): 100 µs inside 40 s reads as several ppm.
//! The cross-rate bounds widen by what a level change within `STEP_SPREADS` times the
//! relation's spread can put on a window (`ac2_core::stamp_spread::rate_bound_ppm`), so a
//! swing of the size the relation has shown is not read as a rate, and a rate beyond that
//! still is.
//!
//! Each second's mean mark is read against a straight line through the seconds before it
//! ([`TrailingLine`]), and every second goes on the line: the residual is how far a second
//! lands off the course the seconds before it set. A level change reads its full size at the
//! second it comes and less as the line takes it in, while a steady rate difference, a
//! straight line itself, reads nothing. The residuals go into a [`SpreadBlocks`], whose
//! figure (a high percentile of each block, the largest over hours) follows how far the
//! relation's swings have reached.

use std::time::Instant;

use ac2_core::stamp_spread::{BLOCK_S, KEPT_BLOCKS, LeastSpread, SpreadBlocks, TrailingLine};

use super::peer_clock::SLOW_S;

/// Seconds of the spread remembered for the windows: the slow one's whole span and a second
/// over, so it too is judged by the least spread over all of it (a ring of 602 figures).
const HISTORY_S: usize = SLOW_S as usize + 2;

/// The spread each cross-rate window is judged by: the least it read over the window's span,
/// so as it stood before the window's own marks (see [`LeastSpread`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WindowSpread {
    /// Over the long, the short and the slow window's span, s.
    pub(crate) long_s: f64,
    pub(crate) short_s: f64,
    pub(crate) slow_s: f64,
    /// Whether the spread is measured; until then it is the start value or more.
    pub(crate) measured: bool,
}

impl WindowSpread {
    /// The spread of a relation with no marks yet: the start value, not measured.
    pub(crate) fn unmeasured() -> Self {
        let s = SpreadBlocks::new().spread_s();
        Self {
            long_s: s,
            short_s: s,
            slow_s: s,
            measured: false,
        }
    }

    /// For the log.
    pub(crate) fn text(self) -> String {
        let us = |s: f64| (s * 1e6).round();
        let (long, short) = (us(self.long_s), us(self.short_s));
        let figure = if long == short {
            format!("±{long:.0} µs")
        } else {
            format!("±{long:.0} µs (±{short:.0} µs over the short window)")
        };
        if self.measured {
            format!("marks' measured spread {figure}")
        } else {
            format!("marks' spread not yet measured, taken as {figure}")
        }
    }
}

/// The second of marks being gathered: the other rig's second (its sample index over the
/// rate) and its marks' sums about the first of them, ns.
#[derive(Debug, Clone, Copy)]
struct Open {
    second: u64,
    x0: i64,
    y0: i64,
    sx: i64,
    sy: i64,
    n: i64,
}

impl Open {
    fn new(second: u64, x: i64, y: i64) -> Self {
        Self {
            second,
            x0: x,
            y0: y,
            sx: 0,
            sy: 0,
            n: 1,
        }
    }

    fn add(&mut self, x: i64, y: i64) {
        self.sx += x.wrapping_sub(self.x0);
        self.sy += y.wrapping_sub(self.y0);
        self.n += 1;
    }

    fn mean(&self) -> (i64, i64) {
        (self.x0 + self.sx / self.n, self.y0 + self.sy / self.n)
    }
}

/// The marks' spread for one paired rig. Fixed size: nothing allocates after
/// [`MarkSpread::new`].
#[derive(Debug, Clone)]
pub(crate) struct MarkSpread {
    line: TrailingLine,
    blocks: SpreadBlocks,
    history: LeastSpread<HISTORY_S>,
    open: Option<Open>,
    /// The spread's own count of seconds, for the blocks and the history: it rises with the
    /// marks' own seconds within a run, by arrival time across a new run.
    clock: u64,
    /// The newest mark's arrival.
    last_at: Option<Instant>,
    /// A new run began: the next mark's second says nothing of time since the last.
    rebase: bool,
}

impl Default for MarkSpread {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkSpread {
    pub(crate) fn new() -> Self {
        Self {
            line: TrailingLine::new(),
            blocks: SpreadBlocks::new(),
            history: LeastSpread::new(),
            open: None,
            clock: 0,
            last_at: None,
            rebase: false,
        }
    }

    /// Either rig's new incarnation or stream: a sample index now means something new, so the
    /// line starts again. The blocks are kept: the spread is how far the two hosts' wake
    /// latency reaches, which a reopened stream on the same hosts does not change, and
    /// starting it again would put the start value back on the bounds for as long as the
    /// blocks take to measure.
    pub(crate) fn restart(&mut self) {
        self.rebase = true;
    }

    /// One mark pushed into the windows: the other rig's `sample` at this rig's sample index
    /// `ns` (as time on its rate), both at `rate`; `broke`: the windows break here (a hole in
    /// the marks, or either capture's continuity break), so the line starts again and the
    /// open second, which may span the break, is not read.
    pub(crate) fn mark(&mut self, sample: u64, ns: u64, rate: u32, broke: bool, now: Instant) {
        let rate = u64::from(rate.max(1));
        let second = sample / rate;
        let x = (u128::from(sample) * 1_000_000_000 / u128::from(rate)) as i64;
        let y = ns as i64;
        let arrived = self
            .last_at
            .map_or(1, |t| now.saturating_duration_since(t).as_secs().max(1));
        self.last_at = Some(now);
        let Some(mut open) = self.open else {
            self.rebase = false;
            self.open = Some(Open::new(second, x, y));
            return;
        };
        let rebase = std::mem::take(&mut self.rebase);
        if broke || rebase || second < open.second {
            // Time passed by the marks' own seconds where they still count on, else by
            // arrival.
            let passed = if rebase || second < open.second {
                arrived
            } else {
                (second - open.second).max(1)
            };
            self.line.reset();
            self.pass(passed, None);
            self.open = Some(Open::new(second, x, y));
            return;
        }
        if second == open.second {
            open.add(x, y);
            self.open = Some(open);
            return;
        }
        let (mx, my) = open.mean();
        let residual = self.line.residual(mx, my);
        self.line.accept(mx, my);
        self.pass(second - open.second, residual);
        self.open = Some(Open::new(second, x, y));
    }

    /// `passed` seconds go by, the first of them with `residual` (none: skipped).
    fn pass(&mut self, passed: u64, residual: Option<f64>) {
        match residual {
            Some(r) => self.blocks.push(r),
            None => self.blocks.skip(),
        }
        // Past the blocks' whole memory every block is forgotten anyway.
        let cap = (KEPT_BLOCKS * BLOCK_S) as u64;
        (1..passed.min(cap + 1)).for_each(|_| self.blocks.skip());
        self.clock += passed;
        self.history.push(self.clock, self.blocks.spread_s());
    }

    /// The spread each window spanning `long_s`, `short_s` and `slow_s` is judged by.
    pub(crate) fn windows(&self, long_s: f64, short_s: f64, slow_s: f64) -> WindowSpread {
        let now = self.blocks.spread_s();
        let least = |span: f64| self.history.over(span).map_or(now, |l| l.min(now));
        WindowSpread {
            long_s: least(long_s),
            short_s: least(short_s),
            slow_s: least(slow_s),
            measured: self.blocks.measured(),
        }
    }

    /// The spread now, s, before any window's least.
    #[cfg(test)]
    pub(crate) fn now_s(&self) -> f64 {
        self.blocks.spread_s()
    }
}

#[cfg(test)]
#[path = "standing_spread_tests.rs"]
mod tests;
