use ac2_proto::model::{
    DynamicsEdgeCurve, DynamicsEnvelope, DynamicsInput, DynamicsStep, DynamicsTable,
};
use ac2_proto::units::{Db, Dbfs, Hz, Seconds};

use super::draw::DynamicsFrame;
use super::*;
use crate::banner::Status;
use crate::primitives::Viewport;
use crate::theme::Theme;
use crate::view::ViewState;

const LEVELS: [f64; 3] = [-20.0, -14.0, -8.0];
const LENGTHS: [f64; 2] = [0.01, 1.0];

fn secs(v: f64) -> DynamicsTime {
    DynamicsTime::Seconds { value: Seconds(v) }
}

/// A run of 3 levels × 2 lengths, inputs 1 and 2 (zero-based), every row from `row`.
fn table(row: impl Fn(usize, &DynamicsStep) -> DynamicsRow) -> DynamicsTable {
    let base = ac2_proto::samples::dynamics_data().table();
    let mut info = base.info.clone();
    info.bursts = LEVELS.iter().map(|l| Dbfs(*l)).collect();
    info.durations = LENGTHS.iter().map(|d| Seconds(*d)).collect();
    info.steps = LEVELS
        .iter()
        .flat_map(|l| {
            LENGTHS.iter().map(|d| DynamicsStep {
                level: Dbfs(*l),
                burst: Seconds(*d),
                rest: Seconds(4.0),
                recovered: true,
            })
        })
        .collect();
    let rows: Vec<DynamicsRow> = info
        .steps
        .iter()
        .enumerate()
        .map(|(k, s)| row(k, s))
        .collect();
    let input = |n: u16, name: &str| DynamicsInput {
        input: n,
        name: name.into(),
        rows: rows.clone(),
        ..base.inputs[0].clone()
    };
    DynamicsTable {
        info,
        inputs: vec![input(1, "VCA L"), input(2, "VCA R")],
    }
}

/// GR rising with the level, release τ 0.1 s, recovery 1 s, no drift.
fn row(_: usize, s: &DynamicsStep) -> DynamicsRow {
    let mut r = ac2_proto::samples::dynamics_data().inputs[0].rows[0].clone();
    r.gr_end = Some(Db(s.level.0 + 26.0));
    r.release_tau = secs(0.1);
    r.recovery_0_5db = secs(1.0);
    r.attack_tau = secs(0.002);
    r.drift = Some(Db(0.0));
    r
}

fn curve<'a>(t: &'a DynamicsTable, trace: u32, input: u16, name: &str) -> DynCurve<'a> {
    DynCurve {
        id: CurveId {
            rig: None,
            trace: TraceId(trace),
            input,
        },
        name: name.into(),
        color: Color::WHITE,
        table: t,
        envelope: None,
    }
}

fn scene(curves: &[DynCurve<'_>], modes: DynamicsModes) -> DynamicsScene {
    let frame = DynamicsFrame {
        curves,
        modes,
        pointer: None,
        missing: "drag a dynamics run here",
    };
    dynamics_scene(
        &frame,
        &Status::default(),
        &ViewState::default(),
        &Theme::dark(),
        Viewport::new(900.0, 500.0),
    )
}

#[test]
fn a_is_the_first_input_and_b_the_same_runs_second() {
    let t = table(row);
    let ids = curve_ids(None, TraceId(1), &t);
    let modes = DynamicsModes::default();
    assert_eq!(resolve(&modes, &ids), (Some(0), Some(1)));
    // One input per trace: B is the next trace's first.
    let other = CurveId {
        trace: TraceId(2),
        ..ids[0]
    };
    let ids = vec![ids[0], other];
    assert_eq!(resolve(&modes, &ids), (Some(0), Some(1)));
    assert_eq!(resolve(&modes, &ids[..1]), (Some(0), None));
    // A curve no longer on the pane falls back; B off is none.
    let gone = DynamicsModes {
        a: Side::Curve(CurveId {
            trace: TraceId(9),
            ..ids[0]
        }),
        b: Side::Off,
        ..modes
    };
    assert_eq!(resolve(&gone, &ids), (Some(0), None));
    // B cycles through none after the last curve; A wraps.
    assert_eq!(cycle(Side::Default, Some(1), &ids, true), Side::Off);
    assert_eq!(cycle(Side::Off, None, &ids, true), Side::Curve(ids[0]));
    assert_eq!(
        cycle(Side::Default, Some(1), &ids, false),
        Side::Curve(ids[0])
    );
}

#[test]
fn programmes_match_rests_differ_or_programmes_differ() {
    let a = table(row);
    let mut b = table(row);
    assert_eq!(programmes(&a.info, &b.info), Match::Same);
    // Within a sample is the same rest.
    b.info.steps[2].rest = Seconds(4.0 + 0.5 / 48_000.0);
    assert_eq!(programmes(&a.info, &b.info), Match::Same);
    b.info.steps[2].rest = Seconds(4.1);
    assert_eq!(programmes(&a.info, &b.info), Match::RestsDiffer);
    let ca = curve(&a, 1, 1, "VCA L · Run 1");
    let cb = curve(&b, 2, 1, "VCA L · Run 2");
    let s = scene(&[ca.clone(), cb], DynamicsModes::default());
    assert_eq!(s.note.as_deref(), Some(RESTS_DIFFER));
    assert_eq!(s.cell_texts[0][1], "0.00 dB");

    b.info.carrier = Hz(2000.0);
    assert_eq!(programmes(&a.info, &b.info), Match::Differ);
    let cb = curve(&b, 2, 1, "VCA L · Run 2");
    let s = scene(&[ca, cb], DynamicsModes::default());
    assert_eq!(s.note.as_deref(), Some(PROGRAMMES_DIFFER));
    // A alone: its own GR, not a difference.
    assert_eq!(s.cell_texts[0][1], "18.0 dB");
    assert!(s.caption.ends_with("programmes differ"), "{}", s.caption);
}

#[test]
fn the_pick_is_values_with_a_default_and_a_tolerance() {
    let t = table(row);
    let p = default_pick(&t.info).expect("a pick");
    assert_eq!((p.level.0, p.burst.0), (-14.0, 1.0));
    assert_eq!(pick_text(p), "−14 dBFS · 1 s");
    assert_eq!(step_of(&t.info, p), Some(3));
    let near = DynamicsStepPick {
        level: Dbfs(-14.4),
        burst: Seconds(1.09),
    };
    assert_eq!(step_of(&t.info, near), Some(3));
    let far = DynamicsStepPick {
        level: Dbfs(-13.4),
        burst: Seconds(1.0),
    };
    assert_eq!(step_of(&t.info, far), None);
    // Z / X step through the grid and stop at its ends.
    let up = step_pick(&t.info, p, 1, -1);
    assert_eq!(pick_text(up), "−8 dBFS · 10 ms");
    assert_eq!(step_pick(&t.info, up, 5, -5), up);
}

#[test]
fn words_never_enter_a_difference_and_tolerances_shade() {
    let period = 1e-3;
    let gr = |v| Value::Num(v, Unit::Db);
    let beyond = |d| matches!(d, Diff::Num(_, _, true));
    assert!(beyond(diff(gr(7.5), gr(7.1), period)));
    assert!(!beyond(diff(gr(7.5), gr(7.3), period)));
    // Times: the larger of 25 % and one period.
    let t = |v| Value::Num(v, Unit::Seconds);
    assert!(!beyond(diff(t(1.0), t(0.8), period)));
    assert!(beyond(diff(t(1.0), t(0.7), period)));
    assert!(!beyond(diff(t(0.002), t(0.0012), period)));
    // THD: 3 dB, and only between numbers above the floor.
    let l = |v| Value::Num(v, Unit::DbRe);
    assert!(!beyond(diff(l(-40.0), l(-42.5), period)));
    assert!(beyond(diff(l(-40.0), l(-43.5), period)));
    let w = Value::Word(BELOW_FLOOR);
    assert_eq!(diff(w, l(-60.0), period), Diff::CantCompare);
    assert_eq!(diff_text(Diff::CantCompare), "can't compare");
    assert_eq!(
        diff_text(Diff::Num(-0.0021, Unit::Seconds, false)),
        "−2.10 ms"
    );
    assert_eq!(diff_text(Diff::Num(0.3, Unit::Db, false)), "+0.30 dB");

    let r = ac2_proto::samples::dynamics_data().inputs[0].rows[0].clone();
    let text = |m| value_text(value(&r, Baseline::Steady, m), m);
    assert_eq!(text(DynamicsMetric::GrEnd), "7.5 dB");
    assert_eq!(text(DynamicsMetric::AttackTau), "1.80 ms");
    assert_eq!(text(DynamicsMetric::Attack2Db), "≤ 1 period");
    assert_eq!(text(DynamicsMetric::Settle05Db), "can't tell");
    assert_eq!(text(DynamicsMetric::Recovery2Db), "no GR");
    assert_eq!(
        text(DynamicsMetric::ThdSettled),
        crate::distortion::below_floor(6.0),
        "as the sweep names it"
    );
    assert_eq!(text(DynamicsMetric::ReleaseTau), "2.75 s");
    assert_eq!(text(DynamicsMetric::Drift), "−0.06 dB");
    // Gain reduction counts gain taken away, the drift gain itself: the name says which.
    assert_eq!(metric_name(DynamicsMetric::Drift), "gain drift");
    assert_eq!(metric_heading(DynamicsMetric::Drift), "gain drift");
}

#[test]
fn a_baseline_moves_beyond_twice_the_tails_residual() {
    // Level −14 dBFS: release τ 0.1 s, recovery 1 s from 12 dB GR: τ_tail = 1 / ln 24
    // ≈ 0.31 s, r ≈ 0.016 dB, moved beyond ≈ 0.13 dB.
    let t = table(|k, s| {
        let mut r = row(k, s);
        r.drift = Some(Db(match k {
            2 => -0.12,
            3 => -0.14,
            _ => 0.0,
        }));
        r
    });
    let b = baselines(&t.info, &t.inputs[0].rows);
    assert_eq!(b[2], Baseline::Steady);
    assert_eq!(b[3], Baseline::Moved(-0.14));
    assert_eq!(baseline_text(b[3]), "baseline gain moved −0.14 dB");
    assert_eq!(flagged(&b), vec![false, false, false, true, true, false]);

    // The release τ alone reads the fast stage: a 5 s tail is in the recovery.
    let slow = table(|k, s| {
        let mut r = row(k, s);
        r.recovery_0_5db = secs(15.0);
        r.drift = Some(Db(-0.3));
        r
    });
    let b = baselines(&slow.info, &slow.inputs[0].rows);
    assert!(b.iter().all(|b| *b == Baseline::Steady), "{b:?}");

    // Under 1 dB GR the recovery term is not used; with no release either, can't tell.
    let none = table(|k, s| {
        let mut r = row(k, s);
        r.gr_end = Some(Db(0.8));
        r.release_tau = DynamicsTime::CantTell;
        r
    });
    let b = baselines(&none.info, &none.inputs[0].rows);
    assert!(b.iter().all(|b| *b == Baseline::CantTell), "{b:?}");
    let mut unrecovered = table(row);
    unrecovered.info.steps[0].recovered = false;
    assert_eq!(
        baselines(&unrecovered.info, &unrecovered.inputs[0].rows)[0],
        Baseline::NotRecovered
    );
}

#[test]
fn steps_show_a_minus_b_and_flagged_steps_cant_compare() {
    let mut t = table(|k, s| {
        let mut r = row(k, s);
        r.drift = Some(Db(if k == 3 { -0.85 } else { 0.0 }));
        r
    });
    // 6 dB, as [`row`] has it at −20 dBFS, less a half.
    t.inputs[1].rows[1].gr_end = Some(Db(5.5));
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let b = curve(&t, 1, 2, "VCA R · Run 1");
    let s = scene(&[a, b], DynamicsModes::default());
    assert_eq!((s.a, s.b), (Some(0), Some(1)));
    assert_eq!(s.note, None);
    assert_eq!(
        s.caption,
        "VCA L · Run 1 − VCA R · Run 1 · GR end · −14 dBFS · 1 s"
    );
    // Rows from the loudest level; at −20 dBFS · 1 s A is 0.5 dB above B: shaded.
    assert_eq!(s.cell_texts.len(), 3);
    assert_eq!(s.cell_texts[2], vec!["0.00 dB", "+0.50 dB"]);
    let shades = s.scene.layers[1]
        .rects
        .iter()
        .filter(|r| r.color == Theme::dark().unresolved_shade)
        .count();
    assert_eq!(shades, 1);
    // −14 dBFS · 1 s moved; it and the next step (−8 dBFS · 10 ms) can't compare.
    assert_eq!(s.cell_texts[1][1], CANT_COMPARE);
    assert_eq!(s.cell_texts[0][0], CANT_COMPARE);
    assert_eq!(s.cells.len(), 6);
    // The readout: the picked step, A and B, every metric, the baselines.
    assert_eq!(s.readout[0], "−14 dBFS · 1 s · step 4 of 6");
    assert_eq!(s.readout[1], "A VCA L · Run 1");
    assert_eq!(s.readout[2], "B VCA R · Run 1");
    assert_eq!(s.readout.len(), 3 + 14 + 2);
    assert_eq!(s.readout[3], "GR end  12.0 dB · 12.0 dB · Δ can't compare");
    assert_eq!(s.readout[17], "A baseline gain moved −0.85 dB");
}

/// The pick's readout is on the cursor values' plate at the top right, as on every pane;
/// traces only (T) takes it away with the caption: the steps' values are what is left.
#[test]
fn the_readout_sits_top_right_and_follows_t() {
    use crate::view::PlotChrome;
    let t = table(row);
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let b = curve(&t, 1, 2, "VCA R · Run 1");
    let draw = |chrome: PlotChrome| {
        let frame = DynamicsFrame {
            curves: &[a.clone(), b.clone()],
            modes: DynamicsModes::default(),
            pointer: None,
            missing: "drag a dynamics run here",
        };
        let view = ViewState {
            chrome,
            ..ViewState::default()
        };
        dynamics_scene(
            &frame,
            &Status::default(),
            &view,
            &Theme::dark(),
            Viewport::new(900.0, 500.0),
        )
    };
    let full = draw(PlotChrome::Full);
    let r = full.readout_box.expect("readout").rect;
    let grid_right = full.cells.iter().map(|c| c.0.right()).fold(0.0, f32::max);
    assert!(
        (r.right() - (grid_right - crate::legend::INSET)).abs() < 1.0,
        "{r:?}"
    );
    let grid_top = full
        .cells
        .iter()
        .map(|c| c.0.y)
        .fold(f32::INFINITY, f32::min);
    assert!(r.y < grid_top, "at the top: {r:?} above {grid_top}");
    for chrome in [PlotChrome::NoGrid, PlotChrome::Full] {
        assert!(draw(chrome).readout_box.is_some());
    }
    // A tall pane: the grid's cells end well above the plot's bottom, and the plate moves
    // off them rather than cover values.
    let frame = DynamicsFrame {
        curves: &[a.clone(), b.clone()],
        modes: DynamicsModes::default(),
        pointer: None,
        missing: "drag a dynamics run here",
    };
    let tall = dynamics_scene(
        &frame,
        &Status::default(),
        &ViewState::default(),
        &Theme::dark(),
        Viewport::new(900.0, 2400.0),
    );
    let r = tall.readout_box.expect("readout").rect;
    let covered = |c: &crate::primitives::Rect| {
        r.x < c.right() && c.x < r.right() && r.y < c.bottom() && c.y < r.bottom()
    };
    assert!(
        !tall.cells.iter().any(|c| covered(&c.0)),
        "clear of the cells: {r:?}"
    );
    let bare = draw(PlotChrome::Bare);
    assert_eq!(bare.readout_box, None);
    assert!(bare.readout.is_empty() && bare.caption.is_empty());
    assert!(bare.plates().is_empty());
    assert_eq!(bare.cell_texts, full.cell_texts);
    // The steps grid has no legend: its plates are the cursor values and the verdicts.
    let kinds: Vec<_> = full.plates().iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        [
            crate::plate::PlateKind::Readout,
            crate::plate::PlateKind::Verdict
        ]
    );
}

#[test]
fn the_caption_names_the_inputs_first() {
    let t = table(row);
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let frame = DynamicsFrame {
        curves: &[a],
        modes: DynamicsModes::default(),
        pointer: None,
        missing: "drag a dynamics run here",
    };
    let status = Status {
        inputs: "Loop return → VCA out".into(),
        ..Status::default()
    };
    let s = dynamics_scene(
        &frame,
        &status,
        &ViewState::default(),
        &Theme::dark(),
        Viewport::new(900.0, 500.0),
    );
    assert!(
        s.caption.starts_with("Loop return → VCA out · "),
        "{}",
        s.caption
    );
}

#[test]
fn the_table_lists_a_b_and_their_difference_per_step() {
    let t = table(row);
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let b = curve(&t, 1, 2, "VCA R · Run 1");
    let modes = DynamicsModes {
        view: DynamicsView::Table,
        ..DynamicsModes::default()
    };
    let s = scene(&[a, b], modes);
    assert_eq!(s.table.len(), 1 + 6 * 3);
    assert_eq!(s.table[0][2], "GR end");
    assert_eq!(s.table[1][..3], ["−20 dBFS · 10 ms", "A", "6.0 dB"]);
    assert_eq!(s.table[3][..3], ["", "A − B", "0.00 dB"]);
    assert!(s.readout.is_empty());
}

/// `ac2 trace show`'s table of a run reads as the pane's Table of one of its inputs.
#[test]
fn the_printed_step_table_is_the_panes_table() {
    let t = table(row);
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let modes = DynamicsModes {
        view: DynamicsView::Table,
        ..DynamicsModes::default()
    };
    let s = scene(&[a], modes);
    let printed = super::step_table(&t, |i| format!("in {i}"));
    let block = printed
        .blocks
        .iter()
        .find(|b| b.title == "in 1")
        .expect("input 1's block");
    let drop_side = |r: &Vec<String>| -> Vec<String> {
        r.iter()
            .enumerate()
            .filter(|(j, _)| *j != 1)
            .map(|(_, c)| c.clone())
            .collect()
    };
    assert_eq!(drop_side(&s.table[0]), printed.header);
    let pane: Vec<Vec<String>> = s.table[1..].iter().map(drop_side).collect();
    let cli: Vec<Vec<String>> = block.rows.iter().map(|r| r.cells.clone()).collect();
    // The pane draws as many rows as fit; each drawn row is the printed one.
    assert!(!pane.is_empty());
    assert_eq!(pane[..], cli[..pane.len()]);
}

fn envelope(step: u32, gr: f32) -> DynamicsEnvelope {
    let edge = |ts: &[f32]| DynamicsEdgeCurve {
        t: ts.to_vec(),
        gr_db: ts.iter().map(|_| gr).collect(),
        h_db: [
            ts.iter().map(|_| -40.0).collect(),
            ts.iter().map(|_| f32::NAN).collect(),
            ts.iter().map(|_| f32::NAN).collect(),
            ts.iter().map(|_| f32::NAN).collect(),
        ],
    };
    let mut start = edge(&[-0.004, 0.0, 0.0005, 0.1, 0.9]);
    // Blind in the middle: THD is NaN there.
    start.h_db[0][2] = f32::NAN;
    DynamicsEnvelope {
        input: 1,
        step,
        start,
        end: edge(&[0.0005, 0.01, 1.0, 3.0]),
    }
}

#[test]
fn envelopes_share_one_scale_and_thd_has_gaps_where_blind() {
    let t = table(row);
    let (ea, eb) = (envelope(3, 12.0), envelope(3, 4.0));
    let mut a = curve(&t, 1, 1, "VCA L · Run 1");
    let mut b = curve(&t, 1, 2, "VCA R · Run 1");
    a.envelope = Some(&ea);
    let modes = DynamicsModes {
        view: DynamicsView::Envelopes,
        ..DynamicsModes::default()
    };
    let s = scene(&[a.clone(), b.clone()], modes);
    assert_eq!(s.plots.len(), 2);
    assert_eq!(
        s.readout,
        vec!["−14 dBFS · 1 s", "VCA R · Run 1  reading envelopes…"]
    );
    b.envelope = Some(&eb);
    let s = scene(&[a.clone(), b.clone()], modes);
    assert_eq!(s.legend.len(), 2);
    // The legend is a plate like the cursor values, dragged and placed as on every pane.
    let kinds: Vec<_> = s.plates().iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        [
            crate::plate::PlateKind::Legend,
            crate::plate::PlateKind::Readout,
            crate::plate::PlateKind::Verdict
        ]
    );
    // Each curve's verdict as `ac2 dynamics run` prints it, in the curve's colour.
    assert_eq!(s.verdicts.len(), 2);
    assert!(
        s.verdicts[0].starts_with("VCA L · Run 1: "),
        "{:?}",
        s.verdicts
    );
    let lines = &s.scene.layers[1].polylines;
    // Both curves on one scale: the louder is higher (smaller y) in both plots.
    let y = |l: &crate::primitives::Polyline| l.points[1][1];
    assert!(y(&lines[0]) < y(&lines[2]) && y(&lines[1]) < y(&lines[3]));
    assert_eq!(thd_db([-40.0, f32::NAN, f32::NAN, f32::NAN]), -40.0);
    assert!(thd_db([f32::NAN; 4]).is_nan());
    let thd = scene(&[a, b], DynamicsModes { thd: true, ..modes });
    let onset = &thd.scene.layers[1].polylines[0];
    assert!(onset.points[2][1].is_nan(), "a gap, never a zero");
    assert!(onset.points[1][1].is_finite());
    assert!(thd.caption.starts_with("THD envelopes"));
}

#[test]
fn release_draws_bounds_hollow_and_every_level_on_a_ramp() {
    let t = table(|k, s| {
        let mut r = row(k, s);
        if k == 0 {
            r.release_tau = DynamicsTime::WithinPeriod;
        }
        r
    });
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let modes = DynamicsModes {
        view: DynamicsView::Release,
        step: Some(DynamicsStepPick {
            level: Dbfs(-20.0),
            burst: Seconds(0.01),
        }),
        ..DynamicsModes::default()
    };
    let s = scene(std::slice::from_ref(&a), modes);
    assert_eq!(
        s.readout[1],
        "VCA L · Run 1  τ ≤ 1 period · recovery 1.00 s"
    );
    // One hollow ring for the bound (17 points round).
    let rings = s.scene.layers[1]
        .polylines
        .iter()
        .filter(|l| l.points.len() == 17)
        .count();
    assert_eq!(rings, 1);
    let all = scene(
        std::slice::from_ref(&a),
        DynamicsModes {
            all_levels: true,
            ..modes
        },
    );
    let names: Vec<&str> = all.legend.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["−20 dBFS", "−14 dBFS", "−8 dBFS"]);
    assert_ne!(all.legend[0].color, all.legend[2].color);
}

/// A step played without gain reduction has no release: the readout says that, and "no such
/// step" only of a run that has none there.
#[test]
fn release_says_no_gain_reduction_of_a_step_that_had_none() {
    let flat = table(|k, s| {
        let mut r = row(k, s);
        r.release_tau = DynamicsTime::NoGainReduction;
        r.recovery_0_5db = DynamicsTime::NoGainReduction;
        r
    });
    let mut other = table(row);
    other.info.steps.retain(|s| s.level.0 > -15.0);
    for i in &mut other.inputs {
        i.rows.drain(..2);
    }
    let curves = [
        curve(&flat, 1, 1, "VCA L · Run 1"),
        curve(&other, 2, 1, "VCA L · Run 2"),
    ];
    let modes = DynamicsModes {
        view: DynamicsView::Release,
        step: Some(DynamicsStepPick {
            level: Dbfs(-20.0),
            burst: Seconds(0.01),
        }),
        ..DynamicsModes::default()
    };
    assert_eq!(
        scene(&curves, modes).readout[1..],
        [
            "VCA L · Run 1  τ no GR · recovery no GR",
            "VCA L · Run 2  τ no such step · recovery no such step"
        ]
    );
}

/// At its automatic place the verdicts' plate covers no number of the Table or the Steps grid,
/// however little room they leave; a pane too small for both keeps the numbers. Dragged, it
/// lies where it was dropped and the numbers keep the whole plot.
#[test]
fn the_verdicts_never_cover_a_number_at_their_own_place() {
    let t = table(row);
    let curves = [
        curve(&t, 1, 1, "VCA L · Run 1"),
        curve(&t, 1, 2, "VCA R · Run 1"),
    ];
    let at = |view: DynamicsView, h: f32, v: &ViewState| {
        let frame = DynamicsFrame {
            curves: &curves,
            modes: DynamicsModes {
                view,
                ..DynamicsModes::default()
            },
            pointer: None,
            missing: "",
        };
        dynamics_scene(
            &frame,
            &Status::default(),
            v,
            &Theme::dark(),
            Viewport::new(1400.0, h),
        )
    };
    let auto = ViewState::default();
    let half = Theme::dark().small_font_size / 2.0;
    // Every number of the two views is a label of the data layer.
    let covers = |s: &DynamicsScene, r: crate::primitives::Rect| {
        s.scene.layers[1]
            .labels
            .iter()
            .any(|l| l.pos[1] + half > r.y && l.pos[1] - half < r.bottom() && l.pos[0] > r.x)
    };
    for view in [DynamicsView::Table, DynamicsView::Steps] {
        for h in [110.0, 160.0, 220.0, 300.0, 380.0, 460.0, 700.0] {
            let s = at(view, h, &auto);
            assert!(!s.scene.layers[1].labels.is_empty(), "{view:?} {h}");
            match s.verdicts_box {
                Some(b) => {
                    assert_eq!(b.kind, crate::plate::PlateKind::Verdict);
                    assert!(!covers(&s, b.rect), "{view:?} {h}: {:?}", b.rect);
                }
                None => assert!(h < 220.0 && s.verdicts.is_empty(), "{view:?} {h}"),
            }
        }
    }
    let mut dragged = auto;
    dragged.plates.harmonics.move_to(0.0, 1.0);
    let s = at(DynamicsView::Table, 300.0, &dragged);
    let b = s.verdicts_box.expect("dragged").rect;
    assert!(covers(&s, b), "the whole plot is the table's");
}

#[test]
fn an_empty_pane_says_what_to_do() {
    let s = scene(&[], DynamicsModes::default());
    assert_eq!(s.note.as_deref(), Some("drag a dynamics run here"));
    assert!(s.cells.is_empty());
}

/// On the stage at traces only the steps take the pane: no caption's band, only the fault's
/// banner.
#[test]
fn traces_only_on_the_stage_keeps_the_steps_numbers_alone() {
    use crate::view::PlotChrome;
    let t = table(row);
    let a = curve(&t, 1, 1, "VCA L · Run 1");
    let frame = DynamicsFrame {
        curves: &[a],
        modes: DynamicsModes::default(),
        pointer: None,
        missing: "drag a dynamics run here",
    };
    let view = ViewState {
        chrome: PlotChrome::Bare,
        stage: true,
        ..ViewState::default()
    };
    let size = Viewport::new(900.0, 500.0);
    let s = dynamics_scene(
        &frame,
        &crate::naked_tests::fault_and_notice(),
        &view,
        &Theme::dark(),
        size,
    );
    let drawn = crate::naked_tests::words(&s.scene, &[]);
    assert!(
        drawn.iter().all(|w| w.chars().all(|c| !c.is_alphabetic())),
        "{drawn:?}"
    );
    assert!(s.caption.is_empty() && s.plates().is_empty());
    assert!(!s.cell_texts.is_empty());
    // Nearer the pane's edge than in a window: the margins' room is the steps'.
    let window = dynamics_scene(
        &frame,
        &crate::naked_tests::fault_and_notice(),
        &ViewState {
            stage: false,
            ..view
        },
        &Theme::dark(),
        size,
    );
    let left = |s: &DynamicsScene| s.cells.iter().map(|c| c.0.x).fold(f32::INFINITY, f32::min);
    assert!(left(&s) < left(&window), "{} {}", left(&s), left(&window));
}

/// Two runs (A and B), both with envelopes, in `view` under the pointer, with every banner
/// up; `None`: no run, the pane says what to do ([`crate::naked_tests::cases`]).
pub(crate) fn naked_case(stage: bool, view: Option<DynamicsView>) -> crate::primitives::Scene {
    let t = table(row);
    let (ea, eb) = (envelope(3, 12.0), envelope(3, 4.0));
    let mut a = curve(&t, 1, 1, "VCA L · Run 1");
    let mut b = curve(&t, 1, 2, "VCA R · Run 1");
    b.color = Color::rgb(0.9, 0.4, 0.2);
    a.envelope = Some(&ea);
    b.envelope = Some(&eb);
    let curves = [a, b];
    let frame = DynamicsFrame {
        curves: if view.is_some() { &curves } else { &[] },
        modes: DynamicsModes {
            view: view.unwrap_or(DynamicsView::Steps),
            ..DynamicsModes::default()
        },
        pointer: Some([300.0, 200.0]),
        missing: "drag a dynamics run here",
    };
    let v = ViewState {
        chrome: crate::view::PlotChrome::Bare,
        stage,
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = dynamics_scene(
        &frame,
        &crate::naked_tests::everything_on(),
        &v,
        &Theme::dark(),
        Viewport::new(900.0, 500.0),
    );
    s.scene
}

/// One input's rows of a run of [`LEVELS`] × [`LENGTHS`]: GR at the levels `gr` reads, else none.
fn verdict_of(gr: impl Fn(f64) -> Option<DynamicsRow>) -> String {
    let t = table(|_, s| {
        gr(s.level.0).unwrap_or_else(|| {
            let mut r = row(0, s);
            r.gr_end = Some(Db(0.0));
            r.gr_settled = Some(Db(0.0));
            r.attack_tau = DynamicsTime::NoGainReduction;
            r
        })
    });
    verdict(&t.inputs[0].rows, &t.info.steps)
}

fn with_gr(level: f64, settled: Option<f64>) -> DynamicsRow {
    let mut r = row(0, &ac2_proto::samples::dynamics_data().info.steps[0]);
    r.attack_tau = secs(0.002);
    r.gr_end = Some(Db(level + 20.0));
    r.gr_settled = settled.map(Db);
    r
}

/// A silent input's row, as the daemon sends it.
fn silent(mut r: DynamicsRow) -> DynamicsRow {
    (r.gr_end, r.gr_settled, r.drift) = (None, None, None);
    r.attack_tau = DynamicsTime::CantTell;
    r.release_tau = DynamicsTime::CantTell;
    r.recovery_0_5db = DynamicsTime::CantTell;
    r
}

#[test]
fn an_input_without_signal_has_no_gain_reduction_and_no_drift() {
    let r = silent(row(0, &ac2_proto::samples::dynamics_data().info.steps[0]));
    for m in [DynamicsMetric::GrEnd, DynamicsMetric::Drift] {
        assert_eq!(value_text(value(&r, Baseline::CantTell, m), m), "no signal");
    }
    // Every step, or the loudest level's only.
    assert_eq!(
        verdict_of(|l| Some(silent(with_gr(l, None)))),
        "no signal at any level"
    );
    let v = verdict_of(|l| {
        Some(match l {
            -8.0 => silent(with_gr(l, None)),
            _ => with_gr(l, Some(l + 21.0)),
        })
    });
    assert_eq!(
        v,
        "gain reduction from \u{2212}20.0 dBFS up: 7.0 dB at \u{2212}14.0 dBFS (settled); \
         no signal at \u{2212}8.0 dBFS"
    );
}

/// Where nothing says whether the baseline held, no drift number stands beside it.
#[test]
fn a_baseline_that_cannot_tell_shows_no_drift() {
    let r = row(0, &ac2_proto::samples::dynamics_data().info.steps[0]);
    let text = |b| value_text(value(&r, b, DynamicsMetric::Drift), DynamicsMetric::Drift);
    assert_eq!(text(Baseline::CantTell), "can't tell");
    assert_eq!(text(Baseline::Steady), "0.00 dB");
    assert_eq!(text(Baseline::NotRecovered), "0.00 dB");
}

/// A linear path whose decay outlasts its rests: the burst never builds up, which reads as
/// gain reduction, and the rest ends above the baseline. A gain that has yet to come back
/// from a reduction ends below it, and a gate still open claims no reduction.
#[test]
fn verdict_cannot_tell_a_long_decay_from_gain_reduction() {
    let drifting = |d: f64| {
        verdict_of(|l| {
            let mut r = with_gr(l, Some(l + 21.0));
            r.drift = Some(Db(d));
            Some(r)
        })
    };
    assert_eq!(
        drifting(24.3),
        "can't tell: the gain is up to 24.3 dB above its baseline after a burst"
    );
    for held in [0.5, -6.0] {
        assert!(drifting(held).starts_with("gain reduction"), "{held}");
    }
    let gate = table(|k, s| {
        let mut r = row(k, s);
        r.gr_end = Some(Db(-20.0));
        r.attack_tau = DynamicsTime::NoGainReduction;
        r.drift = Some(Db(20.0));
        r
    });
    assert_eq!(
        verdict(&gate.inputs[0].rows, &gate.info.steps),
        "no gain reduction at any level"
    );
}

/// The same path with rests long enough for its decay: no burst settles and the output is above
/// its baseline from the first period after each. A slow attack whose release is timed, and a
/// limiter within a period, keep their verdict.
#[test]
fn verdict_needs_a_time_to_claim_gain_reduction() {
    let of = |attack, release| {
        verdict_of(|l| {
            let mut r = with_gr(l, None);
            (r.attack_tau, r.attack_2db, r.settle_0_5db) = (attack, attack, attack);
            (r.release_tau, r.recovery_2db, r.recovery_0_5db) = (release, release, release);
            Some(r)
        })
    };
    let (ct, within) = (DynamicsTime::CantTell, DynamicsTime::WithinPeriod);
    assert_eq!(
        of(ct, within),
        "can't tell at \u{2212}20.0, \u{2212}14.0, \u{2212}8.0 dBFS"
    );
    for (attack, release) in [(ct, secs(0.1)), (within, within)] {
        let v = of(attack, release);
        assert!(v.starts_with("gain reduction from"), "{v}");
    }
}

#[test]
fn verdict_says_no_gain_reduction_at_any_level() {
    assert_eq!(verdict_of(|_| None), "no gain reduction at any level");
}

#[test]
fn verdict_names_the_lowest_level_with_gain_reduction_and_the_largest_settled() {
    let v = verdict_of(|l| (l > -20.0).then(|| with_gr(l, Some(l + 21.0))));
    assert_eq!(
        v,
        "gain reduction from \u{2212}14.0 dBFS up: 13.0 dB at \u{2212}8.0 dBFS (settled)"
    );
}

#[test]
fn verdict_lists_levels_that_are_not_a_top_range() {
    let v = verdict_of(|l| (l != -14.0).then(|| with_gr(l, Some(l + 21.0))));
    assert_eq!(
        v,
        "gain reduction at \u{2212}20.0, \u{2212}8.0 dBFS: 13.0 dB at \u{2212}8.0 dBFS (settled)"
    );
}

#[test]
fn verdict_falls_back_to_burst_end_when_nothing_settled() {
    let v = verdict_of(|l| (l == -8.0).then(|| with_gr(l, None)));
    assert_eq!(
        v,
        "gain reduction from \u{2212}8.0 dBFS up: 12.0 dB at \u{2212}8.0 dBFS (at burst end)"
    );
}

#[test]
fn verdict_names_a_level_it_cannot_tell_apart() {
    let blind = |l: f64| {
        let mut r = with_gr(l, Some(5.0));
        r.attack_tau = DynamicsTime::CantTell;
        r.attack_2db = DynamicsTime::CantTell;
        r.settle_0_5db = DynamicsTime::CantTell;
        r.release_tau = DynamicsTime::CantTell;
        r.recovery_2db = DynamicsTime::CantTell;
        r.recovery_0_5db = DynamicsTime::CantTell;
        r
    };
    let v = verdict_of(|l| {
        if l == -8.0 {
            Some(blind(l))
        } else if l == -14.0 {
            Some(with_gr(l, Some(3.0)))
        } else {
            None
        }
    });
    assert_eq!(
        v,
        "gain reduction from \u{2212}14.0 dBFS up: 3.0 dB at \u{2212}14.0 dBFS (settled); \
         can't tell at \u{2212}8.0 dBFS"
    );
    assert_eq!(
        verdict_of(|l| (l == -8.0).then(|| blind(l))),
        "no gain reduction at \u{2212}20.0, \u{2212}14.0 dBFS; can't tell at \u{2212}8.0 dBFS"
    );
}
