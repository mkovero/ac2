//! A level-steps run on the Sweep / distortion pane: its curves, cursor values and table.

use super::*;
use crate::distortion::level_steps::{self, StepsLook};

fn row(level: f64, gain: f64, thd: StepLevel, thd_n: StepLevel, clipped: bool) -> LevelStepRow {
    LevelStepRow {
        reference: Dbfs(level),
        measured: Dbfs(level + gain),
        gain: Db(gain),
        thd,
        thd_n,
        clipped,
    }
}

fn db(v: f64) -> StepLevel {
    StepLevel::Db { value: Db(v) }
}

/// Three levels at 1 kHz: a local input whose THD is under its floor at the lowest level and
/// that clips at the top, and another rig's input with no sine at the lowest level.
pub(crate) fn steps() -> TraceData {
    let mut d = data();
    d.meta.kind = TraceKind::LevelSteps;
    d.meta.edit.name = "Run 1".into();
    d.sweep = None;
    let no_sine = LevelStepRow {
        measured: Dbfs(ac2_proto::frame::HARMONIC_DB_MIN),
        gain: Db(ac2_proto::frame::HARMONIC_DB_MIN + 40.0),
        ..row(-40.0, 0.0, StepLevel::CantTell, StepLevel::CantTell, false)
    };
    d.level_steps = Some(Box::new(LevelStepsData {
        info: LevelStepsInfo {
            sample_rate_hz: Hz(48_000.0),
            fft: 65_536,
            band: FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            dwell: Seconds(2.0),
            reference_input: 0,
            planned: 3,
            steps: [-40.0, -20.0, 0.0]
                .map(|l| LevelStep {
                    freq: Hz(999.0),
                    level: Dbfs(l),
                })
                .to_vec(),
        },
        inputs: vec![
            LevelStepsInput {
                input: 1,
                name: "Input 2".into(),
                kind: SweepInputKind::Line,
                remote: false,
                rows: vec![
                    row(
                        -40.0,
                        -6.0,
                        StepLevel::BelowFloor { bound: Db(-80.0) },
                        db(-40.0),
                        false,
                    ),
                    row(-20.0, -6.0, db(-70.0), db(-60.0), false),
                    row(0.0, -6.0, db(-30.0), db(-29.5), true),
                ],
            },
            LevelStepsInput {
                input: 32_769,
                name: "pupu in 5".into(),
                kind: SweepInputKind::Line,
                remote: true,
                rows: vec![
                    no_sine,
                    row(-20.0, -12.0, db(-66.0), db(-60.0), false),
                    row(0.0, -12.5, db(-50.0), db(-49.0), false),
                ],
            },
        ],
    }));
    d
}

fn scene(t: &TraceData, look: StepsLook, cursor: Option<f64>, view: &ViewState) -> DistortionScene {
    let v = SweepView {
        data: t,
        freqs: &[],
        color: Color::WHITE,
        selected: false,
    };
    level_steps::level_steps_scene(
        Some(v),
        look,
        cursor,
        MISSING,
        &status(),
        view,
        &Theme::dark(),
        SIZE,
    )
}

#[test]
fn the_table_reads_as_the_cli_prints_it() {
    let t = steps();
    let tab = level_steps::table(t.level_steps.as_deref().unwrap(), false);
    assert_eq!(
        tab.head,
        "3 of 3 steps at 999 Hz, 2.0 s each, band 20 Hz – 20 kHz"
    );
    let text = tab.text();
    let want = "\
in Input 2 · gain −6.0 dB at every level (within 0.1 dB)
   dBFS  out dBFS      gain         THD       THD+N
  −40.0     −46.0   −6.0 dB     ≤ floor    −40.0 dB
  −20.0     −26.0   −6.0 dB    −70.0 dB    −60.0 dB
    0.0      −6.0   −6.0 dB    −30.0 dB    −29.5 dB  CLIPPED
pupu in 5 · gain −12.0 … −12.5 dB
  bin lock does not apply: input of another rig
   dBFS  out dBFS      gain         THD       THD+N
  −40.0         —         —  can't tell  can't tell  not read: no sine on this input
  −20.0     −32.0  −12.0 dB    −66.0 dB    −60.0 dB
    0.0     −12.5  −12.5 dB    −50.0 dB    −49.0 dB
";
    assert_eq!(text, want);
}

/// An input with no sine at any step reads `gain —`, `—` in its cells and no sine at the
/// cursor; no −400 reaches any text of the pane.
#[test]
fn an_input_with_no_sine_anywhere_reads_no_value() {
    let mut t = steps();
    let d = t.level_steps.as_deref_mut().unwrap();
    for r in &mut d.inputs[1].rows {
        r.measured = Dbfs(ac2_proto::frame::HARMONIC_DB_MIN);
        r.gain = Db(ac2_proto::frame::HARMONIC_DB_MIN - r.reference.0);
        r.thd = StepLevel::CantTell;
        r.thd_n = StepLevel::CantTell;
        r.clipped = false;
    }
    let tab = level_steps::table(d, false);
    assert_eq!(tab.blocks[1].title, "pupu in 5 · gain —");
    assert!(
        tab.blocks[1]
            .rows
            .iter()
            .all(|r| r.cells[1] == "—" && r.cells[2] == "—")
    );
    for look in [StepsLook::Curves, StepsLook::Table] {
        let sc = scene(&t, look, Some(-20.0), &ViewState::default());
        let mut said: Vec<String> = sc
            .scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .map(|l| l.text.clone())
            .collect();
        said.extend(sc.legend.iter().map(|e| e.name.clone()));
        if let Some(c) = &sc.cursor {
            assert_eq!(c.rows[1].1, level_steps::NO_SINE);
            said.extend(c.rows.iter().map(|(n, v)| format!("{n} {v}")));
        }
        assert!(said.iter().all(|s| !s.contains("400")), "{said:#?}");
    }
}

#[test]
fn curves_have_level_on_x_a_legend_per_input_and_hollow_floors() {
    let t = steps();
    let sc = scene(&t, StepsLook::Curves, None, &ViewState::default());
    assert_eq!(sc.x_axis.mapping.scale, crate::axis::Scale::Linear);
    assert!(sc.x_axis.mapping.range.lo <= -40.0 && sc.x_axis.mapping.range.hi >= 0.0);
    let names: Vec<&str> = sc.legend.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["in Input 2", "pupu in 5", "THD", "THD+N"]);
    assert!(sc.note.is_none() && sc.cursor.is_none());
    // The THD under its floor is a ring (a closed polyline of 17 points), the rest points.
    let rings = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|p| p.points.len() == 17)
        .count();
    assert_eq!(rings, 1);
    // The input with no sine at −40 dBFS draws no point there: never a −400 dBFS level.
    let gm = sc.y_fundamental.mapping;
    assert!(gm.range.lo > -100.0);
}

#[test]
fn the_cursor_snaps_to_a_level_and_reads_every_curve_set() {
    let t = steps();
    let sc = scene(&t, StepsLook::Curves, Some(-37.0), &ViewState::default());
    let c = sc.cursor.unwrap();
    assert_eq!(c.freq, "−40.0 dBFS");
    assert_eq!(
        c.rows,
        [
            (
                "in Input 2".to_owned(),
                "gain −6.0 dB · THD < −80.0 dB · THD+N −40.0 dB".to_owned()
            ),
            ("pupu in 5".to_owned(), level_steps::NO_SINE.to_owned()),
        ]
    );
    let mut view = ViewState::default();
    view.distortion.unit = DistortionUnit::Percent;
    let sc = scene(&t, StepsLook::Curves, Some(0.0), &view);
    let c = sc.cursor.unwrap();
    assert_eq!(
        c.rows[0].1,
        "gain −6.0 dB · THD 3.16 % · THD+N 3.35 % · CLIPPED"
    );
}

#[test]
fn the_table_look_draws_its_cells() {
    let t = steps();
    let sc = scene(&t, StepsLook::Table, Some(0.0), &ViewState::default());
    let said: Vec<&str> = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.labels)
        .map(|l| l.text.as_str())
        .collect();
    assert!(said.contains(&"Run 1: 3 of 3 steps at 999 Hz, 2.0 s each, band 20 Hz – 20 kHz"));
    assert!(said.contains(&"CLIPPED") && said.contains(&level_steps::NO_SINE));
    assert!(
        said.iter()
            .any(|s| s.trim() == "bin lock does not apply: input of another rig")
    );
    // No cursor on a table.
    assert!(sc.cursor.is_none());
}

#[test]
fn without_a_run_the_pane_says_how_to_make_one() {
    let sc = level_steps::level_steps_scene(
        None,
        StepsLook::Curves,
        None,
        "Amp: no run yet",
        &status(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(sc.note.as_deref(), Some("Amp: no run yet"));
    assert!(sc.legend.is_empty());
}
