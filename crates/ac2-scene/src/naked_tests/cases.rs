//! Every pane kind and view on the naked stage, with everything that could draw over its
//! picture switched on: the picture alone.

use ac2_proto::model::layout::{
    DynamicsView, PaneKind, ProgrammeView, SpectrumView, SplView, SweepView, TransferView,
};

use super::dump;
use crate::primitives::Scene;
use crate::view::{CoherencePlacement, IrMode, LeqLayout, LeqStyle, ProgrammeMode};

/// One way a pane is drawn: its kind, the view and what it holds.
#[derive(Clone, Copy, Debug)]
enum Case {
    Transfer(TransferView, CoherencePlacement),
    /// The transfer pane's IR without an IR to draw.
    TransferNoIr,
    Spectrum(SpectrumView),
    /// The spectrograph without a measurement.
    SpectrographMissing,
    Spl(SplView, LeqStyle, bool),
    Sweep(SweepView),
    Programme(ProgrammeView, bool),
    Walk,
    Dynamics(Option<DynamicsView>),
    /// The alignment view without an alignment.
    AlignmentEmpty,
}

/// Every case of `kind`: each of its views (and the forms a view takes) in turn. A match
/// over every kind and view, so a new one does not build until it is covered here.
fn cases_of(kind: PaneKind) -> Vec<Case> {
    match kind {
        PaneKind::Transfer => {
            let mut out = Vec::new();
            for v in [
                TransferView::Magnitude,
                TransferView::Phase,
                TransferView::Coherence,
                TransferView::Alignment,
                TransferView::IrLinear,
                TransferView::IrLog,
                TransferView::Etc,
            ] {
                match v {
                    TransferView::Magnitude | TransferView::Phase | TransferView::Coherence => {
                        out.push(Case::Transfer(v, CoherencePlacement::Pane));
                        out.push(Case::Transfer(v, CoherencePlacement::OverlayOnMagnitude));
                    }
                    TransferView::Alignment => {
                        out.push(Case::Transfer(v, CoherencePlacement::Pane));
                        out.push(Case::AlignmentEmpty);
                    }
                    TransferView::IrLinear | TransferView::IrLog | TransferView::Etc => {
                        out.push(Case::Transfer(v, CoherencePlacement::Pane));
                    }
                }
            }
            out.push(Case::TransferNoIr);
            out
        }
        PaneKind::Spectrum => {
            let mut out = Vec::new();
            for v in [
                SpectrumView::Spectrum,
                SpectrumView::Spectrograph,
                SpectrumView::Spectrograph3d,
            ] {
                match v {
                    SpectrumView::Spectrum | SpectrumView::Spectrograph3d => {}
                    SpectrumView::Spectrograph => out.push(Case::SpectrographMissing),
                }
                out.push(Case::Spectrum(v));
            }
            out
        }
        PaneKind::Spl => {
            let mut out = Vec::new();
            for v in [
                SplView::Meter,
                SplView::Leq,
                SplView::MeterLeq,
                SplView::Bands,
            ] {
                match v {
                    SplView::Meter | SplView::Bands => {
                        out.push(Case::Spl(v, LeqStyle::Columns, false))
                    }
                    SplView::Leq | SplView::MeterLeq => {
                        for style in [LeqStyle::Columns, LeqStyle::Tiles] {
                            for history in [false, true] {
                                out.push(Case::Spl(v, style, history));
                            }
                        }
                    }
                }
            }
            out
        }
        PaneKind::Distortion => [
            SweepView::Response,
            SweepView::IrLinear,
            SweepView::IrLog,
            SweepView::Etc,
            SweepView::Room,
        ]
        .into_iter()
        .map(Case::Sweep)
        .collect(),
        PaneKind::Programme => [ProgrammeView::Meters, ProgrammeView::Goniometer]
            .into_iter()
            .flat_map(|v| [Case::Programme(v, false), Case::Programme(v, true)])
            .collect(),
        PaneKind::Walk => vec![Case::Walk],
        PaneKind::Dynamics => [
            None,
            Some(DynamicsView::Steps),
            Some(DynamicsView::Envelopes),
            Some(DynamicsView::Release),
            Some(DynamicsView::Table),
        ]
        .into_iter()
        .map(Case::Dynamics)
        .collect(),
    }
}

const KINDS: [PaneKind; 7] = [
    PaneKind::Transfer,
    PaneKind::Spectrum,
    PaneKind::Spl,
    PaneKind::Distortion,
    PaneKind::Programme,
    PaneKind::Walk,
    PaneKind::Dynamics,
];

fn ir_mode(v: TransferView) -> Option<IrMode> {
    match v {
        TransferView::IrLinear => Some(IrMode::Linear),
        TransferView::IrLog => Some(IrMode::Log),
        TransferView::Etc => Some(IrMode::Etc),
        _ => None,
    }
}

/// `case` drawn at traces only, on the stage (`stage`) or in a window.
fn draw(case: Case, stage: bool) -> Scene {
    match case {
        Case::Transfer(TransferView::Alignment, _) => crate::align::tests::naked_case(stage, true),
        Case::AlignmentEmpty => crate::align::tests::naked_case(stage, false),
        Case::Transfer(v, placement) => match ir_mode(v) {
            Some(mode) => crate::ir::tests::naked_case(stage, Some(mode)),
            None => crate::tf::tests::naked::naked_case(stage, placement),
        },
        Case::TransferNoIr => crate::ir::tests::naked_case(stage, None),
        Case::Spectrum(SpectrumView::Spectrum) => crate::spectrum::tests::naked::naked_case(stage),
        Case::Spectrum(SpectrumView::Spectrograph) => {
            crate::spectrograph::tests::plates::naked_case(stage)
        }
        Case::Spectrum(SpectrumView::Spectrograph3d) => {
            crate::spectrograph_3d::tests::mirror::naked_case(stage)
        }
        Case::SpectrographMissing => crate::spectrograph::tests::plates::naked_missing(stage),
        Case::Spl(SplView::Meter, _, _) => crate::spl::tests::naked_case(stage),
        Case::Spl(SplView::Bands, _, _) => crate::band_leq::tests::naked_case(stage),
        Case::Spl(SplView::Leq, style, history) => {
            crate::leq::tests::strip::naked_case(stage, style, history)
        }
        Case::Spl(SplView::MeterLeq, style, history) => {
            crate::meter_leq::tests::naked_case(stage, LeqLayout { style, history })
        }
        Case::Sweep(SweepView::Response) => {
            crate::distortion::tests::chrome::naked_case(stage, None)
        }
        Case::Sweep(SweepView::IrLinear) => {
            crate::distortion::tests::chrome::naked_case(stage, Some(IrMode::Linear))
        }
        Case::Sweep(SweepView::IrLog) => {
            crate::distortion::tests::chrome::naked_case(stage, Some(IrMode::Log))
        }
        Case::Sweep(SweepView::Etc) => {
            crate::distortion::tests::chrome::naked_case(stage, Some(IrMode::Etc))
        }
        Case::Sweep(SweepView::Room) => crate::room::tests::naked_case(stage),
        Case::Programme(v, missing) => {
            let mode = match v {
                ProgrammeView::Meters => ProgrammeMode::Meters,
                ProgrammeView::Goniometer => ProgrammeMode::Goniometer,
            };
            crate::programme::tests::naked_case(stage, mode, missing)
        }
        Case::Walk => crate::walk::tests::naked_case(stage),
        Case::Dynamics(v) => crate::dynamics::tests::naked_case(stage, v),
    }
}

/// Whether `case` is read as numbers: a meter's value is the measurement itself, so the
/// naked picture keeps it, without its name or unit.
fn reads_numbers(case: Case) -> bool {
    match case {
        Case::Spl(..) => true,
        Case::Programme(_, missing) => !missing,
        Case::Sweep(SweepView::Room) => true,
        Case::Dynamics(Some(DynamicsView::Steps | DynamicsView::Table)) => true,
        Case::Transfer(..)
        | Case::TransferNoIr
        | Case::Spectrum(_)
        | Case::SpectrographMissing
        | Case::Sweep(_)
        | Case::Walk
        | Case::Dynamics(_)
        | Case::AlignmentEmpty => false,
    }
}

/// A reading alone: digits and what writes a number (sign, point, the dash of no value).
fn is_number(t: &str) -> bool {
    !t.is_empty()
        && t.chars()
            .all(|c| c.is_ascii_digit() || "+−-.,—".contains(c))
}

/// Draws `case` with everything that could go over its picture switched on: a fault, a
/// notice and stale values (banners), the cursor and its mark, tracked peaks, a compared
/// curve, the simulation hints. In a window at traces only the picture keeps its place
/// and its scale; on the stage it is drawn naked: the measured data and nothing else.
#[test]
fn the_naked_stage_draws_the_measured_data_alone() {
    let failed: Vec<String> = KINDS
        .into_iter()
        .flat_map(cases_of)
        .filter_map(|case| check(case).err().map(|e| format!("{case:?}: {e}")))
        .collect();
    assert!(
        failed.is_empty(),
        "{} failed\n{}",
        failed.len(),
        failed.join("\n\n")
    );
}

/// [`the_naked_stage_draws_the_measured_data_alone`] for one case: why it is not the data
/// alone, with both scenes.
fn check(case: Case) -> Result<(), String> {
    use super::{Sig, sigs};
    let window = draw(case, false);
    let naked = draw(case, true);
    let why = |what: String| {
        Err(format!(
            "{what}\n-- window\n{}-- naked\n{}",
            dump(&window),
            dump(&naked)
        ))
    };
    // The pane's ground under the data: one fill, nothing else.
    let [ground, data] = &naked.layers[..] else {
        return why("not ground and data".into());
    };
    if sigs(ground).len() != 1 || ground.rects.len() != 1 {
        return why("the ground is more than one fill".into());
    }
    // No grid, axis, tick or banner, and no word: only a meter's numbers.
    if !data.grids.is_empty() {
        return why("a grid".into());
    }
    let window_words: Vec<&str> = window
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|l| l.text.as_str()))
        .collect();
    for l in &data.labels {
        if !(reads_numbers(case) && is_number(&l.text)) {
            return why(format!("a word: {:?}", l.text));
        }
        if !window_words.iter().any(|w| w.starts_with(&l.text)) {
            return why(format!("{:?} is not read in a window", l.text));
        }
    }
    if reads_numbers(case) && data.labels.is_empty() {
        return why("no number".into());
    }
    // Nothing invented: every primitive is one the window draws at traces only.
    let mut pool: Vec<Sig> = window.layers.iter().flat_map(sigs).collect();
    for s in sigs(data)
        .into_iter()
        .filter(|s| !matches!(s, Sig::Label(_)))
    {
        let Some(i) = pool.iter().position(|p| *p == s) else {
            return why(format!("{s:?} is not drawn in a window"));
        };
        pool.swap_remove(i);
    }
    // Nothing of the measurement lost: the window's data (a canvas's second layer of four;
    // the spectrographs stack two canvases) is all drawn naked, and so are the pictures
    // the renderer draws (histories, skylines, their glow) wherever the window has them.
    // The spectrograph's colour bar is its history's scale, read like an axis.
    let picture = |s: &Sig| match s {
        Sig::Heatmap(id, ..) => *id != crate::spectrograph::BAR_ID.0,
        Sig::Skyline(..) | Sig::Glow(_) => true,
        _ => false,
    };
    let mut kept: Vec<Sig> = sigs(data);
    let wanted = window.layers.iter().enumerate().flat_map(|(i, l)| {
        sigs(l).into_iter().filter(move |s| {
            if i % 4 == 1 {
                !matches!(s, Sig::Label(_))
            } else {
                picture(s)
            }
        })
    });
    for s in wanted {
        let Some(i) = kept.iter().position(|k| *k == s) else {
            return why(format!("{s:?} is lost"));
        };
        kept.swap_remove(i);
    }
    Ok(())
}
