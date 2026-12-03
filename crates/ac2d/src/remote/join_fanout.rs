//! What the fan-out asks of the joiner beside the blocks it pushes.

use super::Joiner;
use crate::stamp_trace::TripNote;
use crate::time_base::Widening;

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

    /// This rig's time base moved, its block stamps on the steered clock: every tracked
    /// rig's servo told before the stamps of this wake are placed, since each of them is
    /// placed through this rig's block stamps.
    pub(crate) fn time_base(&mut self, w: &Widening) {
        let latest = self.latest;
        self.rigs
            .iter_mut()
            .for_each(|r| r.track.time_base(w, latest));
    }
}
