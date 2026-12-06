//! A stream's own capture stamps against its own frame count: how far they scatter about
//! their line ([`LineBlock`]), and a move of that line far outside the scatter that stays
//! ([`BreakWatch`]).
//!
//! An audio server can lose a whole period of capture, or several, without a gap in the frame
//! count it hands on and without an xrun: from then on every stamp sits the lost time later
//! against the count. The host's time stepping moves the stamps the same way. Stamps against
//! count cannot tell the two apart; either breaks the stream's time line, and nothing else on
//! the rig sees it.

use super::trailing::TrailingLine;
use super::{BLOCK_S, SpreadBlocks};

/// A segment of a block (seconds between two breaks) is fitted only when it holds this many
/// seconds: a line through fewer is pulled onto their own scatter, and its residuals would
/// read the stamps as tighter than they are.
pub const SEGMENT_MIN_S: usize = 30;

/// One second of a stream's capture: `from`, the frame index the second began at; `x_ns`, the
/// mean of its stamped blocks' frame counts as time (index · 10⁹ / rate); `y_ns`, the mean of
/// their capture stamps less that time. Both on any origin the caller keeps for the stream.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Second {
    pub from: u64,
    pub x_ns: i64,
    pub y_ns: i64,
}

/// The stream's local spread: one straight line per [`BLOCK_S`] seconds of stamps against the
/// count, and each second's |residual| about it into a [`SpreadBlocks`].
///
/// The host's crystal drifts against the audio clock smoothly, over minutes and hours; a line
/// per ten minutes takes it out and leaves the stamps' own scatter (the callback's wake
/// latency, the server's filter). A break cuts the block: each side is fitted on its own, so a
/// move is never read as scatter. Fixed size: the block's storage is taken once in
/// [`LineBlock::new`].
#[derive(Debug, Clone)]
pub struct LineBlock {
    pts: Box<[(i64, i64)]>,
    /// Seconds of the open segment held at the front of `pts`.
    seg: usize,
    /// Seconds elapsed in the block, pushed or skipped.
    elapsed: usize,
    /// Seconds the spread has been given in the block, residuals or skips.
    given: usize,
    spread: SpreadBlocks,
}

impl Default for LineBlock {
    fn default() -> Self {
        Self::new()
    }
}

impl LineBlock {
    pub fn new() -> Self {
        Self {
            pts: vec![(0, 0); BLOCK_S].into_boxed_slice(),
            seg: 0,
            elapsed: 0,
            given: 0,
            spread: SpreadBlocks::new(),
        }
    }

    /// Forget everything: a new stream.
    pub fn reset(&mut self) {
        self.seg = 0;
        self.elapsed = 0;
        self.given = 0;
        self.spread.reset();
    }

    /// One second's mean stamp `y_ns` at count time `x_ns`.
    pub fn push(&mut self, x_ns: i64, y_ns: i64) {
        self.pts[self.seg] = (x_ns, y_ns);
        self.seg += 1;
        self.tick();
    }

    /// One second without a stamp.
    pub fn skip(&mut self) {
        self.tick();
    }

    /// A break before every second held: they are fitted as a segment of their own.
    pub fn cut(&mut self) {
        self.flush(self.seg);
    }

    /// A break at count time `x_ns`: the seconds before it are fitted as a segment of their
    /// own; those from it on begin the next.
    pub fn cut_from(&mut self, x_ns: i64) {
        let before = self.pts[..self.seg]
            .iter()
            .position(|p| p.0 >= x_ns)
            .unwrap_or(self.seg);
        self.flush(before);
    }

    /// The stream's local spread, s (see [`SpreadBlocks::spread_s`]).
    pub fn spread_s(&self) -> f64 {
        self.spread.spread_s()
    }

    /// Whether the spread is measured (see [`SpreadBlocks::measured`]).
    pub fn measured(&self) -> bool {
        self.spread.measured()
    }

    /// The figure as measured, ceiling aside (see [`SpreadBlocks::figure_s`]).
    pub fn figure_s(&self) -> f64 {
        self.spread.figure_s()
    }

    fn tick(&mut self) {
        self.elapsed += 1;
        if self.elapsed < BLOCK_S {
            return;
        }
        self.flush(self.seg);
        // Closes the spread's block in step with this one.
        for _ in self.given..BLOCK_S {
            self.spread.skip();
        }
        self.elapsed = 0;
        self.given = 0;
    }

    /// The first `n` seconds of the segment fitted and given to the spread; the rest moved to
    /// the front as the next segment.
    fn flush(&mut self, n: usize) {
        let pts = &self.pts[..n];
        if n >= SEGMENT_MIN_S {
            let (x0, y0) = pts[0];
            let rel = |&(x, y): &(i64, i64)| (x.wrapping_sub(x0) as f64, y.wrapping_sub(y0) as f64);
            let k = n as f64;
            let (sx, sy) = pts
                .iter()
                .map(rel)
                .fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
            let (mx, my) = (sx / k, sy / k);
            let (sxx, sxy) = pts.iter().map(rel).fold((0.0, 0.0), |(a, b), (x, y)| {
                (a + (x - mx) * (x - mx), b + (x - mx) * (y - my))
            });
            let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
            for (x, y) in pts.iter().map(rel) {
                self.spread.push((y - my - slope * (x - mx)) * 1e-9);
            }
        } else {
            (0..n).for_each(|_| self.spread.skip());
        }
        self.given += n;
        self.pts.copy_within(n..self.seg, 0);
        self.seg -= n;
    }
}

/// A second counts towards a break only beyond this many times the stream's local spread: the
/// spread is the third-largest second of ten-minute blocks over a day, so the stamps' own
/// swings reach little beyond it, and eight times is far outside anything they do by
/// themselves.
pub const BREAK_SPREADS: f64 = 8.0;

/// …and beyond this, s, whatever the spread: under the shortest period a server can lose
/// whole at common settings (64 frames at 96 kHz, 0.67 ms), so such a loss is told on any
/// stream whose spread allows.
pub const BREAK_FLOOR_S: f64 = 0.5e-3;

/// Seconds beyond the bound, on one side, that declare a break: a stall the stamps come back
/// from within two seconds is no break.
pub const BREAK_RUN: usize = 3;

/// The newest two of the run must agree within this many spreads: a new level, not a ramp
/// still moving or a spike on its way back.
pub const AGREE_SPREADS: f64 = 2.0;

/// The bound a second's residual must lie beyond to count towards a break, s, on a stream of
/// local spread `spread_s`.
pub fn break_bound_s(spread_s: f64) -> f64 {
    (BREAK_SPREADS * spread_s).max(BREAK_FLOOR_S)
}

/// A move of the stamps against the count, declared.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Break {
    /// The move, s, the mean of the run's last [`BREAK_RUN`] residuals: + the stamps later
    /// against the count (frames lost, or the host's time stepped forward), − earlier (the
    /// host's time stepped back: frames cannot be un-lost).
    pub size_s: f64,
    /// The first second beyond the bound: its frame index and count time.
    pub from: u64,
    pub from_x_ns: i64,
    /// The local spread and the bound the run was told by, s.
    pub spread_s: f64,
    pub bound_s: f64,
}

/// Each second's mean stamp against a [`TrailingLine`] over the last [`TRAILING_S`](super::TRAILING_S) accepted
/// seconds; a second beyond [`break_bound_s`] is not accepted, so the line stays the one from
/// before a move. [`BREAK_RUN`] seconds in a row beyond it on the same side, the newest two
/// agreeing within [`AGREE_SPREADS`] spreads, declare a [`Break`]; the line then restarts from
/// the new level.
///
/// A missing second (no stamp) neither counts towards the run nor ends it; two in a row end
/// it, since a run must be seconds close enough together to be one level. The line is kept
/// across holes: over a hole of minutes a sixteen-second line's rate error moves its value by
/// a fraction of the bound.
#[derive(Debug, Clone, Default)]
pub struct BreakWatch {
    line: TrailingLine,
    /// The run of seconds beyond the bound: the newest [`BREAK_RUN`], oldest first, with their
    /// residuals.
    run: [(Second, f64); BREAK_RUN],
    run_len: usize,
    /// The first second of the run.
    run_from: Option<(u64, i64)>,
    /// Seconds missing in a row.
    missing: u32,
}

impl BreakWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the line and the run: a break told by other means, or a new stream.
    pub fn reset(&mut self) {
        self.line.reset();
        self.end_run();
        self.missing = 0;
    }

    fn end_run(&mut self) {
        self.run_len = 0;
        self.run_from = None;
    }

    /// Accepted seconds held, up to [`TRAILING_S`](super::TRAILING_S): no verdict before that many.
    pub fn accepted(&self) -> usize {
        self.line.len()
    }

    /// A second without a stamp.
    pub fn skip(&mut self) {
        self.missing += 1;
        if self.missing >= 2 {
            self.end_run();
        }
    }

    /// One second `s` on a stream of local spread `spread_s`; a break if this second declares
    /// one.
    pub fn push(&mut self, s: Second, spread_s: f64) -> Option<Break> {
        self.missing = 0;
        let bound_s = break_bound_s(spread_s);
        let Some(r) = self.line.residual(s.x_ns, s.y_ns) else {
            // Still filling: a second beyond the bound from the line of those held (a level
            // from one) restarts the fill from it, so a move while filling is not fitted
            // into the line as a slope that would later read as a move back.
            if self
                .line
                .off(s.x_ns, s.y_ns)
                .is_some_and(|o| o.abs() > bound_s)
            {
                self.line.reset();
            }
            self.line.accept(s.x_ns, s.y_ns);
            return None;
        };
        if r.abs() <= bound_s {
            self.line.accept(s.x_ns, s.y_ns);
            self.end_run();
            return None;
        }
        if self.run_len > 0 && self.run[self.run_len - 1].1.signum() != r.signum() {
            self.end_run();
        }
        if self.run_len == BREAK_RUN {
            self.run.copy_within(1.., 0);
            self.run_len -= 1;
        }
        self.run[self.run_len] = (s, r);
        self.run_len += 1;
        self.run_from.get_or_insert((s.from, s.x_ns));
        if self.run_len < BREAK_RUN {
            return None;
        }
        let (a, b) = (self.run[BREAK_RUN - 2].1, self.run[BREAK_RUN - 1].1);
        if (b - a).abs() > AGREE_SPREADS * spread_s {
            return None;
        }
        let size_s = self.run.iter().map(|p| p.1).sum::<f64>() / BREAK_RUN as f64;
        let (from, from_x_ns) = self.run_from.unwrap_or((s.from, s.x_ns));
        // The line restarts from the new level: the run's agreeing seconds are on it.
        let seed = [self.run[BREAK_RUN - 2].0, self.run[BREAK_RUN - 1].0];
        self.reset();
        for p in seed {
            self.line.accept(p.x_ns, p.y_ns);
        }
        Some(Break {
            size_s,
            from,
            from_x_ns,
            spread_s,
            bound_s,
        })
    }
}

/// A stream's [`LineBlock`] and [`BreakWatch`] fed together: each second read against the
/// spread as it stood before it, and on a break the block cut where the move began, so the
/// move is never read as scatter.
#[derive(Debug, Clone, Default)]
pub struct LocalLine {
    pub block: LineBlock,
    pub watch: BreakWatch,
}

impl LocalLine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget everything: a new stream.
    pub fn reset(&mut self) {
        self.block.reset();
        self.watch.reset();
    }

    /// A break told by other means (the backend's own flag): the line restarts and the block
    /// is cut before the seconds held.
    pub fn cut(&mut self) {
        self.block.cut();
        self.watch.reset();
    }

    /// One second; a break if it declares one.
    pub fn push(&mut self, s: Second) -> Option<Break> {
        let told = self.watch.push(s, self.block.spread_s());
        if let Some(b) = &told {
            self.block.cut_from(b.from_x_ns);
        }
        self.block.push(s.x_ns, s.y_ns);
        told
    }

    /// A second without a stamp.
    pub fn skip(&mut self) {
        self.watch.skip();
        self.block.skip();
    }

    /// The local spread, s, and whether it is measured.
    pub fn spread(&self) -> (f64, bool) {
        (self.block.spread_s(), self.block.measured())
    }

    /// How far the stamps scatter, s, ceiling aside: beyond [`SPREAD_CEILING_S`] the spread
    /// and the bound are held at the ceiling's.
    ///
    /// [`SPREAD_CEILING_S`]: super::SPREAD_CEILING_S
    pub fn scatter_s(&self) -> f64 {
        self.block.figure_s()
    }

    /// The bound in use, s.
    pub fn bound_s(&self) -> f64 {
        break_bound_s(self.block.spread_s())
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
