//! The link offset widening itself when remote frames come late (`docs/design/remote-inputs.md`
//! §4): the default is built from figures of a quiet host, and a loaded one hands frames on
//! later than they allow.

use super::Joiner;
use crate::remote::MAX_LINK_OFFSET_S;

impl Joiner {
    /// Frames of rig `r` came up to `late_by` frames after their samples were released: the
    /// offset in force grows so a frame that late is in time.
    ///
    /// The lateness is read against the offset the released blocks were held by. That offset
    /// acts rounded up to one of this rig's hand-offs (a block goes at the first one past
    /// it), so the lateness read is up to a period short of what held the frame back;
    /// `released_link + late_by` plus one period of this rig holds a frame as late as this
    /// one whatever that rounding, and what the new offset rounds up by is the slack for one
    /// later still. A lateness past
    /// what [`MAX_LINK_OFFSET_S`] could hold is not one an offset cures (the source's index
    /// fell behind its map): the dry ring's slip moves the map instead.
    ///
    /// No k moves: a remote sample still lands on the local sample it was captured with, and
    /// the joined blocks keep their indices; only their release waits longer. So nothing is
    /// marked on them. It never shrinks within the stream: a shorter wait gains nothing once
    /// the longer one was needed, and the frames it would make late are lost audio.
    pub(super) fn widen(&mut self, r: usize, late_by: u64) {
        if late_by == 0 {
            return;
        }
        let max = (MAX_LINK_OFFSET_S * self.rate).round() as u64;
        let held = self.released_link + late_by;
        if held > max {
            return;
        }
        let to = (held + u64::from(self.period)).min(max);
        if to <= self.link {
            return;
        }
        self.widened = to;
        self.link = to;
        let rig = &self.rigs[r];
        let who = rig.source.as_ref().map_or_else(
            || rig.rig.to_string(),
            |s| format!("{} ({})", s.name, rig.rig),
        );
        tracing::warn!(
            "link offset widened to {:.1} ms: frames from {who} arrived up to {:.1} ms late",
            to as f64 / self.rate * 1e3,
            late_by as f64 / self.rate * 1e3,
        );
    }
}
