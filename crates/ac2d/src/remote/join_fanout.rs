//! What the fan-out asks of the joiner beside the blocks it pushes.

use super::Joiner;

impl Joiner {
    /// Whether a remote input waits for this rig's audio (the fan-out then hands off every
    /// device period).
    pub(crate) fn link_seconds(&self) -> f64 {
        self.link as f64 / self.rate
    }

    /// This rig's stamp-clock map pairs as they now stand.
    pub(crate) fn own_pairs(&mut self, p: crate::capture_clock::PairTally) {
        self.pairs = p;
    }
}
