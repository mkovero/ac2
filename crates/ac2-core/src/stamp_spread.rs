//! The spread of capture stamps about the line tracked through them, measured from the
//! stamps themselves: a clock relation's (both rigs' stamps mixed), or one stream's own.
//!
//! A stamp's error is mostly the audio callback's wake latency on the host that took it. That
//! latency can change level for seconds to over a minute as the host's load changes, so the
//! stamps swing by more than the tracking filter's modelled noise while neither the audio
//! clock nor system time moves. A rule that tells a step in the stamps from noise must know
//! how far these stamps reach; the filter's model, the same for every source, cannot say.
//!
//! The figure is built from blocks of [`BLOCK_S`] seconds, one residual a second. A block's
//! figure is its [`BLOCK_RANK`]th largest: a lone late cycle, or the stamps of a real step
//! before it is declared, do not raise it, while a level held as long as a step takes to be
//! told counts in full. The spread is the largest figure among the last [`KEPT_BLOCKS`] closed
//! blocks and the open one, no more than [`SPREAD_CEILING_S`].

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
/// time and the memory of [`KEPT_BLOCKS`] spans a fixed day.
pub const BLOCK_S: usize = 600;

/// A block closes with a figure only when it holds this many residuals: with fewer, most of
/// it was seconds the tracked line was not settled for (a break and its re-acquisition), and
/// its [`BLOCK_RANK`]th largest would stand for a far smaller share of its seconds. Such a
/// block neither widens the spread nor counts towards [`MEASURED_BLOCKS`].
pub const BLOCK_MIN_PUSHED: usize = 300;

/// A block's figure is its `BLOCK_RANK`th largest residual. The step rule declares a step on
/// three stamps beyond its bound, so a level the stamps hold for three seconds is what the
/// figure must see: a figure that ignored more seconds than that would miss the very swings
/// the rule trips on. A real step pushes at most two stamps before it is declared and its
/// hold begins, and a lone wild second or two (a late cycle) is likewise left to the rest.
pub const BLOCK_RANK: usize = 3;

/// The closing block's last seconds, the largest [`CARRIED`] of which open the next block. A
/// level the step rule could trip on (three of four stamps beyond) that a boundary splits has
/// its seconds before the boundary among the closing block's last four; carried, they reach
/// [`BLOCK_RANK`] with those after it. Without the carry a swing split two and one between
/// blocks would reach the rank in neither. Five seconds take in the four and one to spare
/// for a level that began a second early.
pub const CARRY_S: usize = 5;

/// Residuals carried into the next block: one short of [`BLOCK_RANK`], so a carried pair
/// sets the next block's figure only with a third second at their level after the boundary.
pub const CARRIED: usize = BLOCK_RANK - 1;

/// Closed blocks remembered: a day. A host's load follows a daily cycle, and latency swings
/// come with it, not on a fixed spacing; a memory shorter than the cycle forgets a swing
/// before the next one of a quiet stretch comes, and the first swing after it trips again. A
/// latency regime that ended widens the bound for a day more.
pub const KEPT_BLOCKS: usize = 144;

/// Blocks with a figure held in memory before the spread counts as measured: an hour of
/// settled stamps. Fewer than that (at the start, or after hours with no stamps pushed have
/// aged the figures out) says too little of how far the stamps reach, and the start value
/// applies.
pub const MEASURED_BLOCKS: usize = 6;

/// The open block counts once it holds this many residuals: fewer than this, its
/// [`BLOCK_RANK`]th largest would be most of what it holds.
pub const OPEN_MIN_S: usize = 60;

/// The spread assumed while the figure is not [`measured`](SpreadBlocks::measured), s: the
/// order of a scheduling delay of an audio callback's wake on a loaded general-purpose host,
/// about 0.15 ms. Stamps that have not yet shown their own swings are taken to swing that far
/// rather than one be mistaken for a step, while a step of system time that matters
/// (milliseconds) is still told.
pub const START_SPREAD_S: f64 = 150e-6;

/// The most the spread reads, s, whatever the figure: stamps that scatter more than this
/// about the tracked phase are no longer a time reference a step could be told on, and the
/// bound must not follow them further. Without it a lasting step just under the bound, which
/// the servo follows as phase over minutes, sets the figure itself and widens the bound for
/// the step after it, and so on; the ceiling ends that chain at [`STEP_SPREADS`] times it.
pub const SPREAD_CEILING_S: f64 = 300e-6;

/// A stamp counts towards a step only beyond this many times the relation's spread (as well as
/// beyond the tracking filter's gate). The step rule judges a stamp's innovation against the
/// line from before the run of stamps beyond the gate, while the spread is figured on the
/// stamps about the tracked phase. That line carries the filter's estimate of the stamps'
/// wander, a low-pass of the same residuals the spread bounds, so a stamp within the spread
/// about the phase lies within twice the spread of the line, at worst when the estimate sits
/// at one edge and the stamp at the other. The bound sits half a spread beyond that for the
/// white part of the stamps and the line's coasting since the run began (well under a
/// microsecond over the run's dozen stamps at the servo's settled rate error). A step is then
/// told once it is the bound plus the stamps' own offset at that moment; one under the bound
/// the filter follows as phase.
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

/// The stamp spread from one-second residuals (see the module documentation). Fixed size:
/// nothing allocates after [`SpreadBlocks::new`], and reading the spread is a comparison, the
/// closed blocks' largest figure kept as they close.
#[derive(Debug, Clone)]
pub struct SpreadBlocks {
    /// The open block's largest residuals so far, largest first; zero where fewer were pushed.
    top: [f64; BLOCK_RANK],
    /// The open block's last [`CARRY_S`] seconds, at `elapsed % CARRY_S`; zero for a skipped
    /// one.
    last: [f64; CARRY_S],
    /// Seconds elapsed in the open block, pushed or skipped.
    elapsed: usize,
    /// Residuals pushed into the open block.
    pushed: usize,
    /// Figures of the last closed blocks, a ring; `None` for a block closed without one, or
    /// none closed yet.
    figures: [Option<f64>; KEPT_BLOCKS],
    /// Slot of the next block to close.
    next: usize,
    /// The largest of `figures`, and how many of them hold one.
    closed_max: f64,
    held: usize,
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
            last: [0.0; CARRY_S],
            elapsed: 0,
            pushed: 0,
            figures: [None; KEPT_BLOCKS],
            next: 0,
            closed_max: 0.0,
            held: 0,
            ignored: 0,
        }
    }

    /// Forget everything: a new stream, whose stamps say nothing of the last one's.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One second's residual about the tracked line, s; its sign is ignored. A non-finite
    /// residual is ignored and counted in [`SpreadBlocks::ignored`]: it carries no size, and
    /// a figure made infinite would hold the spread at its ceiling for a day.
    pub fn push(&mut self, residual_s: f64) {
        if !residual_s.is_finite() {
            self.ignored += 1;
            return;
        }
        let r = residual_s.abs();
        self.rank(r);
        self.last[self.elapsed % CARRY_S] = r;
        self.pushed += 1;
        self.tick();
    }

    /// One second without a residual: the stamp was set aside, or the line it would be read
    /// against was not settled. Time passes for the blocks all the same.
    pub fn skip(&mut self) {
        self.last[self.elapsed % CARRY_S] = 0.0;
        self.tick();
    }

    fn rank(&mut self, r: f64) {
        if let Some(at) = self.top.iter().position(|t| r > *t) {
            self.top.copy_within(at..BLOCK_RANK - 1, at + 1);
            self.top[at] = r;
        }
    }

    fn tick(&mut self) {
        self.elapsed += 1;
        if self.elapsed < BLOCK_S {
            return;
        }
        let full = self.pushed >= BLOCK_MIN_PUSHED;
        self.figures[self.next] = full.then_some(self.top[BLOCK_RANK - 1]);
        self.next = (self.next + 1) % KEPT_BLOCKS;
        let held = self.figures.iter().flatten();
        self.held = held.clone().count();
        self.closed_max = held.copied().fold(0.0, f64::max);
        let mut carry = self.last;
        carry.sort_by(|a, b| b.total_cmp(a));
        self.top = [0.0; BLOCK_RANK];
        carry[..CARRIED].iter().for_each(|r| self.rank(*r));
        self.elapsed = 0;
        self.pushed = 0;
    }

    /// The figure as measured, s: the largest among the last [`KEPT_BLOCKS`] closed blocks
    /// and the open one (once it holds [`OPEN_MIN_S`]), neither floored nor capped.
    pub fn figure_s(&self) -> f64 {
        let open = if self.pushed >= OPEN_MIN_S {
            self.top[BLOCK_RANK - 1]
        } else {
            0.0
        };
        self.closed_max.max(open)
    }

    /// Whether the figure is beyond [`SPREAD_CEILING_S`]: the stamps scatter further than a
    /// step can be told through, and the spread is held at the ceiling.
    pub fn beyond_ceiling(&self) -> bool {
        self.figure_s() > SPREAD_CEILING_S
    }

    /// The spread, s: the [`figure`](SpreadBlocks::figure_s), no less than
    /// [`START_SPREAD_S`] until it is [`measured`](SpreadBlocks::measured), and never more
    /// than [`SPREAD_CEILING_S`].
    pub fn spread_s(&self) -> f64 {
        let seen = self.figure_s();
        let floored = if self.measured() {
            seen
        } else {
            seen.max(START_SPREAD_S)
        };
        floored.min(SPREAD_CEILING_S)
    }

    /// Whether at least [`MEASURED_BLOCKS`] blocks with a figure are in memory: otherwise the
    /// spread is the start value or more.
    pub fn measured(&self) -> bool {
        self.held >= MEASURED_BLOCKS
    }

    /// Non-finite residuals ignored since the last reset.
    pub fn ignored(&self) -> u64 {
        self.ignored
    }
}

#[cfg(test)]
mod tests;
