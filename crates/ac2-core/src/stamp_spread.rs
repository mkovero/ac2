//! The spread of a clock relation's capture stamps about the line tracked through them,
//! measured from the stamps themselves.
//!
//! A stamp's error is mostly the audio callback's wake latency on the host that stamps it.
//! On some hosts that latency changes level for seconds to over a minute, about hourly, so the
//! stamps swing by more than the tracking filter's modelled noise while neither the audio clock
//! nor system time moves. A rule that tells a step in the stamps from noise must know how far
//! this relation's own stamps reach; the filter's model, the same on every host, cannot say.
//!
//! The figure is built from blocks of [`BLOCK_S`] seconds, one residual a second. A block's figure is its
//! 99th percentile (the [`BLOCK_RANK`]th largest): a lone late cycle, or the few stamps of a
//! real step, do not raise it, while an excursion longer than that counts in full. The spread
//! is the largest figure among the last [`KEPT_BLOCKS`] closed blocks and the open one.

mod least;
mod local;
mod trailing;
pub use least::LeastSpread;
pub use local::{
    AGREE_SPREADS, BREAK_FLOOR_S, BREAK_RUN, BREAK_SPREADS, Break, BreakWatch, LineBlock,
    LocalLine, SEGMENT_MIN_S, Second, break_bound_s,
};
pub use trailing::{TRAILING_S, TrailingLine};

/// Seconds per block. A block closes on elapsed seconds, pushed or skipped, so its age is
/// time and the memory of [`KEPT_BLOCKS`] spans a fixed four hours.
pub const BLOCK_S: usize = 600;

/// A block closes with a figure only when it holds this many residuals: with fewer, most of
/// it was seconds the tracked line was not settled for (a break and its re-acquisition), and
/// its [`BLOCK_RANK`]th largest would be a rank far above its 99th percentile. Such a block
/// neither widens the spread nor counts towards [`MEASURED_BLOCKS`].
pub const BLOCK_MIN_PUSHED: usize = 300;

/// A block's figure is its `BLOCK_RANK`th largest residual: the 99th percentile of
/// [`BLOCK_S`]. Up to `BLOCK_RANK − 1` wild seconds in a block (a single late cycle, the three
/// stamps of a real step before the step is declared) leave the figure on the rest; a latency
/// level held for `BLOCK_RANK` seconds or more sets it.
pub const BLOCK_RANK: usize = 6;

/// Closed blocks remembered: four hours. Latency swings come about hourly, so the memory spans
/// several of them and the figure does not fall between swings; a latency regime that ended
/// stops widening the figure four hours later.
pub const KEPT_BLOCKS: usize = 24;

/// Blocks closed with a figure before the spread counts as measured: one hour, about one
/// swing's spacing.
pub const MEASURED_BLOCKS: usize = 6;

/// The open block counts once it holds this many residuals: fewer than this, its
/// [`BLOCK_RANK`]th largest would be most of what it holds.
pub const OPEN_MIN_S: usize = 60;

/// The spread assumed until [`MEASURED_BLOCKS`] have closed, s: just above the widest
/// latency swing measured on any host (±144 µs), so a relation's first hour cannot mistake a
/// swing it has not yet seen for a step.
pub const START_SPREAD_S: f64 = 150e-6;

/// A stamp counts towards a step only beyond this many times the relation's spread (as well as
/// beyond the tracking filter's gate). The spread is a 99th percentile per ten-minute block, so
/// a swing held for tens of seconds sets it near its plateau, never at its peak: on relations
/// whose stamps swing, their largest offset from the tracked phase reaches about 1.5 times the
/// spread. The bound sits that far plus a margin for the stamps' wander against the line from
/// before the swing; at 2 it still trips now and then on a swing, at 2.5 it does not. A step
/// is then told once it is about 2.5–3 times the spread (beyond the bound and the stamps' own
/// offset at that moment): 130–250 µs on a relation whose spread reads 50–90 µs. A step of
/// system time that matters is milliseconds; one under the bound the filter follows as phase.
pub const STEP_SPREADS: f64 = 2.5;

/// A least-squares rate through stamps whose level changes by Δ inside the window is off by up
/// to this times Δ / span. For points evenly spread over a span T the fitted slope moves by
/// `Σ (xᵢ − x̄) eᵢ / Σ (xᵢ − x̄)²` under errors `eᵢ`. The denominator is n T² / 12; for errors
/// confined to a range Δ the numerator is largest when every point after the mean is raised
/// by Δ and none before it is (a step at the centre), n T Δ / 8. The worst case is
/// 12 / 8 · Δ / T. A step at fraction a of the span moves it by 6 a (1 − a) Δ / T, a level
/// held for a while and dropped back by at most 0.75 Δ / T. A window cut into segments by gaps
/// (each fitted about its own mean) can read more; this bound does not cover that.
pub const LEVEL_RATE_FACTOR: f64 = 1.5;

/// The rate bound, ppm, of a window spanning `span_s` seconds on a relation whose spread is
/// `spread_s`: `base_ppm` plus the rate that a level change the step rule takes as phase (up
/// to [`STEP_SPREADS`] times the spread) can put on the window's least-squares fit
/// ([`LEVEL_RATE_FACTOR`]). A latency swing inside the spread then reads as neither a step nor
/// a rate change, while a rate change beyond the widening still does.
pub fn rate_bound_ppm(base_ppm: f64, spread_s: f64, span_s: f64) -> f64 {
    base_ppm + LEVEL_RATE_FACTOR * STEP_SPREADS * spread_s / span_s * 1e6
}

/// The relation's stamp spread from one-second residuals (see the module documentation). Fixed
/// size: nothing allocates after [`SpreadBlocks::new`].
#[derive(Debug, Clone)]
pub struct SpreadBlocks {
    /// The open block's largest residuals so far, largest first; zero where fewer were pushed.
    top: [f64; BLOCK_RANK],
    /// Seconds elapsed in the open block, pushed or skipped.
    elapsed: usize,
    /// Residuals pushed into the open block.
    pushed: usize,
    /// Figures of the last closed blocks, a ring; zero for a block closed without one, or none
    /// closed yet.
    figures: [f64; KEPT_BLOCKS],
    /// Slot of the next block to close.
    next: usize,
    /// Blocks closed with a figure since the last reset, up to [`MEASURED_BLOCKS`] (more says
    /// nothing new).
    closed: usize,
    /// Non-finite residuals ignored since the last reset.
    ignored: u64,
}

impl Default for SpreadBlocks {
    fn default() -> Self {
        Self::new()
    }
}

impl SpreadBlocks {
    pub fn new() -> Self {
        Self {
            top: [0.0; BLOCK_RANK],
            elapsed: 0,
            pushed: 0,
            figures: [0.0; KEPT_BLOCKS],
            next: 0,
            closed: 0,
            ignored: 0,
        }
    }

    /// Forget everything: a new stream, whose stamps say nothing of the last one's.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One second's residual about the tracked line, s; its sign is ignored. A non-finite
    /// residual is ignored and counted in [`SpreadBlocks::ignored`]: it carries no size, and
    /// a figure made infinite would silence the rule that reads it for four hours.
    pub fn push(&mut self, residual_s: f64) {
        if !residual_s.is_finite() {
            self.ignored += 1;
            return;
        }
        let r = residual_s.abs();
        if let Some(at) = self.top.iter().position(|t| r > *t) {
            self.top.copy_within(at..BLOCK_RANK - 1, at + 1);
            self.top[at] = r;
        }
        self.pushed += 1;
        self.tick();
    }

    /// One second without a residual: the stamp was set aside, or the line it would be read
    /// against was not settled. Time passes for the blocks all the same.
    pub fn skip(&mut self) {
        self.tick();
    }

    fn tick(&mut self) {
        self.elapsed += 1;
        if self.elapsed < BLOCK_S {
            return;
        }
        let full = self.pushed >= BLOCK_MIN_PUSHED;
        self.figures[self.next] = if full { self.top[BLOCK_RANK - 1] } else { 0.0 };
        self.next = (self.next + 1) % KEPT_BLOCKS;
        if full {
            self.closed = (self.closed + 1).min(MEASURED_BLOCKS);
        }
        self.top = [0.0; BLOCK_RANK];
        self.elapsed = 0;
        self.pushed = 0;
    }

    /// The spread, s: the largest figure among the last [`KEPT_BLOCKS`] closed blocks and the
    /// open one (once it holds [`OPEN_MIN_S`]); until the figure is [`measured`], no less than
    /// [`START_SPREAD_S`].
    ///
    /// [`measured`]: SpreadBlocks::measured
    pub fn spread_s(&self) -> f64 {
        let open = if self.pushed >= OPEN_MIN_S {
            self.top[BLOCK_RANK - 1]
        } else {
            0.0
        };
        let seen = self.figures.iter().copied().fold(open, f64::max);
        if self.measured() {
            seen
        } else {
            seen.max(START_SPREAD_S)
        }
    }

    /// Whether [`MEASURED_BLOCKS`] have closed with a figure since the last reset: before that the spread
    /// is the start value or more.
    pub fn measured(&self) -> bool {
        self.closed >= MEASURED_BLOCKS
    }

    /// Non-finite residuals ignored since the last reset.
    pub fn ignored(&self) -> u64 {
        self.ignored
    }
}

#[cfg(test)]
mod tests;
