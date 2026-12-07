//! Where a rig's system time not corrected is said beyond the Connection page
//! ([`ac2_scene::system_time`]): this app's reading of each rig held. A rig the app is not
//! connected to now has only a stale mirror, so its time is not read at all.

use super::*;
use ac2_proto::model::SystemClock;
use ac2_scene::top_bar::Note;

impl AppState {
    /// Rig `r`'s system time as its daemon states it, while this app is connected to it.
    pub fn system_time<'a>(&self, r: &'a RigState) -> Option<&'a SystemClock> {
        match r.conn {
            ConnState::Connected { .. } => r.daemon().map(|s| &s.clocks.system),
            _ => None,
        }
    }

    /// Rig `id`'s system time ([`Self::system_time`]).
    pub fn system_time_of(&self, id: RigId) -> Option<&SystemClock> {
        self.find_rig(id).and_then(|r| self.system_time(r))
    }

    /// The top bar's note while some rig held reads not corrected; `None` otherwise.
    pub fn system_time_note(&self) -> Option<Note> {
        let read: Vec<(String, &SystemClock)> = self
            .rigs_in_order()
            .into_iter()
            .filter_map(|r| Some((self.rig_label(r), self.system_time(r)?)))
            .collect();
        ac2_scene::system_time::bar_note(read.iter().map(|(n, s)| (n.as_str(), *s)))
    }

    /// A rig's row in the rigs drop-down: [`ac2_scene::chrome::rig_row`], and while the
    /// link is up, its system time not corrected after it.
    pub fn rig_row_text(&self, id: RigId) -> String {
        let down = self.find_rig(id).and_then(|r| r.conn.down());
        let row = ac2_scene::chrome::rig_row(&self.rig_name(id), down);
        ac2_scene::system_time::with_note(&row, self.system_time_of(id))
    }

    /// The hover of a rig's row in the drop-down: why its system time is not corrected or
    /// not stated; `None` while it is corrected or not read.
    pub fn rig_row_hover(&self, id: RigId) -> Option<String> {
        ac2_scene::system_time::reason(&self.rig_name(id), self.system_time_of(id)?)
    }
}
