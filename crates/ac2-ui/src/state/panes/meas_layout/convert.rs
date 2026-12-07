//! A pane's view as a layout's pane and back: what goes on the wire for each pane (its
//! content, with whose ids it names, and its modes) and the view a received one gives.

use ac2_proto::model::layout as wire;

use crate::state::*;

/// Whose ids a pane sent names: the rig whose measurement's layout it is (`this`, written
/// `ThisRig`), the pane's own rig, and the names other rigs go by.
pub(in crate::state) struct WireRigs<'a> {
    pub this: RigId,
    pub pane: RigId,
    pub names: &'a BTreeMap<RigId, String>,
}

impl WireRigs<'_> {
    pub(in crate::state) fn of(&self, r: RigId) -> wire::RigRef {
        if r == self.this {
            wire::RigRef::ThisRig
        } else {
            wire::RigRef::Rig {
                id: r,
                name: self.names.get(&r).cloned().unwrap_or_else(|| r.to_string()),
            }
        }
    }

    fn pick(&self, p: &Pick) -> wire::PaneEntry {
        wire::PaneEntry {
            rig: self.of(p.rig.unwrap_or(self.pane)),
            what: p.what,
        }
    }
}

/// What pane view `v` holds, as a layout's content.
pub(in crate::state) fn wire_content(v: &View, refs: &WireRigs) -> wire::PaneContent {
    let rig = refs.of(refs.pane);
    match v.kind {
        PaneKind::Walk => {
            v.walk
                .map_or(wire::PaneContent::Nothing, |walk| wire::PaneContent::Walk {
                    rig,
                    walk,
                })
        }
        PaneKind::Programme => v.meters.map_or(wire::PaneContent::Nothing, |m| m.wire(rig)),
        PaneKind::Spl => v.meas.map_or(wire::PaneContent::Nothing, |meas| {
            wire::PaneContent::Meter { rig, meas }
        }),
        PaneKind::Transfer | PaneKind::Spectrum | PaneKind::Distortion | PaneKind::Dynamics => {
            let entries: Vec<wire::PaneEntry> = v
                .meas
                .map(|meas| Pick::here(wire::EntryRef::Group { meas }))
                .into_iter()
                .chain(v.with.as_slice().iter().copied())
                .map(|p| refs.pick(&p))
                .collect();
            if entries.is_empty() {
                wire::PaneContent::Nothing
            } else {
                wire::PaneContent::Curves { entries }
            }
        }
    }
}

pub(super) fn wire_pane(v: &View, levels: wire::LayoutLevels, refs: &WireRigs) -> wire::LayoutPane {
    let m = &v.modes;
    wire::LayoutPane {
        kind: match v.kind {
            PaneKind::Transfer => wire::PaneKind::Transfer,
            PaneKind::Spectrum => wire::PaneKind::Spectrum,
            PaneKind::Spl => wire::PaneKind::Spl,
            PaneKind::Distortion => wire::PaneKind::Distortion,
            PaneKind::Programme => wire::PaneKind::Programme,
            PaneKind::Walk => wire::PaneKind::Walk,
            PaneKind::Dynamics => wire::PaneKind::Dynamics,
        },
        transfer_view: match m.transfer {
            TransferView::Magnitude => wire::TransferView::Magnitude,
            TransferView::Phase => wire::TransferView::Phase,
            TransferView::Coherence => wire::TransferView::Coherence,
            TransferView::Alignment => wire::TransferView::Alignment,
            TransferView::Ir(IrMode::Linear) => wire::TransferView::IrLinear,
            TransferView::Ir(IrMode::Log) => wire::TransferView::IrLog,
            TransferView::Ir(IrMode::Etc) => wire::TransferView::Etc,
        },
        spectrum_view: match m.spectrum {
            SpectrumMode::Spectrum => wire::SpectrumView::Spectrum,
            SpectrumMode::Spectrograph => wire::SpectrumView::Spectrograph,
            SpectrumMode::Spectrograph3d => wire::SpectrumView::Spectrograph3d,
        },
        spectrum_camera: m.spectrum_camera,
        spl_view: match m.spl {
            SplMode::Meter => wire::SplView::Meter,
            SplMode::Leq => wire::SplView::Leq,
            SplMode::MeterLeq => wire::SplView::MeterLeq,
            SplMode::Bands => wire::SplView::Bands,
        },
        sweep_view: match m.sweep {
            SweepMode::Response => wire::SweepView::Response,
            SweepMode::Ir(IrMode::Linear) => wire::SweepView::IrLinear,
            SweepMode::Ir(IrMode::Log) => wire::SweepView::IrLog,
            SweepMode::Ir(IrMode::Etc) => wire::SweepView::Etc,
            SweepMode::Room => wire::SweepView::Room,
        },
        programme_view: match m.programme {
            ac2_scene::view::ProgrammeMode::Meters => wire::ProgrammeView::Meters,
            ac2_scene::view::ProgrammeMode::Goniometer => wire::ProgrammeView::Goniometer,
        },
        sweep_reference: m.sweep_reference,
        sweep_peaks: m.sweep_peaks,
        min_max: m.min_max,
        chrome: match m.chrome {
            PlotChrome::Full => wire::PlotChrome::Full,
            PlotChrome::NoGrid => wire::PlotChrome::NoGrid,
            PlotChrome::Bare => wire::PlotChrome::TracesOnly,
        },
        dynamics: super::dyn_layout::wire_dynamics(&m.dynamics, refs),
        display: super::display_layout::wire_display(m),
        content: wire_content(v, refs),
        levels,
        plates: super::plates::wire_plates(&v.plates),
    }
}

/// A stored pane as the app holds it, read for rig `this` (the rig whose measurement's
/// layout it is): its own panes (`ThisRig`, or pinned to it by id) are that rig's, a pane
/// pinned to another rig shows that rig's ids.
pub(super) fn ui_view(p: &wire::LayoutPane, this: RigId) -> View {
    let (meas, with, lead_rig) = ui_content(&p.content, this);
    let mut v = View {
        kind: match p.kind {
            wire::PaneKind::Transfer => PaneKind::Transfer,
            wire::PaneKind::Spectrum => PaneKind::Spectrum,
            wire::PaneKind::Spl => PaneKind::Spl,
            wire::PaneKind::Distortion => PaneKind::Distortion,
            wire::PaneKind::Programme => PaneKind::Programme,
            wire::PaneKind::Walk => PaneKind::Walk,
            wire::PaneKind::Dynamics => PaneKind::Dynamics,
        },
        meas,
        with,
        walk: match p.content {
            wire::PaneContent::Walk { walk, .. } => Some(walk),
            _ => None,
        },
        meters: crate::state::Metered::from_wire(&p.content),
        plates: super::plates::ui_plates(&p.plates),
        // The rig whose measurement's layout this is, the one the reducer runs for, is
        // `Active` here; a pane given content while another rig is shown is set on it after
        // the message ([`AppState::set_pane_rigs`]).
        rig: match lead_rig {
            Some(id) if id != this => PaneRig::Rig(id),
            _ => PaneRig::Active,
        },
        modes: PaneModes {
            transfer: match p.transfer_view {
                wire::TransferView::Magnitude => TransferView::Magnitude,
                wire::TransferView::Phase => TransferView::Phase,
                wire::TransferView::Coherence => TransferView::Coherence,
                wire::TransferView::Alignment => TransferView::Alignment,
                wire::TransferView::IrLinear => TransferView::Ir(IrMode::Linear),
                wire::TransferView::IrLog => TransferView::Ir(IrMode::Log),
                wire::TransferView::Etc => TransferView::Ir(IrMode::Etc),
            },
            spectrum: match p.spectrum_view {
                wire::SpectrumView::Spectrum => SpectrumMode::Spectrum,
                wire::SpectrumView::Spectrograph => SpectrumMode::Spectrograph,
                wire::SpectrumView::Spectrograph3d => SpectrumMode::Spectrograph3d,
            },
            spectrum_camera: p.spectrum_camera,
            spl: match p.spl_view {
                wire::SplView::Meter => SplMode::Meter,
                wire::SplView::Leq => SplMode::Leq,
                wire::SplView::MeterLeq => SplMode::MeterLeq,
                wire::SplView::Bands => SplMode::Bands,
            },
            sweep: match p.sweep_view {
                wire::SweepView::Response => SweepMode::Response,
                wire::SweepView::IrLinear => SweepMode::Ir(IrMode::Linear),
                wire::SweepView::IrLog => SweepMode::Ir(IrMode::Log),
                wire::SweepView::Etc => SweepMode::Ir(IrMode::Etc),
                wire::SweepView::Room => SweepMode::Room,
            },
            programme: match p.programme_view {
                wire::ProgrammeView::Meters => ac2_scene::view::ProgrammeMode::Meters,
                wire::ProgrammeView::Goniometer => ac2_scene::view::ProgrammeMode::Goniometer,
            },
            sweep_reference: p.sweep_reference,
            sweep_peaks: p.sweep_peaks,
            dynamics: super::dyn_layout::ui_dynamics(&p.dynamics, this, lead_rig.unwrap_or(this)),
            chrome: match p.chrome {
                wire::PlotChrome::Full => PlotChrome::Full,
                wire::PlotChrome::NoGrid => PlotChrome::NoGrid,
                wire::PlotChrome::TracesOnly => PlotChrome::Bare,
            },
            min_max: p.min_max,
            ..PaneModes::default()
        },
    };
    super::display_layout::set_display(&mut v.modes, &p.display);
    v
}

/// Content `c` read for rig `this`: the lead (a graph pane's leading group, an SPL pane's
/// meter), the entries behind it, and the rig of the lead (`None`: nothing picked). An
/// entry of the lead's rig is the pane's own; another rig's keeps its rig.
pub(in crate::state) fn ui_content(
    c: &wire::PaneContent,
    this: RigId,
) -> (Option<MeasId>, With, Option<RigId>) {
    let id = |r: &wire::RigRef| match r {
        wire::RigRef::ThisRig => this,
        wire::RigRef::Rig { id, .. } => *id,
    };
    match c {
        wire::PaneContent::Nothing => (None, With::default(), None),
        wire::PaneContent::Meter { rig, meas } => (Some(*meas), With::default(), Some(id(rig))),
        wire::PaneContent::Inputs { rig, .. }
        | wire::PaneContent::Pair { rig, .. }
        | wire::PaneContent::Walk { rig, .. } => (None, With::default(), Some(id(rig))),
        wire::PaneContent::Curves { entries } => {
            let Some(first) = entries.first() else {
                return (None, With::default(), None);
            };
            let lead = id(&first.rig);
            let (meas, rest) = match first.what {
                wire::EntryRef::Group { meas } => (Some(meas), &entries[1..]),
                _ => (None, &entries[..]),
            };
            let picks: Vec<Pick> = rest
                .iter()
                .map(|e| Pick {
                    rig: Some(id(&e.rig)).filter(|r| *r != lead),
                    what: e.what,
                })
                .collect();
            (meas, With::of(&picks), Some(lead))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Metered;
    use ac2_scene::view::ProgrammeMode;

    /// A pair's goniometer pane goes out as such and comes back as one.
    #[test]
    fn a_goniometer_pane_round_trips() {
        let mut v = View::of(PaneKind::Programme);
        v.meters = Some(Metered::Pair { left: 2, right: 3 });
        v.modes.programme = ProgrammeMode::Goniometer;
        let names = BTreeMap::new();
        let refs = WireRigs {
            this: RigId(1),
            pane: RigId(1),
            names: &names,
        };
        let p = wire_pane(&v, wire::LayoutLevels::default(), &refs);
        assert_eq!(p.programme_view, wire::ProgrammeView::Goniometer);
        assert_eq!(ui_view(&p, RigId(1)), v);
    }

    /// A pane of curves goes out as its lead group and the entries behind it, another rig's
    /// by id and name, and comes back as the same view.
    #[test]
    fn a_pane_of_curves_round_trips_with_another_rigs_entry() {
        let mut v = View::of(PaneKind::Spectrum);
        v.meas = Some(MeasId(3));
        v.with.push(Pick::here(wire::EntryRef::Trace {
            trace: ac2_proto::units::TraceId(9),
        }));
        v.with.push(Pick {
            rig: Some(RigId(2)),
            what: wire::EntryRef::Live { meas: MeasId(3) },
        });
        let names = BTreeMap::from([(RigId(2), "pupu".to_owned())]);
        let refs = WireRigs {
            this: RigId(1),
            pane: RigId(1),
            names: &names,
        };
        let p = wire_pane(&v, wire::LayoutLevels::default(), &refs);
        let wire::PaneContent::Curves { entries } = &p.content else {
            panic!("curves: {:?}", p.content);
        };
        assert_eq!(entries[0].rig, wire::RigRef::ThisRig);
        assert_eq!(
            entries[2].rig,
            wire::RigRef::Rig {
                id: RigId(2),
                name: "pupu".into()
            }
        );
        assert_eq!(ui_view(&p, RigId(1)), v);
    }

    /// A stored pane led by another rig keeps that rig as its lead when read and written
    /// back, its entries in their order, whether its first entry is a group or a single
    /// curve: the first entry names the lead's rig, and the view writes the lead first.
    #[test]
    fn a_pane_led_by_another_rig_reads_back_to_the_same_entries() {
        let pupu = wire::RigRef::Rig {
            id: RigId(2),
            name: "pupu".into(),
        };
        let names = BTreeMap::from([(RigId(2), "pupu".to_owned())]);
        for first in [
            wire::EntryRef::Group { meas: MeasId(1) },
            wire::EntryRef::Live { meas: MeasId(1) },
        ] {
            let entries = vec![
                wire::PaneEntry {
                    rig: pupu.clone(),
                    what: first,
                },
                wire::PaneEntry {
                    rig: wire::RigRef::ThisRig,
                    what: wire::EntryRef::Group { meas: MeasId(1) },
                },
                wire::PaneEntry {
                    rig: pupu.clone(),
                    what: wire::EntryRef::Group { meas: MeasId(3) },
                },
            ];
            let mut v = View::of(PaneKind::Transfer);
            v.rig = PaneRig::Rig(RigId(2));
            let refs = WireRigs {
                this: RigId(1),
                pane: RigId(2),
                names: &names,
            };
            let mut p = wire_pane(&v, wire::LayoutLevels::default(), &refs);
            p.content = wire::PaneContent::Curves { entries };
            let read = ui_view(&p, RigId(1));
            assert_eq!(read.rig, PaneRig::Rig(RigId(2)), "{first:?}");
            let back = wire_pane(&read, wire::LayoutLevels::default(), &refs);
            assert_eq!(back.content, p.content, "{first:?}");
        }
    }
}
