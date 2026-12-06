//! A move of this rig's own capture stamps against its frame count, against a step of a
//! relation's stamps seen at about the same time.
//!
//! Every remote capture is placed on this rig's index through this rig's own stamps, so when
//! they move (frames lost with no gap in the index, or this host's time stepped) every
//! relation's stamps jump by the same amount. The stream's own watch declares the move at its
//! third second beyond its bound; a relation's step rule trips at its third stamp beyond its
//! own. Either can come first. The jump is this rig's own, already told, and the break resets
//! every relation's phase: a step's hold, there to keep a ramp through the stamp lines from
//! being taken for rate, adds nothing.

/// A step and a move of this rig's own stamps this close together, s of this rig's audio, are
/// one event: the stream declares the move at its third second, the step rule at its third
/// stamp, a second apart at most when both see the same jump, and a second's mean of stamps
/// can hold the jump half way.
pub(super) const OWN_BREAK_S: f64 = 5.0;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct OwnBreak {
    /// This rig's index at the block that carried the last move of its own stamps.
    broke_at: Option<u64>,
    /// This rig's index when the step hold in force began.
    step_at: Option<u64>,
}

impl OwnBreak {
    fn within(from: u64, latest: u64, rate: u32) -> bool {
        latest.saturating_sub(from) as f64 <= OWN_BREAK_S * f64::from(rate)
    }

    /// A step hold began at `latest`.
    pub(super) fn stepped(&mut self, latest: u64) {
        self.step_at = Some(latest);
    }

    /// The step hold ended.
    pub(super) fn hold_ended(&mut self) {
        self.step_at = None;
    }

    /// This rig's own stamps moved, told at its index `at`: where the step hold in force began,
    /// if it began within [`OWN_BREAK_S`] before, so it ends now.
    pub(super) fn broke(&mut self, at: u64, rate: u32) -> Option<u64> {
        self.broke_at = Some(at);
        self.step_at.filter(|&s| Self::within(s, at, rate))
    }

    /// Whether a step whose first counted stamp is at this rig's index `first` began within
    /// [`OWN_BREAK_S`] after this rig's own stamps moved, or before it: the same jump.
    pub(super) fn just_broke(&self, first: u64, rate: u32) -> bool {
        self.broke_at.is_some_and(|b| Self::within(b, first, rate))
    }

    /// A new stream of the rig.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}
