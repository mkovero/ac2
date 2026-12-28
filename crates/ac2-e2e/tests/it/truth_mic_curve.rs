//! A mic curve of known points through every view that applies one: what a tone, noise and a
//! sweep read with it and without it follows from the curve file alone. The mic hears 6 dB
//! too little low down and 8 dB too much high up, so the corrected reading is 6 dB more
//! there and 8 dB less here, and unchanged at the calibrator's frequency.

use super::harness::{R, scene_texts};
use super::truth_rig::{Rig, cable, now, number, sine};
use ac2_audio::fake::FakePath;
use ac2_proto::Command;
use ac2_proto::model::{
    BandFraction, CurveChoice, DepthPolicy, EssSpec, GeneratorSettings, LfHarmonics, MeasKind,
    MicCurveId, Resolution, RtaConfig, Signal, SpecAveraging, SpecLevel, SpecResolution,
    SpectrumConfig, SplConfig, SweepConfig, TfAveraging, TimeWeighting, TransferConfig, Weighting,
    Window,
};
use ac2_proto::units::{Dbfs, Hz, Seconds, TraceId};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::{PaneId, PaneKind, TransferView};
use std::time::Duration;

/// The curve file: flat around every frequency read, so a band, a smoothing window or a tone
/// between two bins reads one correction. It is 1.5 dB at the calibrator's frequency: a
/// sensitivity already holds that, so only what the curve does beside it is taken off.
const FILE: &str = "* Truth mic\n80 -4.5\n160 -4.5\n800 1.5\n1250 1.5\n3000 9.5\n8000 9.5\n";
const LABEL: &str = "0°";
/// The mic's path: half the voltage, −6.02 dB.
const GAIN: f32 = 0.5;
const PATH_DB: f64 = -6.0206;
/// Half a digit of a level written to 0.1 dB, and as much for the reading itself.
const TOLERANCE_DB: f64 = 0.1;
const SIZE: Viewport = Viewport::new(1600.0, 900.0);

/// What the mic adds at `hz`, dB re its response at 1 kHz: the file's points joined
/// linearly over log frequency, the outermost held beyond them.
fn mic_db(hz: f64) -> f64 {
    let points = [
        (160.0, -6.0),
        (800.0, 0.0),
        (1250.0, 0.0),
        (3000.0, 8.0),
        (8000.0, 8.0),
    ];
    let above = points.iter().position(|p| hz < p.0);
    match above {
        None => 8.0,
        Some(0) => -6.0,
        Some(i) => {
            let ((f0, a), (f1, b)) = (points[i - 1], points[i]);
            a + (b - a) * (hz / f0).ln() / (f1 / f0).ln()
        }
    }
}

fn on() -> CurveChoice {
    CurveChoice::Curve {
        label: LABEL.into(),
    }
}

#[track_caller]
fn reads(what: &str, got: f64, want: f64) {
    assert!(
        (got - want).abs() <= TOLERANCE_DB,
        "{what} reads {got}, it is {want:.2}"
    );
}

/// Beside the frequency of the cursor, where a curve is not corrected for the mic.
const OUTSIDE: &str = "outside the mic curve";

/// The cursor of a spectrum or RTA pane at `hz`: its frequency line, its rows (name, text).
fn level_rows(rig: &mut Rig, pane: PaneId, hz: f64) -> R<(String, Vec<(String, String)>)> {
    rig.d.st.view.cursor_hz = Some(hz);
    let s = ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let c = s.cursor.ok_or("no cursor")?;
    Ok((c.freq, c.rows))
}

/// The magnitude of every row of a transfer pane at `hz`.
fn transfer_rows(rig: &mut Rig, pane: PaneId, hz: f64) -> R<Vec<(String, String)>> {
    rig.d.st.view.cursor_hz = Some(hz);
    let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let c = s.cursor.ok_or("no cursor")?;
    Ok(c.rows.into_iter().map(|r| (r.name, r.magnitude)).collect())
}

/// The level in the row named `name`.
fn row(rows: &[(String, String)], name: &str) -> R<f64> {
    rows.iter()
        .find(|r| r.0 == name)
        .and_then(|r| number(&r.1))
        .ok_or_else(|| format!("no level of {name} in {rows:?}").into())
}

/// The meter's large number.
fn spl(rig: &Rig, pane: PaneId) -> R<f64> {
    let s = ac2_ui::scenes::spl(&rig.d.st, pane, &rig.d.keys, &Theme::dark(), SIZE, now());
    let texts = scene_texts(&s.ok_or("no meter")?.scene);
    let i = texts
        .iter()
        .position(|t| t == "LZF · dB SPL")
        .ok_or_else(|| format!("no level in {texts:?}"))?;
    number(&texts[i - 1]).ok_or_else(|| format!("{texts:?}").into())
}

/// A tone that reads 94 dB SPL at 1 kHz reads, at any other frequency, 94 dB less what the
/// mic adds there: on the meter, in the spectrum and in its RTA band. Without the curve all
/// three read 94. A capture reads what the live curve read.
#[test]
fn slow_a_tone_reads_what_the_mic_curve_makes_of_it() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, GAIN)], 1e-6)?;
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, 94.0)?;
    rig.import_curve(1, LABEL, FILE)?;
    let config = SplConfig::on_input(1, Weighting::Z, TimeWeighting::Fast);
    let id = rig.measure("Meter", MeasKind::Spl { config }, true)?;
    let meter = rig.show(id);
    let config = SpectrumConfig {
        input: 1,
        resolution: SpecResolution::Fixed { fft_len: 8192 },
        window: Window::Hann,
        averaging: SpecAveraging::Fifo { frames: 4 },
        smoothing: None,
        level: SpecLevel::Tone,
        display: Default::default(),
    };
    let spec = rig.measure("Lines", MeasKind::Spectrum { config }, true)?;
    let spec_pane = rig.show(spec);
    let mut config = RtaConfig::on_input(1, BandFraction::Third);
    config.averaging = SpecAveraging::Fifo { frames: 30 };
    let rta = rig.measure("Bands", MeasKind::Rta { config }, true)?;
    let rta_pane = rig.show(rta);

    // On a bin of the FFT and inside a third octave each; the last is past the curve's end,
    // where its last point holds.
    let bin = 48_000.0 / 8192.0;
    let tones = [21.0, 171.0, 683.0, 1707.0].map(|k| k * bin);
    for (choice, applied) in [(on(), true), (CurveChoice::Off, false)] {
        rig.use_curve(1, choice)?;
        for hz in tones {
            rig.cli.block_on(lease.settings(sine(hz, -20.0)))?;
            rig.wait(Duration::from_millis(2000));
            let want = 94.0 - if applied { mic_db(hz) } else { 0.0 };
            let what = format!("{hz:.0} Hz, curve {applied}");
            reads(&format!("{what}: meter"), spl(&rig, meter)?, want);
            let (at_line, lines) = level_rows(&mut rig, spec_pane, hz)?;
            reads(&format!("{what}: spectrum"), row(&lines, "Lines")?, want);
            let (at_band, bands) = level_rows(&mut rig, rta_pane, hz)?;
            reads(&format!("{what}: RTA"), row(&bands, "Bands")?, want);
            let outside = applied && hz > 8000.0;
            for at in [&at_line, &at_band] {
                assert_eq!(at.contains(OUTSIDE), outside, "{what}: {at}");
            }
        }
        if !applied {
            continue;
        }
        // Captured with the curve in them, over a tone it corrects by 8 dB.
        let hz = tones[2];
        rig.cli.block_on(lease.settings(sine(hz, -20.0)))?;
        rig.wait(Duration::from_millis(1500));
        rig.capture(spec, "Lines kept")?;
        rig.capture(rta, "Bands kept")?;
        // The live curves go on without the correction; what was captured keeps its own.
        rig.use_curve(1, CurveChoice::Off)?;
        rig.wait(Duration::from_millis(1500));
        for (pane, live) in [(spec_pane, "Lines"), (rta_pane, "Bands")] {
            let (_, rows) = level_rows(&mut rig, pane, hz)?;
            reads(live, row(&rows, live)?, 94.0);
            let kept = format!("{live} kept");
            reads(&kept, row(&rows, &kept)?, 94.0 - mic_db(hz));
        }
    }
    Ok(())
}

/// A transfer reads the path less what the mic adds; a capture made without the curve and
/// given it afterwards reads as the one captured with it.
#[test]
fn slow_a_transfer_reads_the_path_without_the_mic() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, GAIN)], 1e-6)?;
    rig.import_curve(1, LABEL, FILE)?;
    let config = TransferConfig {
        resolution: Resolution::FortyEighth.into(),
        averaging: TfAveraging::Fifo { blocks: 8 },
        depth: DepthPolicy::FastLf {
            max_settle_s: Seconds(1.0),
        },
        ..TransferConfig::with_inputs(0, 1)
    };
    let id = rig.measure("Path", MeasKind::Transfer { config }, true)?;
    let pane = rig.show(id);
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.transfer = TransferView::Magnitude;
    let _lease = rig.cli.lease(GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    rig.wait(Duration::from_millis(4000));
    let kept = rig.capture(id, "With")?;
    rig.use_curve(1, CurveChoice::Off)?;
    rig.wait(Duration::from_millis(4000));
    let bare = rig.capture(id, "Without")?;
    for hz in [120.0, 400.0, 1000.0, 2000.0, 4000.0, 12_000.0] {
        let rows = transfer_rows(&mut rig, pane, hz)?;
        // The cursor reads the column nearest it, half a column off at most.
        reads(&format!("live, {hz} Hz"), row(&rows, "Path")?, PATH_DB);
        reads(&format!("bare, {hz} Hz"), row(&rows, "Without")?, PATH_DB);
        let want = PATH_DB - mic_db(column_of(&rig, pane)?);
        reads(&format!("with, {hz} Hz"), row(&rows, "With")?, want);
    }
    // Applied to the bare one; the other carries it already and is refused a second time.
    let give = |trace: TraceId| Command::TraceMicCurve {
        trace,
        curve: Some(MicCurveId {
            mic: "Truth mic".into(),
            label: LABEL.into(),
        }),
    };
    rig.cli.call(give(bare))?;
    assert!(rig.cli.call(give(kept)).is_err(), "applied twice");
    rig.wait(Duration::from_millis(500));
    for hz in [120.0, 2000.0, 4000.0] {
        let rows = transfer_rows(&mut rig, pane, hz)?;
        let want = PATH_DB - mic_db(column_of(&rig, pane)?);
        for name in ["With", "Without"] {
            reads(&format!("{name}, {hz} Hz"), row(&rows, name)?, want);
        }
    }
    Ok(())
}

/// The frequency of the column the cursor of transfer pane `pane` reads.
fn column_of(rig: &Rig, pane: PaneId) -> R<f64> {
    let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    Ok(s.cursor.ok_or("no cursor")?.freq_hz)
}

/// A sweep's response is the path less what the mic adds; its second harmonic, picked up at
/// twice the frequency, moves by the difference of the two. Taken off the stored sweep, the
/// curve leaves what the mic heard.
#[test]
fn slow_a_sweep_and_its_harmonic_read_without_the_mic() -> R {
    // A second harmonic of c₂·A/2 re the fundamental: −40 dB at −20 dBFS (A = 0.1).
    const C2: f64 = 0.2;
    const H2_DB: f64 = -40.0;
    let mut rig = Rig::new(
        2,
        vec![
            cable(0, 1.0),
            FakePath {
                nonlinearity: vec![C2],
                ..cable(1, GAIN)
            },
        ],
        1e-6,
    )?;
    rig.import_curve(1, LABEL, FILE)?;
    let config = SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-20.0)],
        sweep: EssSpec::with_fades(Hz(80.0), Hz(16_000.0), Seconds(1.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    };
    let meas = rig.measure("Sweep", MeasKind::Sweep { config }, false)?;
    let pane = rig.d.st.layout.focus;
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.kind = PaneKind::Distortion;
    rig.d.drop_meas(pane, meas);
    let lease = rig.cli.armed_meas_lease(meas)?;
    rig.cli.call(Command::SweepRun(ac2_proto::SweepRunArgs {
        lease_token: lease.token(),
        meas,
        name: None,
    }))?;
    rig.d.until("the sweep stored", |s| {
        s.rig.traces.values().any(|(t, _)| t.sweep.is_some())
    })?;
    let trace = *rig.d.st.rig.traces.keys().next().ok_or("no trace")?;
    for applied in [true, false] {
        if !applied {
            rig.cli
                .call(Command::TraceMicCurve { trace, curve: None })?;
            rig.wait(Duration::from_millis(500));
        }
        for hz in [120.0, 1000.0, 2000.0, 4000.0] {
            rig.d.st.view.cursor_hz = Some(hz);
            let s = ac2_ui::scenes::sweep(&rig.d.st, pane, &Theme::dark(), SIZE, now());
            let SweepPane::Distortion(s) = s else {
                return Err("not the response view".into());
            };
            let c = s.cursor.ok_or("no cursor")?;
            let m = |f: f64| if applied { mic_db(f) } else { 0.0 };
            let f = c.freq_hz;
            let what = format!("{hz} Hz, curve {applied}");
            reads(&what, row(&c.rows, "fund")?, PATH_DB - m(f));
            let h2 = H2_DB - (m(2.0 * f) - m(f));
            let is = row(&c.rows, "H2")?;
            // A harmonic's own window is short low down: 0.1 dB is its ripple there.
            assert!(
                (is - h2).abs() <= 2.0 * TOLERANCE_DB,
                "H2 at {what} reads {is}, it is {h2:.2}"
            );
        }
    }
    Ok(())
}
