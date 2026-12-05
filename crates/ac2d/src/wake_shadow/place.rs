//! Each block's wall time, read from its frames, and the row budget.
//!
//! A hand-off pops every block that came since the last one at one instant, so a block's
//! own wall reading is its pop time, late by the audio captured after it and by the
//! hand-off's wait. Frames do not have that spread: a block's wall time is taken as the
//! wall time its end maps to, through the least pop lateness seen (`wall − end · nominal
//! period`, least over the last one or two spans of [`MAP_SPAN_S`]). The least lateness
//! is the pop that came soonest after capture, the best evidence of when capture was, as
//! the least-late wake is for the stamp clock.

use super::{
    BREAK_GAP_S, BUDGET, BUDGET_S, MAP_SPAN_S, Out, RESERVE, Row, STEP_NS, STEP_ROWS, Shadow,
};

/// Frames to wall time: `w0 + off + (end − f0) · nominal period`, ns.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WallMap {
    w0: u64,
    f0: u64,
    off: f64,
    /// The previous block's lateness, to count disagreements once each.
    last: f64,
    /// Least lateness of this span and of the one before, and where this span ends in
    /// `elapsed`.
    span_min: f64,
    prev_min: f64,
    span_end: u64,
}

impl WallMap {
    fn new(wall: u64, end: u64, span_end: u64) -> Self {
        Self {
            w0: wall,
            f0: end,
            off: 0.0,
            last: 0.0,
            span_min: 0.0,
            prev_min: f64::INFINITY,
            span_end,
        }
    }

    /// How late `wall` is against where the map carries `end` at zero offset, ns.
    fn lateness(&self, wall: u64, end: u64, nom_ns: f64) -> f64 {
        wall.wrapping_sub(self.w0) as i64 as f64 - end.wrapping_sub(self.f0) as i64 as f64 * nom_ns
    }

    fn wall(&self, end: u64, nom_ns: f64) -> u64 {
        let ns = self.off + end.wrapping_sub(self.f0) as i64 as f64 * nom_ns;
        self.w0.wrapping_add_signed(ns.round() as i64)
    }

    /// A pop sooner than the map says moves it at once; one later only once neither this
    /// span nor the last held a sooner one, so a wall clock running slow of the frames is
    /// followed and a late hand-off is not.
    fn track(&mut self, late: f64, elapsed: u64, span: u64) {
        if late < self.off {
            self.off = late;
        }
        self.span_min = self.span_min.min(late);
        if elapsed >= self.span_end {
            let least = self.prev_min.min(self.span_min);
            if least.is_finite() && least > self.off {
                self.off = least;
            }
            self.prev_min = self.span_min;
            self.span_min = f64::INFINITY;
            self.span_end = elapsed.saturating_add(span);
        }
    }
}

impl<O: Out> Shadow<O> {
    /// The wall time of a block ending at frame `end` popped at `wall`, and how far wall
    /// time and frames disagree when that closes the buckets.
    pub(super) fn place(&mut self, wall: u64, end: u64) -> (u64, Option<f64>) {
        let span = MAP_SPAN_S.saturating_mul(self.sec_frames);
        let span_end = self.elapsed.saturating_add(span);
        let Some(m) = &mut self.map else {
            self.map = Some(WallMap::new(wall, end, span_end));
            return (wall, None);
        };
        let late = m.lateness(wall, end, self.nom_ns);
        let jump = (late - m.last).abs() > STEP_NS;
        m.last = late;
        let by = late - m.off;
        if by.is_finite() && by.abs() <= STEP_NS {
            m.track(late, self.elapsed, span);
            return (m.wall(end, self.nom_ns), None);
        }
        let placed = m.wall(end, self.nom_ns);
        let spaced = self.step_at.is_none_or(|t| {
            self.elapsed.saturating_sub(t) >= BREAK_GAP_S.saturating_mul(self.sec_frames)
        });
        if spaced && self.budget_n + STEP_ROWS <= BUDGET - RESERVE {
            self.map = Some(WallMap::new(wall, end, span_end));
            self.step_at = Some(self.elapsed);
            self.budget_n += STEP_ROWS;
            return (wall, Some(by));
        }
        if jump {
            self.steps_untold = self.steps_untold.saturating_add(1);
        }
        (placed, None)
    }

    /// Starts a new budget span when `elapsed` has left the last.
    pub(super) fn roll_budget(&mut self) {
        let key = self.elapsed / BUDGET_S.saturating_mul(self.sec_frames).max(1);
        if key != self.budget_key {
            self.budget_key = key;
            self.budget_n = 0;
        }
    }

    /// Whether a row of `kind` is held back by the budget. The rows never withheld are
    /// not counted: the reserve is theirs.
    pub(super) fn withhold(&mut self, kind: Row) -> bool {
        if !kind.withholdable() {
            return false;
        }
        if self.budget_n >= BUDGET - RESERVE {
            self.withheld = self.withheld.saturating_add(1);
            return true;
        }
        self.budget_n = self.budget_n.saturating_add(1);
        false
    }
}
