//! Where a rig's system time not corrected is said beyond the Connection page
//! ([`ac2_scene::system_time`]): this app's reading of each rig held. A rig whose daemon is
//! not answering now (link down, or keepalives stopped with the socket up) has only a
//! stale mirror, so its time is not read at all, as the top bar's figures are not.

use super::*;
use ac2_proto::model::SystemClock;
use ac2_scene::top_bar::Note;
use std::time::Instant;

impl AppState {
    /// Rig `r`'s system time as its daemon states it, while this app is connected to it
    /// and the daemon answers as of `now`.
    pub fn system_time<'a>(&self, r: &'a RigState, now: Instant) -> Option<&'a SystemClock> {
        let answering = matches!(r.conn, ConnState::Connected { .. })
            && r.mirror.as_ref().is_some_and(|m| m.responding(now));
        answering
            .then(|| r.daemon())
            .flatten()
            .map(|s| &s.clocks.system)
    }

    /// Rig `id`'s system time ([`Self::system_time`]).
    pub fn system_time_of(&self, id: RigId, now: Instant) -> Option<&SystemClock> {
        self.find_rig(id).and_then(|r| self.system_time(r, now))
    }

    /// The top bar's note while some rig held reads not corrected; `None` otherwise. A rig
    /// held twice for a moment (before the duplicate is closed) is one rig.
    pub fn system_time_note(&self, now: Instant) -> Option<Note> {
        let mut seen = std::collections::BTreeSet::new();
        // Read first, then one per rig: of two copies only one may be answering, and that
        // one is the rig's reading whichever copy it is.
        let read: Vec<(String, &SystemClock)> = self
            .rigs_in_order()
            .into_iter()
            .filter_map(|r| Some((r.id, self.rig_name(r.id), self.system_time(r, now)?)))
            .filter(|(id, ..)| seen.insert(*id))
            .map(|(_, name, system)| (name, system))
            .collect();
        ac2_scene::system_time::bar_note(read.iter().map(|(n, s)| (n.as_str(), *s)))
    }

    /// A rig's row in the rigs drop-down: [`ac2_scene::chrome::rig_row`], and while its
    /// daemon answers, its system time not corrected after it.
    pub fn rig_row_text(&self, id: RigId, now: Instant) -> String {
        let down = self.find_rig(id).and_then(|r| r.conn.down());
        let row = ac2_scene::chrome::rig_row(&self.rig_name(id), down);
        ac2_scene::system_time::with_note(&row, self.system_time_of(id, now))
    }

    /// The hover of a rig's row in the drop-down: why its system time is not corrected or
    /// not stated; `None` while it is corrected or not read.
    pub fn rig_row_hover(&self, id: RigId, now: Instant) -> Option<String> {
        ac2_scene::system_time::reason(&self.rig_name(id), self.system_time_of(id, now)?)
    }
}
