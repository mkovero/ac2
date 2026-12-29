//! A calibration's tone against everything else its input hears.

use super::after_a_thump::tone;
use crate::common::*;
use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath};
use ac2_proto::model::{ElectricalConnection, GeneratorSettings, InputKind, InputSetup, Signal};
use ac2_proto::units::{ClientInstance, DbSpl, Hz, MvPerPa, Volts};
use ac2_proto::{CalSplElectricalArgs, Command, ErrorCode, ReplyBody};
use ac2d::Daemon;

/// The tone's level on input 2: −20 dBFS through the path's gain of ½, and 6 % more from the
/// path's cubic term ([`calibrate`]).
const TONE_DBFS: f64 = -25.51;

/// What `cal.spl` at `chosen` answers for a sine of `played` Hz on input 2 with white noise
/// at `noise` dBFS: the level read, or the refusal.
fn calibrate(name: &str, played: f64, chosen: f64, noise: f64) -> Result<f64, String> {
    let cmd = Command::CalSpl {
        channel: 1,
        mic: "M30".into(),
        calibrator_level: DbSpl(94.0),
        calibrator_freq: Hz(chosen),
    };
    answer(name, played, noise, None, cmd)
}

/// [`calibrate`] from a voltage measured at the input: electrically with the tone `stated`,
/// or as a line input, whose calibration states no frequency.
fn measured(name: &str, played: f64, stated: Option<f64>, noise: f64) -> Result<f64, String> {
    let Some(stated) = stated else {
        let line = InputSetup {
            kind: InputKind::Line,
            ..ac2_proto::cal::input_setup(&[], 1)
        };
        let cmd = Command::CalLine {
            channel: 1,
            volts: Volts(0.5),
        };
        return answer(name, played, noise, Some(line), cmd);
    };
    let cmd = Command::CalSplElectrical(CalSplElectricalArgs {
        channel: 1,
        mic: "M30".into(),
        connection: ElectricalConnection::InLine,
        volts: Volts(0.5),
        freq: Hz(stated),
        mic_sensitivity: Some(MvPerPa(15.0)),
        loading: None,
        uncertainty: None,
        replace_acoustic: false,
    });
    answer(name, played, noise, None, cmd)
}

/// What `cmd` answers for a sine of `played` Hz on input 2, set up as `input`.
fn answer(
    name: &str,
    played: f64,
    noise: f64,
    input: Option<InputSetup>,
    cmd: Command,
) -> Result<f64, String> {
    init_log();
    // RMS of a full-scale sine is 1/√2.
    let noise = 10f64.powf(noise / 20.0) / 2f64.sqrt();
    let path = FakePath::acoustic(0, 1, ACOUSTIC_DELAY, vec![0.5], noise as f32);
    let backend = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Manual,
        // A calibrator's distortion: a third harmonic of 2 %.
        paths: vec![path.distorting(vec![0.0, 8.0])],
        ..FakeConfig::default()
    })
    .unwrap();
    let h = Daemon::start(steady_config(backend.clone(), inproc(name))).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    if let Some(i) = input {
        c.ok(Command::StreamInputs {
            inputs: vec![i],
            pairs: Vec::new(),
        });
    }
    let mut d = driver(&backend);
    let l = c.lease(Command::GenAcquire {
        instance: ClientInstance(1),
    });
    let settings = GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(played),
            on_bin: false,
        },
        ..tone(-20.0)
    };
    c.ok(arm_cmd(l.lease_token, settings));
    c.ok(fire_cmd(l.lease_token, l.lease));
    run(&mut d, 7.0);
    taken(&d);
    let r = c.call(cmd);
    let s = c.state();
    let stored = s.calibrations.len() + s.line_calibrations.len();
    shutdown_driving(h, Some(d));
    match r {
        Ok(ReplyBody::Calibration(e)) => {
            assert_eq!(stored, 1);
            Ok(e.spl.measured.0)
        }
        Ok(ReplyBody::LineCalibration(e)) => {
            assert_eq!(stored, 1);
            Ok(e.line.measured.0)
        }
        Err(e) if e.code == ErrorCode::Refused => {
            assert_eq!(stored, 0, "a refused calibration is not stored");
            Err(e.msg)
        }
        other => panic!("{other:?}"),
    }
}

/// White noise 12.5 dB under the tone would leave every later level 0.24 dB low: refused with
/// the figure. 21 dB under it is taken, the calibrator's own harmonics notwithstanding.
#[test]
fn a_calibrator_in_noise_is_refused_with_the_figure() {
    let msg = calibrate("cal-noise-12", 1000.0, 1000.0, TONE_DBFS - 12.5).unwrap_err();
    assert_eq!(
        msg,
        "the noise is only 12 dB under the calibrator's tone on input 2 (20 dB needed): seat \
         the calibrator on the mic, quiet the room or remove the hum, and retry"
    );
    let read = calibrate("cal-noise-21", 1000.0, 1000.0, TONE_DBFS - 21.0).unwrap();
    assert!((read - TONE_DBFS).abs() < 0.15, "{read}");
}

/// The calibrator plays another frequency than the one chosen: said as that, both ways
/// round, for 1 kHz is a harmonic of 250 Hz. One within its tolerance is the one chosen.
#[test]
fn a_calibrator_at_another_frequency_is_named() {
    let says = |played: f64, chosen: f64| {
        assert_eq!(
            calibrate("cal-other-tone", played, chosen, -80.0).unwrap_err(),
            format!(
                "the tone on input 2 is {played} Hz, not the {chosen} Hz chosen for the \
                 calibrator: choose the frequency it plays, or check that it is on"
            )
        );
    };
    says(1000.0, 250.0);
    says(250.0, 1000.0);
    calibrate("cal-near-tone", 1019.0, 1000.0, -80.0).unwrap();
}

/// Noise 15 dB over the tone: nothing a calibrator on the mic could read.
#[test]
fn noise_without_a_tone_is_no_calibrator() {
    assert_eq!(
        calibrate("cal-no-tone", 1000.0, 1000.0, -15.0).unwrap_err(),
        "no 1000 Hz tone stands out of the noise on input 2: check that the calibrator is on \
         and seated on the mic, and retry"
    );
}

/// A voltage measured at the input is no better in noise: the electrical and the line
/// calibration are refused at the same limit, and taken 21 dB over it.
#[test]
fn a_measured_tone_in_noise_is_refused_with_the_figure() {
    for (name, stated) in [("electrical", Some(1000.0)), ("line", None)] {
        let at = |under: f64| {
            let name = format!("cal-{name}-noise-{under}");
            measured(&name, 1000.0, stated, TONE_DBFS - under)
        };
        assert_eq!(
            at(12.5).unwrap_err(),
            "the noise is only 12 dB under the tone on input 2 (20 dB needed): raise the tone, \
             or remove the noise or hum, and retry",
            "{name}"
        );
        let read = at(21.0).unwrap();
        assert!((read - TONE_DBFS).abs() < 0.15, "{name}: {read}");
    }
}

/// An electrical calibration states its tone, so another one is named; a line calibration
/// states none, so any tone will do, but noise alone will not.
#[test]
fn a_measured_tone_at_another_frequency() {
    assert_eq!(
        measured("cal-el-other", 400.0, Some(1000.0), -80.0).unwrap_err(),
        "the tone on input 2 is 400 Hz, not the 1000 Hz stated: state the frequency it plays, \
         or check that it is on"
    );
    measured("cal-el-400", 400.0, Some(400.0), -80.0).unwrap();
    measured("cal-line-400", 400.0, None, -80.0).unwrap();
    assert_eq!(
        measured("cal-line-none", 1000.0, None, -15.0).unwrap_err(),
        "no tone stands out of the noise on input 2: check that it is on, and retry"
    );
}
