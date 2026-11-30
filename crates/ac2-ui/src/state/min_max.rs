//! Min / max (M): which measurements a pane keeps the band of, folding their frames into it,
//! and the key. The band itself is the scene's ([`ac2_scene::min_max`]).

use super::*;
use ac2_proto::units::Rev;
use ac2_scene::min_max::MinMax;

/// One measurement's band, with the frame folded in last and the configuration it is of.
#[derive(Clone, Debug)]
pub struct MinMaxFold {
    pub(super) at: Option<FoldedAt>,
    /// The measurement's configuration revision the band is of: a new one changed what its
    /// job computes (input, weighting, resolution, averaging…), so the old extremes are of
    /// another quantity and the band starts over. A delay has its own revision and moves
    /// nothing here: a tracked delay steps it all the time, and the magnitude stands.
    pub(super) rev: Rev,
    /// The coherence threshold a transfer function's magnitude was blanked under when
    /// folded: columns kept under another threshold are not the ones shown now, so a
    /// changed threshold starts the band over. `None` for a spectrum, whose columns are
    /// never blanked.
    pub(super) blank_below: Option<f32>,
    pub band: MinMax,
}

impl RigState {
    /// Folds each newest frame of the measurements in `wanted` into its band: a spectrum's
    /// or an RTA's level, a transfer function's magnitude where it is drawn (`blank_below`:
    /// the coherence threshold under which it is not), as the peak hold takes them.
    pub(super) fn fold_min_max(
        &mut self,
        d: &DataSnapshot,
        wanted: &BTreeSet<MeasId>,
        blank_below: Option<f32>,
    ) {
        use ac2_proto::FrameData;
        let revs: BTreeMap<MeasId, Rev> = self
            .measurements()
            .iter()
            .filter(|m| wanted.contains(&m.id))
            .map(|m| (m.id, m.config_rev))
            .collect();
        self.folded
            .min_max
            .retain(|id, e| revs.get(id).is_some_and(|r| *r == e.rev));
        for tf in d.latest.frames.values() {
            let shown;
            let (meas, level, validity, blank) = match &tf.frame.data {
                FrameData::Spec(f) => (f.meas, &f.level, None, None),
                FrameData::Rta(f) => (f.meas, &f.level, Some(f.validity.as_slice()), None),
                FrameData::Tf(f) if revs.contains_key(&f.meas) => {
                    shown = ac2_scene::trace::shown_magnitude(&f.mag, &f.coh, blank_below);
                    (f.meas, &shown, Some(f.validity.as_slice()), blank_below)
                }
                _ => continue,
            };
            let stamp = &tf.frame.stamp;
            // A frame of an older configuration (still on its way, or a stopped run's last)
            // is not of the quantity the band now holds.
            let Some(&rev) = revs.get(&meas).filter(|r| stamp.config_rev >= **r) else {
                continue;
            };
            let e = self
                .folded
                .min_max
                .entry(meas)
                .or_insert_with(|| MinMaxFold {
                    at: None,
                    rev,
                    blank_below: blank,
                    band: MinMax::default(),
                });
            if e.blank_below != blank {
                // The frame in hand shows other columns now: folded again, it starts the
                // band, where a stopped measurement brings no other frame.
                e.blank_below = blank;
                e.band = MinMax::default();
                e.at = None;
            }
            match FoldedAt::next(e.at, stamp) {
                NextFrame::Seen => continue,
                NextFrame::Newer => {}
                // Another daemon's measurement under this id may be another one.
                NextFrame::Afresh => e.band = MinMax::default(),
            }
            e.band.update(level, validity);
            e.at = Some(FoldedAt::of(stamp));
        }
    }
}

impl AppState {
    /// The bands folded again from the newest frames, as a new coherence threshold needs
    /// at once rather than at the next frame.
    pub(super) fn refold_min_max(&mut self) {
        if let Some(d) = self.rig.data.clone() {
            let f = self.folding();
            self.rig.fold_min_max(&d, &f.min_max, f.blank_below);
        }
    }

    /// The live measurements drawn on this rig's panes whose min / max is on: a transfer
    /// pane's, a spectrum pane's while it draws the curve view (not a spectrograph view).
    pub(super) fn min_max_wanted(&self) -> BTreeSet<MeasId> {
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
    pub(super) fn min_max_curves(&self, pane: PaneId) -> Vec<MeasId> {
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
    pub(super) fn toggle_min_max(&mut self) {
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
        if on {
            // A curve already kept for another pane starts over too: the band is of the
            // time since it went on, and there is one band per curve.
            for id in self.min_max_curves(pane) {
                self.rig.folded.min_max.remove(&id);
            }
        }
        self.toast(if on { "min/max: on" } else { "min/max: off" });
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
