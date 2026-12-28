//! What a level-steps run says about an amplifier whose gain, distortion and noise are
//! stated: gain and output level per step, THD where it stands above the noise and a bound
//! where it does not, THD+N with the noise in it.

use super::harness::{R, scene_texts};
use super::truth_rig::{FS, Rig, cable, now, number, peak_of};
use ac2_proto::model::{LevelStepsConfig, MeasKind};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::distortion::DistortionScene;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::{PaneId, StimPhase};

const GAIN: f64 = 0.5;
/// `y = x + C2·x² + C3·x³` before the gain.
const C2: f64 = 0.02;
const C3: f64 = 0.05;
/// RMS of the white noise on the input, full scale 1.
const NOISE: f64 = 3e-5;
/// The band the run's table says it reads THD+N over, Hz.
const BAND: (f64, f64) = (20.0, 20_000.0);
/// Half a digit, and as much for the noise left in a harmonic's line.
const TOLERANCE_DB: f64 = 0.1;

/// What a step at `dbfs` is: gain, output level, THD and THD+N in dB.
struct Truth {
    gain: f64,
    out: f64,
    thd: f64,
    thd_n: f64,
}

fn truth(dbfs: f64) -> Truth {
    let db = |x: f64| 20.0 * x.log10();
    let a = peak_of(dbfs);
    // Peaks at the input: x² of a sine is half at twice the frequency, x³ a quarter at three
    // times and three quarters back at the fundamental.
    let fundamental = GAIN * (a + 0.75 * C3 * a.powi(3));
    let h2 = GAIN * C2 * a * a / 2.0;
    let h3 = GAIN * C3 * a.powi(3) / 4.0;
    let noise_peak = NOISE * (2.0 * (BAND.1 - BAND.0) / (FS / 2.0)).sqrt();
    Truth {
        gain: db(fundamental / a),
        out: db(fundamental),
        thd: db(h2.hypot(h3) / fundamental),
        thd_n: db(h2.hypot(h3).hypot(noise_peak) / fundamental),
    }
}

fn scene(rig: &Rig, pane: PaneId) -> R<DistortionScene> {
    let size = Viewport::new(1600.0, 900.0);
    match ac2_ui::scenes::sweep(&rig.d.st, pane, &Theme::dark(), size, now()) {
        SweepPane::Distortion(s) => Ok(*s),
        _ => Err("not the level-steps scene".into()),
    }
}

#[track_caller]
fn reads(what: &str, text: &str, want: f64) {
    let got = number(text);
    assert!(
        got.is_some_and(|v| (v - want).abs() <= TOLERANCE_DB) && text.ends_with(" dB"),
        "{what} reads {text}, it is {want:.2} dB"
    );
}

/// The harmonics of the two quiet steps, −100 and −70 dB, are under the noise in their
/// lines: there a limit is stated, which the truth may not exceed.
#[track_caller]
fn thd_reads(text: &str, dbfs: f64) {
    let want = truth(dbfs).thd;
    match text.strip_prefix("< ") {
        Some(limit) => {
            assert!(dbfs < -12.0, "{text}: {want:.1} dB stands above the noise");
            assert!(
                number(limit).is_some_and(|v| want <= v) && limit.ends_with(" dB"),
                "THD at {dbfs} dBFS reads {text}, it is {want:.1} dB"
            );
        }
        None => {
            assert_eq!(dbfs, -12.0, "{text}: a value where the noise hides it");
            reads("THD", text, want);
        }
    }
}

#[test]
fn slow_level_steps_read_the_gain_distortion_and_noise_of_an_amplifier() -> R {
    let mut amplifier = cable(1, GAIN as f32);
    amplifier.nonlinearity = vec![C2, C3];
    let mut rig = Rig::new(2, vec![cable(0, 1.0), amplifier], NOISE as f32)?;
    let levels = [-60.0, -30.0, -12.0];
    let config = LevelStepsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        frequencies: vec![Hz(1000.0)],
        levels: levels.map(Dbfs).to_vec(),
        dwell: Seconds(1.0),
    };
    let id = rig.measure("Amplifier", MeasKind::LevelSteps { config }, false)?;
    let pane = rig.show(id);
    rig.d.key("Space");
    rig.d
        .until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    rig.d.key("Enter");
    rig.d.until("the run stored and drawn", |s| {
        s.pane_steps(pane).is_some() && s.rig.steps_run.run.is_none()
    })?;

    // The curves, and the cursor's row for each step.
    for l in levels {
        rig.d.st.steps_panes.entry(pane).or_default().cursor = Some(l);
        let c = scene(&rig, pane)?.cursor.ok_or("no cursor")?;
        let [(name, row)] = c.rows.as_slice() else {
            return Err(format!("one input: {:?}", c.rows).into());
        };
        assert_eq!(number(&c.freq), Some(l), "{}", c.freq);
        assert_eq!(name, "in Input 2");
        let t = truth(l);
        let said: Vec<&str> = row.split(" · ").collect();
        let [gain, thd, thd_n] = said.as_slice() else {
            return Err(format!("gain, THD, THD+N: {row}").into());
        };
        reads("gain", gain.strip_prefix("gain ").ok_or("gain")?, t.gain);
        reads(
            "THD+N",
            thd_n.strip_prefix("THD+N ").ok_or("THD+N")?,
            t.thd_n,
        );
        thd_reads(thd.strip_prefix("THD ").ok_or("THD")?, l);
    }
    let s = scene(&rig, pane)?;
    let drawn = |at: (f64, f64), y: &ac2_scene::axis::Axis| {
        let (x, y) = (s.x_axis.mapping.to_px(at.0), y.mapping.to_px(at.1));
        // A tenth of a dB on the axis.
        let near = (s.y_axis.mapping.to_px(0.1) - s.y_axis.mapping.to_px(0.0)).abs();
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.polylines)
            .flat_map(|p| &p.points)
            .any(|p| (p[0] - x).abs() < 0.5 && (p[1] - y).abs() <= near.max(0.5))
    };
    for l in levels {
        let t = truth(l);
        assert!(drawn((l, t.gain), &s.y_fundamental), "gain at {l}");
        assert!(drawn((l, t.thd_n), &s.y_axis), "THD+N at {l}");
    }
    assert!(drawn((-12.0, truth(-12.0).thd), &s.y_axis), "THD at −12");

    // The table.
    rig.d.key("G");
    let texts = scene_texts(&scene(&rig, pane)?.scene);
    assert!(
        texts[0].contains("3 of 3 steps at 1001.95 Hz, 1.0 s each, band 20 Hz – 20 kHz"),
        "{texts:?}"
    );
    assert_eq!(
        texts[1],
        "in Input 2 · gain −6.0 dB at every level (within 0.1 dB)"
    );
    assert_eq!(texts[2..7], ["dBFS", "out dBFS", "gain", "THD", "THD+N"]);
    let rows: Vec<&[String]> = texts[7..].chunks(5).collect();
    assert_eq!(rows.len(), levels.len(), "{texts:?}");
    for (row, l) in rows.iter().zip(levels) {
        let t = truth(l);
        assert_eq!(number(&row[0]), Some(l), "{row:?}");
        let out = number(&row[1]).ok_or("no output level")?;
        assert!((out - t.out).abs() <= TOLERANCE_DB, "{row:?}, {:.2}", t.out);
        reads("gain", &row[2], t.gain);
        reads("THD+N", &row[4], t.thd_n);
        thd_reads(&row[3], l);
    }
    Ok(())
}
