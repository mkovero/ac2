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
//! blocks and the open one. A block whose figure is beyond [`SPREAD_CEILING_S`] gets none: it
//! is set aside, unless blocks that far out are the rule ([`CEILING_RULE`]), when the spread
//! is held at the ceiling.

mod least;
mod local;
mod trailing;
pub use least::LeastSpread;
pub use local::{
    AGREE_SPREADS, BREAK_FLOOR_S, BREAK_RUN, BREAK_SPREADS, Break, BreakWatch, LineBlock,
    LocalLine, RUNAWAY_S, RunAway, SEGMENT_MIN_S, Second, Told, break_bound_s,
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

/// The closing block's last seconds, the largest [`CARRIED`] of which open the next block when
/// at least [`CARRIED`] of them lie beyond the closing block's own figure. A level the step
/// rule could trip on (three of four stamps beyond) that a boundary splits two and one has its
/// two seconds before the boundary among the closing block's last four; carried, they reach
/// [`BLOCK_RANK`] with the one after it. Without the carry such a swing would reach the rank
/// in neither block. Five seconds take in the four and one to spare for a level that began a
/// second early. Seconds no further out than the closing block's figure are already counted
/// in it, and a lone second beyond it is no level: carried, it would make two lone wild
/// seconds of the next block a figure. A level split one and two cannot be told from that
/// lone second, and is not carried either.
pub const CARRY_S: usize = 5;

/// Residuals carried into the next block: one short of [`BLOCK_RANK`], so a carried pair
/// sets the next block's figure only with a third second at their level or beyond. That
/// third may be any second of the next block, not only one next to the boundary: the carried
/// pair ranks with the block's seconds as its own would, so a pair and one wild second later
/// make a figure as three wild seconds of one block do.
pub const CARRIED: usize = BLOCK_RANK - 1;

/// Closed blocks remembered: a day. A host's load follows a daily cycle, and latency swings
/// come with it, not on a fixed spacing; a memory shorter than the cycle forgets a swing
/// before the next one of a quiet stretch comes, and the first swing after it trips again. A
/// latency regime that ended widens the bound for a day more.
pub const KEPT_BLOCKS: usize = 144;

/// Blocks with a figure held in memory before the spread counts as measured: an hour of
/// settled stamps. Fewer than that (at the start, or after hours with no stamps pushed have
/// aged the figures out) says too little of how far the stamps reach, and the start value
/// applies. A stream's own line is measured an hour into the stream. A clock relation's first
/// block is mostly its servo settling, under [`BLOCK_MIN_PUSHED`] residuals and so no figure:
/// its spread is measured some seventy minutes in.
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

/// The most the spread reads, s. A callback's wake latency, swings included, does not reach
/// this far about the tracked line: a block whose figure is beyond it holds something else
/// (a lasting step just under the bound, which the servo follows as phase over minutes; a
/// rate change it follows; a move nothing flagged) and gets no figure. Figured, one such
/// event would widen the bound for the step after it for a day, and that step's following
/// the next, and so on. Stamps that do scatter this far as the rule ([`CEILING_RULE`]) are no
/// longer a time reference a step could be told on: the spread is held here, and the bound at
/// [`STEP_SPREADS`] times it.
pub const SPREAD_CEILING_S: f64 = 300e-6;

/// Blocks beyond [`SPREAD_CEILING_S`] are the rule, and the spread is held there, when at
/// least `.0` of the last `.1` closed blocks were (figured or set aside alike), the open one
/// counting as one more once it holds [`OPEN_MIN_S`] and is beyond. One event costs the block
/// it fell in, and a second within the hour the one it fell in as well: three of six is more
/// than events do. A relation that scatters that far for good is held at the ceiling within
/// two closed blocks and a minute of the third, under half an hour.
pub const CEILING_RULE: (usize, usize) = (3, 6);

// The rule's ring is indexed by the closed blocks' slot: it wraps with them.
const _: () = assert!(KEPT_BLOCKS.is_multiple_of(CEILING_RULE.1));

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

/// The rate bound, ppm, of a slow window (minutes) spanning `span_s` seconds on a relation
/// whose spread is `spread_s`: `base_ppm` plus the rate a level change of one spread can put
/// on the window's least-squares fit, [`LEVEL_RATE_FACTOR`] · spread / span. Over minutes that
/// tilt is a fraction of a ppm (0.36 ppm for a 144 µs swing over 600 s), so the bound stays
/// near its base. [`STEP_SPREADS`] does not apply: its margin tells a step from a swing's peak
/// among single stamps, while the level a swing holds reaches no further than the spread.
///
/// The cost is time. A rate R appearing inside a full window of span T reads, at fraction
/// a = t / T of the span after its onset, R (3a² − 2a³) on the fitted slope (the
/// least-squares slope of a ramp starting at the window's fraction 1 − a). The window is
/// judged against a rate that follows the step too: a clock servo carries a small step mostly
/// as phase at first and closes on its rate over a time of its own, g(t) of the step by
/// time t. The step is told once R (3a² − 2a³ − g(t)) exceeds the bound, a few minutes after
/// its onset for a step a few times the bound; one whose gap (3a² − 2a³ − g) never reaches
/// bound / R in the span, the servo following it all the while, is never told.
pub fn slow_rate_bound_ppm(base_ppm: f64, spread_s: f64, span_s: f64) -> f64 {
    base_ppm + LEVEL_RATE_FACTOR * spread_s / span_s * 1e6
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
    /// The [`BLOCK_RANK`]th largest residual of each of the last closed blocks that were beyond
    /// [`SPREAD_CEILING_S`], a ring in step with `figures`; zero for one that was not.
    recent: [f64; CEILING_RULE.1],
    /// Blocks set aside since the last reset, and the figure of the newest one set aside while
    /// the ceiling was not the rule, until taken.
    set_aside: u64,
    untold: Option<f64>,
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
            recent: [0.0; CEILING_RULE.1],
            set_aside: 0,
            untold: None,
            ignored: 0,
        }
    }

    /// Forget everything: a new stream, whose stamps say nothing of the last one's.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One second's residual about the tracked line, s; its sign is ignored. A non-finite
    /// residual is ignored and counted in [`SpreadBlocks::ignored`]: it carries no size, and
    /// would put its block beyond the ceiling.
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
        let figure = self.top[BLOCK_RANK - 1];
        let beyond = full && figure > SPREAD_CEILING_S;
        self.figures[self.next] = (full && !beyond).then_some(figure);
        self.recent[self.next % CEILING_RULE.1] = if beyond { figure } else { 0.0 };
        self.next = (self.next + 1) % KEPT_BLOCKS;
        let held = self.figures.iter().flatten();
        self.held = held.clone().count();
        self.closed_max = held.copied().fold(0.0, f64::max);
        let mut carry = self.last;
        let run = carry.iter().filter(|r| **r > figure).count();
        carry.sort_by(|a, b| b.total_cmp(a));
        self.top = [0.0; BLOCK_RANK];
        self.elapsed = 0;
        self.pushed = 0;
        if run >= CARRIED {
            carry[..CARRIED].iter().for_each(|r| self.rank(*r));
        }
        if beyond {
            self.set_aside += 1;
            if !self.beyond_ceiling() {
                self.untold = Some(figure);
            }
        }
    }

    /// The open block's figure, once it holds [`OPEN_MIN_S`]; zero before.
    fn open(&self) -> f64 {
        if self.pushed >= OPEN_MIN_S {
            self.top[BLOCK_RANK - 1]
        } else {
            0.0
        }
    }

    /// The figure as measured, s: the largest among the last [`KEPT_BLOCKS`] closed blocks
    /// and the open one, not floored. A figure beyond [`SPREAD_CEILING_S`] is no latency
    /// scatter: such a closed block has none, and the open one is left out while it is beyond.
    pub fn figure_s(&self) -> f64 {
        let open = self.open();
        let open = if open > SPREAD_CEILING_S { 0.0 } else { open };
        self.closed_max.max(open)
    }

    /// Whether blocks beyond [`SPREAD_CEILING_S`] are the rule ([`CEILING_RULE`]): the stamps
    /// scatter further than a step can be told through, and the spread is held at the ceiling.
    pub fn beyond_ceiling(&self) -> bool {
        let closed = self.recent.iter().filter(|f| **f > 0.0).count();
        let open = usize::from(self.open() > SPREAD_CEILING_S);
        closed + open >= CEILING_RULE.0
    }

    /// How far the stamps scatter while that is beyond the ceiling as the rule, s: the largest
    /// [`BLOCK_RANK`]th residual of the blocks that make it so.
    pub fn beyond_s(&self) -> Option<f64> {
        self.beyond_ceiling()
            .then(|| self.recent.iter().copied().fold(self.open(), f64::max))
    }

    /// The spread, s: [`SPREAD_CEILING_S`] while blocks beyond it are the rule, else the
    /// [`figure`](SpreadBlocks::figure_s), no less than [`START_SPREAD_S`] until it is
    /// [`measured`](SpreadBlocks::measured).
    pub fn spread_s(&self) -> f64 {
        if self.beyond_ceiling() {
            return SPREAD_CEILING_S;
        }
        let seen = self.figure_s();
        if self.measured() {
            seen
        } else {
            seen.max(START_SPREAD_S)
        }
    }

    /// Whether at least [`MEASURED_BLOCKS`] blocks with a figure are in memory: otherwise the
    /// spread is the start value or more. A block set aside has no figure.
    pub fn measured(&self) -> bool {
        self.held >= MEASURED_BLOCKS
    }

    /// The figure of a block just set aside while the ceiling was not the rule, s, once: the
    /// caller says what it cost.
    pub fn take_set_aside(&mut self) -> Option<f64> {
        self.untold.take()
    }

    /// Blocks set aside since the last reset.
    pub fn set_aside(&self) -> u64 {
        self.set_aside
    }

    /// Non-finite residuals ignored since the last reset.
    pub fn ignored(&self) -> u64 {
        self.ignored
    }
}

#[cfg(test)]
mod tests;
