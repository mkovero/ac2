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
            let (meas, level, validity) = match &tf.frame.data {
                FrameData::Spec(f) => (f.meas, &f.level, None),
                FrameData::Rta(f) => (f.meas, &f.level, Some(f.validity.as_slice())),
                FrameData::Tf(f) if revs.contains_key(&f.meas) => {
                    shown = ac2_scene::trace::shown_magnitude(&f.mag, &f.coh, blank_below);
                    (f.meas, &shown, Some(f.validity.as_slice()))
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
                    band: MinMax::default(),
                });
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
    /// The live measurements drawn on this rig's panes whose min / max is on: a transfer
    /// pane's, a spectrum pane's while it draws the curve view (not a spectrograph view).
    pub(super) fn min_max_wanted(&self) -> BTreeSet<MeasId> {
        let mut out = BTreeSet::new();
        for (&id, v) in &self.layout.views {
            if !(self.ours(v) && v.modes.min_max && min_max_drawn(v)) {
                continue;
            }
            let shown = self.pane_meas(id);
            for m in self.measurements() {
                if self.live_on_pane(v.kind, m, shown) || self.live_compared_on(v.kind, m, id) {
                    out.insert(m.id);
                }
            }
        }
        out
    }

    /// M: the focused pane's min / max on or off. On starts a band afresh for each curve
    /// the pane draws; a view without such curves keeps it off.
    pub(super) fn toggle_min_max(&mut self) {
        let pane = self.layout.focus;
        let Some(v) = self.layout.view(pane).copied() else {
            return;
        };
        let on = !v.modes.min_max;
        if on && !min_max_drawn(&v) {
            self.warn(match v.kind {
                PaneKind::Spectrum => "min/max: the spectrum's curve view only (G steps the view)",
                _ => "min/max: the magnitude view only (G steps the view)",
            });
            return;
        }
        self.modes_mut().min_max = on;
        if on {
            // A curve already kept for another pane starts over too: the band is of the
            // time since it went on, and there is one band per curve.
            let shown = self.pane_meas(pane);
            let drawn: Vec<MeasId> = self
                .measurements()
                .into_iter()
                .filter(|m| {
                    self.live_on_pane(v.kind, m, shown) || self.live_compared_on(v.kind, m, pane)
                })
                .map(|m| m.id)
                .collect();
            for id in drawn {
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
