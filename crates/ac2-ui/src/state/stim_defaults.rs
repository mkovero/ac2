//! The stimulus a new measurement on the rig shown starts from: its signal and level, set in
//! the default rows of Settings › Audio I/O and nowhere else, and its outputs, the S marks
//! there. Choosing one changes no measurement, no generator and nothing armed or playing.

use ac2_proto::units::Dbfs;

use super::{AppState, OwnStimulus};
use crate::prefs::StimPrefs;

impl AppState {
    /// The default signal and level as chosen, for the rig shown.
    pub fn stimulus_default(&self) -> StimPrefs {
        let p = self.prefs.stimulus_defaults.get(&self.rig.id);
        p.copied().unwrap_or_default()
    }

    pub(super) fn set_stimulus_default(&mut self, p: StimPrefs) {
        if self.stimulus_default() != p {
            self.prefs.stimulus_defaults.insert(self.rig.id, p);
            self.prefs_dirty = true;
        }
    }

    /// The default level as a new measurement takes it: never above the max level in force.
    pub(super) fn default_level(&self) -> Dbfs {
        let top = self.ceiling().map_or(0.0, |c| c.0.min(0.0));
        Dbfs(self.stimulus_default().level.0.min(top))
    }

    /// The outputs a new measurement plays on: the ones marked for the open output device,
    /// else the ones its stream was opened to play on, else output 1. One the stream does not
    /// have is left out.
    pub(super) fn default_outputs(&self) -> Vec<u16> {
        let open = self.open_stream();
        let dev = open
            .map(|o| &o.output_device.0)
            .or(self.rig.stim_device.as_ref());
        let marked = dev.and_then(|d| self.prefs.default_outputs_for(self.rig.id, d));
        let opened = open.map(|o| o.config.stimulus_outputs.as_slice());
        let has = |c: &u16| open.is_none_or(|o| *c < o.config.output_channels);
        [marked, opened]
            .into_iter()
            .flatten()
            .map(|v| v.iter().copied().filter(has).collect::<Vec<_>>())
            .find(|v| !v.is_empty())
            .unwrap_or_else(|| vec![0])
    }

    /// The whole of what a new measurement starts from.
    pub(super) fn default_stimulus(&self) -> OwnStimulus {
        let p = StimPrefs {
            level: self.default_level(),
            ..self.stimulus_default()
        };
        OwnStimulus::of(p, self.default_outputs())
    }
}
