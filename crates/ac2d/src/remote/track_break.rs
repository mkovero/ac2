//! A declared move of either rig's capture stamps against its frame count, against a step of
//! the relation's stamps seen at about the same time.
//!
//! A remote capture is placed on this rig's index through both rigs' stamps: the remote rig's
//! stamp of it, and this rig's own stamps that map system time onto this rig's index. When
//! either rig's stamps move against its count (frames lost with no gap in the index, a change
//! of the capture path's delay), the relation's stamps jump by the move. The moving stream's
//! own watch declares it at its third second beyond its bound; the relation's step rule trips
//! at its third stamp beyond its own. Either can come first. The jump is already told by the
//! stream it belongs to, and that break resets the relation's phase: a step's hold, there to
//! keep a ramp through the stamp lines from being taken for rate, adds nothing.

use super::RigTrack;

/// A step and a declared move this close together, s of this rig's audio, are one event: the
/// stream declares the move at its third second, the step rule at its third stamp, a second
/// apart at most when both see the same jump, and a second's mean of stamps can hold the jump
/// half way. A remote rig's declaration arrives a network latency later, well inside it.
pub(super) const MOVE_BREAK_S: f64 = 5.0;

impl RigTrack {
    /// This rig's own stream broke at its index `at`: its stamps moved against its frame
    /// count, and every placed capture with them. The phase re-acquires; a step hold that
    /// began just before ends now, the jump told by the stream, and a step found just after
    /// is not declared.
    pub(crate) fn own_stamps_moved(&mut self, at: u64) {
        self.stamps_moved(at, Mover::Own);
    }

    /// The remote rig declared a move of its stamps, which came here when this rig's index
    /// was `at`: the relation's stamps jump with it, as with [`Self::own_stamps_moved`].
    pub(crate) fn remote_stamps_moved(&mut self, at: u64) {
        self.stamps_moved(at, Mover::Remote);
    }

    fn stamps_moved(&mut self, at: u64, who: Mover) {
        match self.moves.broke(at, who, self.rate) {
            Some(from) if self.started && self.step_hold.is_some() => {
                let held = at.saturating_sub(from) as f64 / f64::from(self.rate);
                let why = format!(
                    "; {} broke: its stamps moved against its frame count",
                    who.stream(&self.who)
                );
                self.end_hold(at, held, &why);
            }
            _ => self.reset_phase(at),
        }
    }

    /// Whose declared move was told here last, and at this rig's index.
    #[cfg(test)]
    pub(crate) fn last_move(&self) -> Option<(u64, Mover)> {
        self.moves.broke_at
    }
}

/// Whose stamps moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mover {
    /// This rig's own stream.
    Own,
    /// The remote rig's stream of the relation.
    Remote,
}

impl Mover {
    /// The stream that broke, in a line about the relation with `who`.
    pub(super) fn stream(self, who: &str) -> String {
        match self {
            Self::Own => "this rig's own stream".to_owned(),
            Self::Remote => format!("{who}'s stream"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct StampMoves {
    /// This rig's index when the last move of either rig's stamps was told here, and whose.
    broke_at: Option<(u64, Mover)>,
    /// This rig's index when the step hold in force began.
    step_at: Option<u64>,
}

impl StampMoves {
    fn within(from: u64, latest: u64, rate: u32) -> bool {
        latest.saturating_sub(from) as f64 <= MOVE_BREAK_S * f64::from(rate)
    }

    /// A step hold began at `latest`.
    pub(super) fn stepped(&mut self, latest: u64) {
        self.step_at = Some(latest);
    }

    /// The step hold ended.
    pub(super) fn hold_ended(&mut self) {
        self.step_at = None;
    }

    /// `who`'s stamps moved, told here at this rig's index `at`: where the step hold in force
    /// began, if it began within [`MOVE_BREAK_S`] before, so it ends now.
    pub(super) fn broke(&mut self, at: u64, who: Mover, rate: u32) -> Option<u64> {
        self.broke_at = Some((at, who));
        self.step_at.filter(|&s| Self::within(s, at, rate))
    }

    /// Whose stamps moved within [`MOVE_BREAK_S`] before a step whose first counted stamp is
    /// at this rig's index `first`, or after it: the same jump.
    pub(super) fn just_broke(&self, first: u64, rate: u32) -> Option<Mover> {
        self.broke_at
            .filter(|&(b, _)| Self::within(b, first, rate))
            .map(|(_, who)| who)
    }

    /// A new stream of the rig.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}
