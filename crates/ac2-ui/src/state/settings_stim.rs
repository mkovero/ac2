//! The reducer's side of this app's stimulus rows of Settings › Audio I/O: whether the
//! transfers stop with the stimulus, and the default level beside the max level it may
//! reach.

use ac2_scene::stim_rows::StimRow;
use eframe::egui::Key;

use super::{AppState, Overlay};
use crate::keys::Chord;

impl AppState {
    /// A key on a row of this app's stimulus settings (↑/↓/Tab move, handled before).
    pub(super) fn stim_row_key(&mut self, row: StimRow, chord: Chord, swallow: Option<char>) {
        match (row, chord.key) {
            (
                StimRow::StopTransfers,
                Key::ArrowLeft | Key::ArrowRight | Key::Space | Key::Enter,
            ) => self.toggle_stop_transfers(),
            (StimRow::Level, Key::Enter) => self.apply_level_row(),
            _ => self.swallow_text = swallow,
        }
    }

    /// The mouse on a row: focuses it; ‹/› on the transfer row turn it over.
    pub(super) fn stim_row_click(&mut self, row: StimRow, d: i32) {
        if let Overlay::Settings(s) = &mut self.overlay
            && s.signal.app != Some(row)
        {
            s.focus_stim(row);
        }
        if row == StimRow::StopTransfers && d != 0 {
            self.toggle_stop_transfers();
        }
    }

    fn toggle_stop_transfers(&mut self) {
        self.prefs.stop_transfers_with_stimulus = !self.prefs.stop_transfers_with_stimulus;
        self.prefs_dirty = true;
    }

    /// Enter on the level row: the level typed, checked as the bar's field checks it, as what
    /// a new measurement on the rig shown starts from.
    fn apply_level_row(&mut self) {
        let Overlay::Settings(s) = &self.overlay else {
            return;
        };
        let text = s.signal.text.trim().to_owned();
        let r = if !self.connected() {
            Err("not connected".to_owned())
        } else if text.is_empty() {
            Err(ac2_scene::stim_rows::LEVEL_WANTED.to_owned())
        } else {
            ac2_scene::stim_bar::parse_level(&text, self.ceiling()).map(|level| {
                let p = self.stimulus_default();
                self.set_stimulus_default(crate::prefs::StimPrefs { level, ..p });
            })
        };
        if let Overlay::Settings(s) = &mut self.overlay {
            match r {
                Ok(()) => {
                    s.signal.text.clear();
                    s.signal.error = None;
                }
                Err(e) => s.signal.error = Some(e),
            }
        }
    }
}
