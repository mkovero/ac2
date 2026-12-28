//! What a dynamics run says about two devices whose gain at every level is stated: one that
//! takes gain away the louder it gets, with the distortion that makes, and a plain cable.

use super::harness::R;
use super::truth_rig::{Rig, cable, now, number, peak_of};
use ac2_proto::model::{DynamicsConfig, DynamicsOnset, MeasKind};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::dynamics::{DynamicsScene, DynamicsView};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{PaneId, StimPhase};
use std::time::Duration;

/// `y = x − 2·x³` before the gain of a half: a level-dependent gain that follows at once.
const C3: f64 = -2.0;
/// Half a digit of 0.1 dB, and as much for the measurement.
const TOLERANCE_DB: f64 = 0.1;

/// The gain, as a ratio, of the cubic for a sine of peak `a`: x³ gives three quarters of
/// its peak back at the fundamental.
fn gain(a: f64) -> f64 {
    1.0 + 0.75 * C3 * a * a
}

fn scene(rig: &Rig, pane: PaneId) -> DynamicsScene {
    let size = Viewport::new(1600.0, 900.0);
    ac2_ui::scenes::dynamics(&rig.d.st, pane, &rig.d.keys, &Theme::dark(), size, now())
}

/// The pane once `ready`: a stored run's data arrives after its name.
fn drawn(rig: &mut Rig, pane: PaneId, ready: impl Fn(&DynamicsScene) -> bool) -> R<DynamicsScene> {
    for _ in 0..100 {
        let s = scene(rig, pane);
        if ready(&s) {
            return Ok(s);
        }
        rig.wait(Duration::from_millis(100));
    }
    Err("the run is not drawn".into())
}

#[track_caller]
fn reads(what: &str, text: &str, want: f64) {
    assert!(
        number(text).is_some_and(|v| (v - want).abs() <= TOLERANCE_DB) && text.ends_with(" dB"),
        "{what} reads {text}, it is {want:.2} dB"
    );
}

#[test]
fn slow_a_dynamics_run_reads_the_gain_each_level_loses() -> R {
    const PILOT: f64 = -46.0;
    let bursts = [-16.0, -10.0];
    let durations = [0.1, 0.3];
    let mut device = cable(1, 0.5);
    device.nonlinearity = vec![0.0, C3];
    device.noise_rms = 1e-5;
    let mut plain = cable(2, 0.5);
    plain.noise_rms = 1e-5;
    // The loop the edges are read from has an interface's noise too.
    let mut reference = cable(0, 1.0);
    reference.noise_rms = 1e-5;
    let mut rig = Rig::new(3, vec![reference, device, plain], 0.0)?;
    let config = DynamicsConfig {
        reference_input: 0,
        measurement_inputs: vec![1, 2],
        outputs: vec![0],
        carrier: Hz(1000.0),
        onset: DynamicsOnset::Zero,
        pilot: Dbfs(PILOT),
        bursts: bursts.map(Dbfs).to_vec(),
        durations: durations.map(Seconds).to_vec(),
        rest_max: Seconds(2.0),
    };
    let id = rig.measure("Device", MeasKind::Dynamics { config }, false)?;
    let pane = rig.show(id);
    rig.d.key("Space");
    rig.d
        .until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    rig.d.key("Enter");
    rig.d.until("the run stored and selected", |s| {
        s.rig.selected_trace.is_some() && s.rig.dynamics_run.run.is_none()
    })?;
    // The gain reduction and THD of the device at a burst's level, dB. The reduction is from
    // the gain at the pilot, which the cubic leaves alone to 0.0003 dB.
    let reduction = |l: f64| 20.0 * (gain(peak_of(PILOT)) / gain(peak_of(l))).log10();
    let thd = |l: f64| {
        let a = peak_of(l);
        20.0 * (C3.abs() * a * a / 4.0 / gain(a)).log10()
    };

    // Steps: device less cable in each cell, the loudest level on top.
    let s = drawn(&mut rig, pane, |s| !s.cell_texts.is_empty())?;
    assert_eq!(
        s.caption,
        "Input 2 · Run 1 − Input 3 · Run 1 · GR end · −16 dBFS · 300 ms"
    );
    assert_eq!(s.cell_texts.len(), bursts.len());
    for (row, l) in s.cell_texts.iter().zip(bursts.iter().rev()) {
        assert_eq!(row.len(), durations.len());
        for text in row {
            reads(&format!("the cell at {l}"), text, reduction(*l));
        }
    }
    // The verdicts: a reduction under 1 dB is none.
    let [device, plain] = s.verdicts.as_slice() else {
        return Err(format!("two verdicts: {:?}", s.verdicts).into());
    };
    let said = device
        .strip_prefix("Input 2 · Run 1: gain reduction from −10.0 dBFS up: ")
        .and_then(|t| t.strip_suffix(" at −10.0 dBFS (settled)"))
        .ok_or_else(|| device.clone())?;
    reads("the verdict", said, reduction(-10.0));
    assert_eq!(plain, "Input 3 · Run 1: no gain reduction at any level");

    // Envelopes: between 10 and 100 ms into the burst each curve lies at the level's
    // reduction on the axis its labels make.
    rig.d.key("G");
    assert_eq!(
        rig.d.st.layout.focused().modes.dynamics.view,
        DynamicsView::Envelopes
    );
    let s = drawn(&mut rig, pane, |s| {
        s.scene.layers.iter().any(|l| l.polylines.len() >= 4)
    })?;
    let onset = s.plots[0];
    let labelled = |text: &str| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .find(|l| l.text == text && l.pos[1] <= onset.bottom() + 10.0)
            .map(|l| l.pos)
            .ok_or_else(|| format!("no {text} on the axis"))
    };
    let (zero, one) = (labelled("0.0")?[1], labelled("1.0")?[1]);
    let (from, to) = (labelled("10 ms")?[0], labelled("100 ms")?[0]);
    let [a, b] = s.legend.as_slice() else {
        return Err(format!("two curves: {:?}", s.legend).into());
    };
    for (entry, want) in [(a, reduction(-16.0)), (b, 0.0)] {
        let mut read = 0;
        for p in s
            .scene
            .layers
            .iter()
            .flat_map(|l| &l.polylines)
            .filter(|p| p.stroke.color == entry.color)
            .flat_map(|p| &p.points)
            .filter(|p| p[0] > from && p[0] < to && p[1] < onset.bottom())
        {
            read += 1;
            let db = f64::from((zero - p[1]) / (zero - one));
            assert!(
                (db - want).abs() <= TOLERANCE_DB / 2.0,
                "{} is drawn at {db:.2} dB, it is {want:.2}",
                entry.name
            );
        }
        assert!(read > 20, "{read} points of {}", entry.name);
    }

    // The table: rows of device, cable and their difference, step by step in play order.
    rig.d.key("G");
    rig.d.key("G");
    let table = scene(&rig, pane).table;
    let column = |name: &str| {
        table[0]
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| format!("no {name} column: {:?}", table[0]))
    };
    let (gr, set) = (column("GR end")?, column("THD set")?);
    let steps: Vec<(f64, &str)> = bursts
        .iter()
        .flat_map(|l| [(*l, "100 ms"), (*l, "300 ms")])
        .collect();
    assert_eq!(table.len(), 1 + 3 * steps.len());
    for (rows, (l, burst)) in table[1..].chunks(3).zip(steps) {
        assert_eq!(rows[0][0], format!("−{:.0} dBFS · {burst}", -l));
        let what = format!("{l} dBFS, {burst}");
        reads(&what, &rows[0][gr], reduction(l));
        reads(&what, &rows[1][gr], 0.0);
        reads(&what, &rows[2][gr], reduction(l));
        reads(&what, &rows[0][column("THD atk")?], thd(l));
        reads(&what, &rows[0][set], thd(l));
        // The cable has none, and its input's noise is not stated as any; at the pilot, after
        // the burst, the device's lies under the noise too.
        for name in ["THD atk", "THD set", "THD rel"] {
            assert_eq!(rows[1][column(name)?], "< floor+6 dB", "{name} at {what}");
        }
        assert_eq!(rows[0][column("THD rel")?], "< floor+6 dB");
        for row in &rows[..2] {
            reads(&what, &row[column("ovs")?], 0.0);
            reads(&what, &row[column("gain drift")?], 0.0);
        }
        // A gain that follows at once has no time to state, and where the gain is taken for
        // unreduced there is none to time.
        for name in ["atk τ", "set 0.5", "rel τ", "rec 0.5"] {
            let want = if reduction(l) < 1.0 {
                "no GR"
            } else {
                "≤ 1 period"
            };
            assert_eq!(rows[0][column(name)?], want, "{name} at {what}");
            assert_eq!(rows[1][column(name)?], "no GR", "{name} at {what}");
        }
    }
    Ok(())
}
