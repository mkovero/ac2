//! A stream's own capture stamps against its own frame count: how far they scatter about
//! their line ([`LineBlock`]), and a move of that line far outside the scatter that stays
//! ([`BreakWatch`]).
//!
//! An audio server can lose a whole period of capture, or several, without a gap in the frame
//! count it hands on and without an xrun: from then on every stamp sits the lost time later
//! against the count. A change of the capture path's delay moves the stamps the same way, as
//! would a step of the clock they are on where that clock can step. Stamps against count
//! cannot tell these apart; each breaks the stream's time line, and nothing else on the rig
//! sees it.

use super::trailing::TrailingLine;
use super::{BLOCK_RANK, BLOCK_S, SpreadBlocks};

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
/// move is never read as scatter.
///
/// A level change no break was told for (one under the break bound, which in a stream's
/// first hour is 1.2 ms) would leave residuals of half its size on either side of one line
/// through the segment, and the figure, hence the break bound, would carry it for a day. So
/// a segment is also fitted as two lines split at its largest second-to-second jump, each
/// side at least [`SEGMENT_MIN_S`] long, and the two-line residuals are taken when their
/// figure is at most half the one-line figure ([`SPLIT_SHARE`]). Scatter without a level
/// change is not thinned by this: its largest jump is one of its own seconds, splitting there
/// takes out only what a second line's two more parameters fit of the noise (a few per cent
/// of the figure, never half), and a swing that comes back is no better fitted by two lines
/// than by one. The rule's limit: a level change under twice the segment's one-line figure
/// raises that figure less than twofold, is not split off, and stays in the spread for as
/// long as the block is kept. Fixed size: the block's storage is taken once in [`LineBlock::new`].
#[derive(Debug, Clone)]
pub struct LineBlock {
    pts: Box<[(i64, i64)]>,
    /// The segment's residuals as fitted, s.
    res: Box<[f64]>,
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
            res: vec![0.0; BLOCK_S].into_boxed_slice(),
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

    /// The figure as measured, not floored (see [`SpreadBlocks::figure_s`]).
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
        if n >= SEGMENT_MIN_S {
            let pts = &self.pts[..n];
            let res = &mut self.res[..n];
            res.iter_mut().zip(residuals(pts)).for_each(|(r, v)| *r = v);
            let one = top(res.iter().copied())[BLOCK_RANK - 1];
            if let Some(k) = split_at(pts) {
                let (a, b) = (&pts[..k], &pts[k..]);
                let two = top(residuals(a).chain(residuals(b)))[BLOCK_RANK - 1];
                if two <= SPLIT_SHARE * one {
                    let fitted = residuals(a).chain(residuals(b));
                    res.iter_mut().zip(fitted).for_each(|(r, v)| *r = v);
                }
            }
            res.iter().for_each(|r| self.spread.push(*r));
        } else {
            (0..n).for_each(|_| self.spread.skip());
        }
        self.given += n;
        self.pts.copy_within(n..self.seg, 0);
        self.seg -= n;
    }
}

/// A segment's two-line figure replaces its one-line figure when it is at most this share of
/// it: a level change of Δ leaves residuals near Δ/2 about one line and only the scatter about
/// two, while two lines through scatter alone fit a few per cent of it away.
pub const SPLIT_SHARE: f64 = 0.5;

/// Each of `pts`' residuals about the least-squares line through them, s.
fn residuals(pts: &[(i64, i64)]) -> impl Iterator<Item = f64> + '_ {
    let (x0, y0) = pts[0];
    let rel = move |&(x, y): &(i64, i64)| (x.wrapping_sub(x0) as f64, y.wrapping_sub(y0) as f64);
    let k = pts.len() as f64;
    let (sx, sy) = pts
        .iter()
        .map(rel)
        .fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    let (mx, my) = (sx / k, sy / k);
    let (sxx, sxy) = pts.iter().map(rel).fold((0.0, 0.0), |(a, b), (x, y)| {
        (a + (x - mx) * (x - mx), b + (x - mx) * (y - my))
    });
    let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    pts.iter()
        .map(rel)
        .map(move |(x, y)| (y - my - slope * (x - mx)) * 1e-9)
}

/// The [`BLOCK_RANK`] largest |residuals|, largest first.
fn top(res: impl Iterator<Item = f64>) -> [f64; BLOCK_RANK] {
    let mut top = [0.0; BLOCK_RANK];
    for r in res.map(f64::abs) {
        if let Some(at) = top.iter().position(|t| r > *t) {
            top.copy_within(at..BLOCK_RANK - 1, at + 1);
            top[at] = r;
        }
    }
    top
}

/// Where a segment would split for two lines: after its largest second-to-second jump, with
/// [`SEGMENT_MIN_S`] seconds or more on each side; `None` for a segment too short for two.
fn split_at(pts: &[(i64, i64)]) -> Option<usize> {
    let n = pts.len();
    if n < 2 * SEGMENT_MIN_S {
        return None;
    }
    (SEGMENT_MIN_S..=n - SEGMENT_MIN_S)
        .max_by_key(|&k| pts[k].1.wrapping_sub(pts[k - 1].1).unsigned_abs())
}

/// A second counts towards a break only beyond this many times the stream's local spread: the
/// spread is the third-largest second of ten-minute blocks over a day, so the stamps' own
/// swings reach little beyond it, and eight times is far outside anything they do by
/// themselves.
pub const BREAK_SPREADS: f64 = 8.0;

/// …and beyond this, s, whatever the spread: under the shortest period a server can lose
/// whole at common settings (64 frames at 96 kHz, 0.67 ms), so such a loss is told on any
/// stream whose spread allows. Until the spread is measured (a stream's first hour, again at
/// every reopen) it is the start value, and the bound eight times that, 1.2 ms.
pub const BREAK_FLOOR_S: f64 = 0.5e-3;

/// Seconds beyond the bound, on one side, that declare a break: a stall the stamps come back
/// from within two seconds is no break.
pub const BREAK_RUN: usize = 3;

/// The newest two of the run must agree within this many spreads: a new level, not a ramp
/// still moving or a spike on its way back. No floor: the spread is the third-largest second
/// of each block over a day, some three standard deviations of one second's scatter or more,
/// so two seconds of a held level differ by under two spreads with a wide margin, and a floor
/// would only let a ramp pass as a level. Seconds beyond the bound on alternating sides end
/// the run at each change of side: they are neither declared nor run away, and not accepted
/// either, so the line stays the one from before them until seconds come back inside.
pub const AGREE_SPREADS: f64 = 2.0;

/// While the line fills after a move, a second is judged against the line through the seconds
/// held before it once this many are held, and against their mean below that. A mean leaves
/// out the stamps' drift against the count: at p ppm and k seconds held, a second two after
/// the newest held reads p ((k − 1)/2 + 2) off it, 750 µs at 100 ppm and twelve held, beyond
/// the bound with nothing moved. Three seconds are the fewest whose line is not two points'
/// exact fit; extrapolated to the second after the move (some three seconds from their mean)
/// its error is about two seconds' scatter, far inside a bound of eight spreads.
pub const LINE_MIN_S: usize = 3;

/// Seconds beyond the bound, on one side, after which a run whose newest two never agreed
/// restarts the line: the stamps run away from it, a lasting change of rate (a host's time
/// slewed hard, or the count's clock changed) whose residual grows by more than
/// [`AGREE_SPREADS`] spreads a second. Left alone it would freeze the watch, nothing accepted
/// and nothing declared, for as long as the rate lasts.
pub const RUNAWAY_S: usize = 10;

/// The bound a second's residual must lie beyond to count towards a break, s, on a stream of
/// local spread `spread_s`.
pub fn break_bound_s(spread_s: f64) -> f64 {
    (BREAK_SPREADS * spread_s).max(BREAK_FLOOR_S)
}

/// A move of the stamps against the count, declared.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Break {
    /// The move, s: the mean residual of the run's newest two seconds, which agree (a move
    /// that falls inside a second leaves that second's mean part way, and the run's first
    /// second is often it). + the stamps later against the count (frames lost, or the capture
    /// path's delay rose); − earlier (a delay that had been taken into the line fell: frames
    /// cannot be un-lost). A step of the stamps' clock moves them either way, where that
    /// clock can step.
    pub size_s: f64,
    /// The first second beyond the bound: its frame index and count time.
    pub from: u64,
    pub from_x_ns: i64,
    /// The local spread and the bound the run was told by, s.
    pub spread_s: f64,
    pub bound_s: f64,
    /// Told while the line was still filling: the size is against the few seconds held before
    /// the move ([`LINE_MIN_S`]), not a line through sixteen, and is less sure.
    pub during_fill: bool,
}

/// The stamps ran away from the line: [`RUNAWAY_S`] seconds beyond the bound without settling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunAway {
    /// The rate of the run's residuals, ppm: + the stamps gaining on the count.
    pub ppm: f64,
    /// The run's first second: its frame index and count time.
    pub from: u64,
    pub from_x_ns: i64,
}

/// What a second told of the stream's time line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Told {
    Moved(Break),
    RanAway(RunAway),
}

/// Each second's mean stamp against a [`TrailingLine`] over the last
/// [`TRAILING_S`](super::TRAILING_S) accepted seconds; a second beyond [`break_bound_s`] is
/// not accepted, so the line stays the one from before a move. [`BREAK_RUN`] seconds in a row
/// beyond it on the same side, the newest two agreeing within [`AGREE_SPREADS`] spreads,
/// declare a [`Break`]; the line then restarts from the new level. A run that goes on for
/// [`RUNAWAY_S`] without agreeing restarts it too ([`RunAway`]).
///
/// While the line fills (from the start, after a break), a second beyond the bound from what
/// is held starts the fill over from it, so a move is not fitted into the line as a slope;
/// the seconds before it are kept, and the run is judged against them in the same way
/// ([`LINE_MIN_S`]).
/// A run that comes back puts them back.
///
/// A missing second (no stamp) neither counts towards the run nor ends it; two in a row end
/// it, since a run must be seconds close enough together to be one level. The line is kept
/// across holes: over a hole of minutes a sixteen-second line's rate error moves its value by
/// a fraction of the bound.
#[derive(Debug, Clone, Default)]
pub struct BreakWatch {
    line: TrailingLine,
    /// While the line fills after a move: the seconds held before it.
    before: Option<TrailingLine>,
    /// The run of seconds beyond the bound: the newest [`BREAK_RUN`], oldest first, with their
    /// residuals.
    run: [(Second, f64); BREAK_RUN],
    run_len: usize,
    /// The first second of the run with its residual, and the seconds beyond in the run.
    run_from: Option<(Second, f64)>,
    run_secs: usize,
    /// Seconds missing in a row.
    missing: u32,
    /// The count time from which the seconds are on another line, until taken.
    cut: Option<i64>,
}

impl BreakWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the line and the run: a break told by other means, or a new stream.
    pub fn reset(&mut self) {
        self.line.reset();
        self.before = None;
        self.end_run();
        self.missing = 0;
        self.cut = None;
    }

    fn end_run(&mut self) {
        self.run_len = 0;
        self.run_from = None;
        self.run_secs = 0;
    }

    /// Accepted seconds held, up to [`TRAILING_S`](super::TRAILING_S): no verdict against a
    /// line before that many.
    pub fn accepted(&self) -> usize {
        self.line.len()
    }

    /// The count time from which the seconds are on another line than those before (a move
    /// started the fill over, was declared, or the stamps ran away), once.
    pub fn take_cut(&mut self) -> Option<i64> {
        self.cut.take()
    }

    /// A second without a stamp.
    pub fn skip(&mut self) {
        self.missing += 1;
        if self.missing >= 2 {
            self.end_run();
        }
    }

    /// One second `s` on a stream of local spread `spread_s`; what it tells, if anything.
    pub fn push(&mut self, s: Second, spread_s: f64) -> Option<Told> {
        self.missing = 0;
        let bound_s = break_bound_s(spread_s);
        let r = match &self.before {
            Some(b) => held_off(b, s),
            None => self.line.residual(s.x_ns, s.y_ns),
        };
        match r {
            Some(r) if r.abs() > bound_s => self.beyond(s, r, spread_s, bound_s),
            Some(_) if self.line.full() => {
                self.end_run();
                self.line.accept(s.x_ns, s.y_ns);
                None
            }
            Some(_) => {
                // The move came back: the seconds held before it are the line again.
                self.end_run();
                if let Some(b) = self.before.take() {
                    self.line = b;
                }
                self.fill(s, bound_s);
                None
            }
            None => {
                self.fill(s, bound_s);
                let started = self.before.as_ref().and_then(|b| held_off(b, s));
                if let Some(r) = started.filter(|r| r.abs() > bound_s) {
                    self.add(s, r);
                }
                None
            }
        }
    }

    /// A second onto the filling line: one beyond the bound from what is held starts the fill
    /// over from it, the seconds before kept as the level a move is judged against.
    fn fill(&mut self, s: Second, bound_s: f64) {
        if (self.line.off(s.x_ns, s.y_ns)).is_some_and(|o| o.abs() > bound_s) {
            if self.before.is_none() {
                self.before = Some(self.line.clone());
                self.cut = Some(s.x_ns);
            }
            self.line.reset();
        }
        self.line.accept(s.x_ns, s.y_ns);
        if self.line.full() {
            self.before = None;
        }
    }

    /// A second beyond the bound into the run, on the side of its residual `r`.
    fn add(&mut self, s: Second, r: f64) {
        if self.run_len > 0 && self.run[self.run_len - 1].1.signum() != r.signum() {
            self.end_run();
        }
        if self.run_len == BREAK_RUN {
            self.run.copy_within(1.., 0);
            self.run_len -= 1;
        }
        self.run[self.run_len] = (s, r);
        self.run_len += 1;
        self.run_from.get_or_insert((s, r));
        self.run_secs += 1;
    }

    fn beyond(&mut self, s: Second, r: f64, spread_s: f64, bound_s: f64) -> Option<Told> {
        self.add(s, r);
        let filling = self.before.is_some();
        if filling {
            self.fill(s, bound_s);
        }
        let (first, first_r) = self.run_from.unwrap_or((s, r));
        if self.run_len == BREAK_RUN {
            let (a, b) = (self.run[BREAK_RUN - 2], self.run[BREAK_RUN - 1]);
            if (b.1 - a.1).abs() <= AGREE_SPREADS * spread_s {
                self.restart(first.x_ns);
                return Some(Told::Moved(Break {
                    size_s: (a.1 + b.1) / 2.0,
                    from: first.from,
                    from_x_ns: first.x_ns,
                    spread_s,
                    bound_s,
                    during_fill: filling,
                }));
            }
        }
        if self.run_secs < RUNAWAY_S {
            return None;
        }
        let span_s = s.x_ns.wrapping_sub(first.x_ns) as f64 * 1e-9;
        self.restart(first.x_ns);
        Some(Told::RanAway(RunAway {
            ppm: (r - first_r) / span_s * 1e6,
            from: first.from,
            from_x_ns: first.x_ns,
        }))
    }

    /// The line restarts from the run's newest two seconds, the seconds from `x_ns` on
    /// another line than those before.
    fn restart(&mut self, x_ns: i64) {
        let seed = [self.run[BREAK_RUN - 2].0, self.run[BREAK_RUN - 1].0];
        self.line.reset();
        self.before = None;
        self.end_run();
        for p in seed {
            self.line.accept(p.x_ns, p.y_ns);
        }
        self.cut = Some(x_ns);
    }
}

/// `s` less the seconds held before a move ([`LINE_MIN_S`]), s.
fn held_off(held: &TrailingLine, s: Second) -> Option<f64> {
    if held.len() >= LINE_MIN_S {
        held.off(s.x_ns, s.y_ns)
    } else {
        held.level_off(s.y_ns)
    }
}

/// A stream's [`LineBlock`] and [`BreakWatch`] fed together: each second read against the
/// spread as it stood before it, and the block cut wherever the watch put the seconds on
/// another line (a move, told or starting the fill over, or a run away), so a move is never
/// read as scatter.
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

    /// One second; what it tells, if anything.
    pub fn push(&mut self, s: Second) -> Option<Told> {
        let told = self.watch.push(s, self.block.spread_s());
        if let Some(x) = self.watch.take_cut() {
            self.block.cut_from(x);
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

    /// How far the stamps scatter, s, while blocks beyond [`SPREAD_CEILING_S`] are the rule:
    /// the spread and the bound are then held at the ceiling's.
    ///
    /// [`SPREAD_CEILING_S`]: super::SPREAD_CEILING_S
    pub fn beyond_s(&self) -> Option<f64> {
        self.block.spread.beyond_s()
    }

    /// The figure of a block just set aside, beyond the ceiling, once (see
    /// [`SpreadBlocks::take_set_aside`]).
    pub fn take_set_aside(&mut self) -> Option<f64> {
        self.block.spread.take_set_aside()
    }

    /// The bound in use, s.
    pub fn bound_s(&self) -> f64 {
        break_bound_s(self.block.spread_s())
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
