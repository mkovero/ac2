//! A break the tracked rig reported of its own stream, against a step of the stamps seen
//! here at about the same time.
//!
//! A rig whose stamps move against its own frame count (frames lost with no gap in the index,
//! or its host's time stepped) declares a break of its stream once the move has held for a
//! few seconds, and every block it sends after carries the gap. The stamps of those seconds
//! reach this rig first: they can trip the step rule here before the gap arrives, or just
//! after it while the servo re-acquires. Either way the source has said what happened, and
//! the servo re-acquires its phase on the gap: a step's set-aside, there to keep a ramp
//! through the lines from being taken for rate, adds nothing.

/// A step and a reported break this close together, s of this rig's audio, are one event:
/// the source declares a move at its third second beyond its bound, and the link adds its
/// latency.
pub(super) const SOURCE_BREAK_S: f64 = 5.0;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SourceBreak {
    /// This rig's index when the tracked rig's last gap arrived.
    gap_at: Option<u64>,
    /// This rig's index when the step hold in force began.
    step_at: Option<u64>,
}

impl SourceBreak {
    fn within(from: u64, latest: u64, rate: u32) -> bool {
        latest.saturating_sub(from) as f64 <= SOURCE_BREAK_S * f64::from(rate)
    }

    /// A step hold began at `latest`.
    pub(super) fn stepped(&mut self, latest: u64) {
        self.step_at = Some(latest);
    }

    /// The step hold ended.
    pub(super) fn hold_ended(&mut self) {
        self.step_at = None;
    }

    /// The tracked rig's gap arrived at `latest`: where the step hold in force began, if it
    /// began within [`SOURCE_BREAK_S`] before, so it ends now.
    pub(super) fn gap(&mut self, latest: u64, rate: u32) -> Option<u64> {
        self.gap_at = Some(latest);
        self.step_at.filter(|&s| Self::within(s, latest, rate))
    }

    /// Whether a step whose first counted stamp is at this rig's index `first` began within
    /// [`SOURCE_BREAK_S`] after the tracked rig's gap: the same break.
    pub(super) fn just_broke(&self, first: u64, rate: u32) -> bool {
        self.gap_at.is_some_and(|g| Self::within(g, first, rate))
    }

    /// A new stream of the rig.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}
