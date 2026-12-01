//! The frequency axis kept with a measurement's panes: every frequency pane of its layout
//! (transfer, spectrum, distortion) carries the app's one range, so a row brings back the zoom
//! its panes were left on and another app showing them follows it.

use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;
use ac2_scene::view::FreqRange;

use crate::state::*;

/// A pane of `kind` draws on the app's frequency axis.
pub(in crate::state) fn on_freq_axis(kind: wire::PaneKind) -> bool {
    matches!(
        kind,
        wire::PaneKind::Transfer | wire::PaneKind::Spectrum | wire::PaneKind::Distortion
    )
}

impl AppState {
    /// `msg` is a key that zooms or pans the axes: held, it repeats many a second, a
    /// gesture like the wheel's. On the 3D spectrograph the same keys move the camera, a
    /// step at a time, stored at once.
    pub(in crate::state) fn zoom_key(&self, msg: &Msg, keymap: &crate::keys::Keymap) -> bool {
        let Msg::Key(c) = msg else {
            return false;
        };
        self.overlay == Overlay::None
            && self.scope() != crate::keys::Scope::Spectrograph3d
            && matches!(
                self.key_command(keymap, *c),
                Some(
                    CommandId::ZoomIn
                        | CommandId::ZoomOut
                        | CommandId::PanLeft
                        | CommandId::PanRight
                )
            )
    }

    /// The frequency axis a frequency pane is stored with: the operator's range (never a
    /// rig's cut of it, which a faster rig would then not show whole), `None` while it is the
    /// home range, so a rate change moves it with home.
    pub(in crate::state) fn stored_freq(&self) -> Option<wire::AxisSpan> {
        let r = self.chosen_freq();
        (r != self.freq_home()).then_some(wire::AxisSpan { lo: r.lo, hi: r.hi })
    }

    /// The frequency axis of stored layout `l` on screen: the range of its first frequency
    /// pane (they all carry the one range), home when it has none, cut at the rig's Nyquist
    /// frequency for display only. A layout with no frequency pane leaves the axis as it is.
    pub(in crate::state) fn show_freq_of(&mut self, l: &PaneLayout) {
        let Some(stored) = l
            .panes()
            .into_iter()
            .find(|p| on_freq_axis(p.kind))
            .map(|p| p.display.freq_hz)
        else {
            return;
        };
        let chosen = stored.map_or_else(|| self.freq_home(), |s| FreqRange { lo: s.lo, hi: s.hi });
        let cut = self.freq_shown(chosen);
        self.freq_uncut = (cut != chosen).then_some((cut, chosen));
        if cut != self.nav.target {
            self.nav.set_target(cut);
        }
    }

    /// Range `chosen` as the panes can show it: cut at the shown rig's Nyquist frequency,
    /// and within the 1 Hz … 256 kHz a zoom keeps to (a range stored by another client may
    /// reach past it), home when what is left is narrower than the narrowest zoom.
    pub(in crate::state) fn freq_shown(&self, chosen: FreqRange) -> FreqRange {
        use ac2_scene::view::{FREQ_LIMIT_HI, FREQ_LIMIT_LO, FREQ_MIN_RATIO};
        let cut = match self.open_stream().map(|o| o.sample_rate_hz) {
            Some(rate) => chosen.below(f64::from(rate) / 2.0),
            None => chosen,
        };
        let fit = FreqRange {
            lo: cut.lo.max(FREQ_LIMIT_LO),
            hi: cut.hi.min(FREQ_LIMIT_HI),
        };
        // The ratio's last bit: a narrowest zoom stored and read back.
        if fit.hi / fit.lo >= FREQ_MIN_RATIO * (1.0 - 1e-9) {
            fit
        } else {
            self.freq_home()
        }
    }

    /// `l` as this app would write it: a frequency pane stored on the home range of this
    /// rig's rate written as home (`None`), so a range another client stored at another rate
    /// that is this rate's home compares as the screen.
    pub(in crate::state) fn home_freq_as_none(&self, l: &mut PaneLayout) {
        let home = self.freq_home();
        for p in l.panes_mut() {
            if p.display
                .freq_hz
                .is_some_and(|s| FreqRange { lo: s.lo, hi: s.hi } == home)
            {
                p.display.freq_hz = None;
            }
        }
    }
}
