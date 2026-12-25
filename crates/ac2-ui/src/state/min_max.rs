//! Min / max (M): which measurements a pane draws the band of, and the key; and starting a
//! hold over. The daemon keeps the band and the peak hold (`hold/<meas>/<kind>`), one for
//! every app watching the measurement.

use super::*;
use ac2_proto::topic::HoldKind;

/// `what` of a hold started over: answered silently, as the key that asked says its own.
pub(super) const HOLD_CLEARED: &str = "peak hold or min/max started over";

impl AppState {
    /// The live measurements drawn on this rig's panes whose min / max is on: a transfer
    /// pane's, a spectrum pane's while it draws the curve view (not a spectrograph view).
    pub(crate) fn min_max_wanted(&self) -> BTreeSet<MeasId> {
        let mut out = BTreeSet::new();
        for (&id, v) in &self.layout.views {
            if self.ours(v) && v.modes.min_max && min_max_drawn(v) {
                out.extend(self.min_max_curves(id));
            }
        }
        out
    }

    /// The live measurements pane `pane` draws a band behind when its min / max is on: its
    /// own and those it draws as compared.
    pub(crate) fn min_max_curves(&self, pane: PaneId) -> Vec<MeasId> {
        let Some(v) = self.layout.view(pane) else {
            return Vec::new();
        };
        let shown = self.pane_meas(pane);
        self.measurements()
            .into_iter()
            .filter(|m| {
                self.live_on_pane(v.kind, m, shown) || self.live_compared_on(v.kind, m, pane)
            })
            .map(|m| m.id)
            .collect()
    }

    /// M: the focused pane's min / max on or off. On starts a band afresh for each curve
    /// the pane draws. The switch is the pane's, drawn in its curve (magnitude) view alone:
    /// it stays as it is while the pane shows another view, however it was set (M, or a
    /// layout restored in that view), and M there only says where the band is drawn, as a
    /// switch flipped where nothing shows would be one nobody saw change.
    pub(super) fn toggle_min_max(&mut self, out: &mut Vec<Request>) {
        let pane = self.layout.focus;
        let Some(v) = self.layout.view(pane).copied() else {
            return;
        };
        if !min_max_drawn(&v) {
            let state = if v.modes.min_max { "on, " } else { "" };
            self.warn(match v.kind {
                PaneKind::Spectrum => {
                    format!("min/max: {state}the spectrum's curve view only (G steps the view)")
                }
                _ => format!("min/max: {state}the magnitude view only (G steps the view)"),
            });
            return;
        }
        let on = !v.modes.min_max;
        self.modes_mut().min_max = on;
        // A viewer watches the band as it is: starting it over is not its to do.
        if on && !self.view_only() {
            // A curve already kept for another pane starts over too: the band is of the
            // time since it went on, and there is one band per curve.
            for id in self.min_max_curves(pane) {
                self.clear_hold(out, id, HoldKind::MinMax);
            }
        }
        self.toast(if on { "min/max: on" } else { "min/max: off" });
    }

    /// Starts hold `hold` of measurement `meas` over.
    fn clear_hold(&mut self, out: &mut Vec<Request>, meas: MeasId, hold: HoldKind) {
        let args = ac2_proto::MeasHoldClearArgs { meas, hold };
        self.call(out, Command::MeasHoldClear(args), HOLD_CLEARED.to_owned());
    }

    /// Starts over, with the averages of `m`, its peak hold, and the band of every curve
    /// the focused pane draws that a pane shows one of.
    pub(super) fn clear_holds_with(&mut self, out: &mut Vec<Request>, m: &Measurement) {
        if self.rig.peak_of(m).holds() {
            self.clear_hold(out, m.id, HoldKind::Peak);
        }
        let shown = self.min_max_wanted();
        for id in self.min_max_curves(self.layout.focus) {
            if shown.contains(&id) {
                self.clear_hold(out, id, HoldKind::MinMax);
            }
        }
    }
}

/// Whether pane view `v` draws curves a band goes behind.
fn min_max_drawn(v: &View) -> bool {
    match v.kind {
        PaneKind::Transfer => v.modes.transfer == TransferView::Magnitude,
        PaneKind::Spectrum => v.modes.spectrum == SpectrumMode::Spectrum,
        _ => false,
    }
}
