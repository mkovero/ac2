//! What the fan-out asks of the joiner beside the blocks it pushes.

use super::Joiner;
use crate::stamp_trace::TripNote;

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

    /// Each tracked rig's step since the last call, for the trace of this rig's block
    /// stamps.
    pub(crate) fn take_trips(&mut self, mut f: impl FnMut(TripNote)) {
        self.rigs
            .iter_mut()
            .filter_map(|r| r.track.take_trip())
            .for_each(&mut f);
    }
}
