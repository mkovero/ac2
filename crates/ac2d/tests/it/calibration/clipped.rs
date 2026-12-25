//! A calibration tone that drives its input past full scale.

use super::after_a_thump::tone;
use crate::common::*;
use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath};
use ac2_proto::model::ElectricalConnection;
use ac2_proto::units::{ClientInstance, DbSpl, Hz, MvPerPa, Volts};
use ac2_proto::{CalSplElectricalArgs, Command, ErrorCode, ReplyBody};
use ac2d::Daemon;

/// What a calibration of input 2 on the audio so far answers: the level it read, or its
/// refusal.
fn calibrate(c: &mut Client, cmd: Command) -> Result<f64, String> {
    match c.call(cmd) {
        Ok(ReplyBody::Calibration(e)) => Ok(e.spl.measured.0),
        Err(e) if e.code == ErrorCode::Refused => Err(e.msg),
        other => panic!("{other:?}"),
    }
}

/// The clipped tone is steady and loud, so nothing but the clipping refuses it: with a
/// calibrator and with a voltage, through the 2 s after the last clipped sample too. Then
/// the lower tone is taken at its own level.
#[test]
fn a_tone_that_clipped_the_input_is_refused() {
    init_log();
    // Input 2 is hot, 18 dB up: −10 dBFS out reads +8 dBFS there.
    let backend = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Manual,
        paths: vec![FakePath::acoustic(0, 1, ACOUSTIC_DELAY, vec![8.0], 0.0)],
        ..FakeConfig::default()
    })
    .unwrap();
    let h = Daemon::start(steady_config(backend.clone(), inproc("cal-clipped"))).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let mut d = driver(&backend);
    let l = c.lease(Command::GenAcquire {
        instance: ClientInstance(1),
    });
    let acoustic = || Command::CalSpl {
        channel: 1,
        mic: "M30".into(),
        calibrator_level: DbSpl(94.0),
        calibrator_freq: Hz(1000.0),
    };
    let electrical = || {
        Command::CalSplElectrical(CalSplElectricalArgs {
            channel: 1,
            mic: "M30".into(),
            connection: ElectricalConnection::InLine,
            volts: Volts(0.5),
            freq: Hz(1000.0),
            mic_sensitivity: Some(MvPerPa(15.0)),
            loading: None,
            uncertainty: None,
            replace_acoustic: false,
        })
    };

    c.ok(arm_cmd(l.lease_token, tone(-10.0)));
    c.ok(fire_cmd(l.lease_token, l.lease));
    run(&mut d, 6.0);
    taken(&d);
    for (cmd, signal) in [(acoustic(), "calibrator"), (electrical(), "tone")] {
        let msg = calibrate(&mut c, cmd).unwrap_err();
        let want = format!("input 2 clipped in the last 2 s: a clipped {signal} reads low");
        assert!(msg.contains(&want), "{msg}");
    }

    c.ok(settings_cmd(l.lease_token, l.lease, tone(-22.0)));
    run(&mut d, 1.5);
    taken(&d);
    let msg = calibrate(&mut c, acoustic()).unwrap_err();
    assert!(msg.contains("clipped in the last 2 s"), "{msg}");

    run(&mut d, 7.5);
    taken(&d);
    let read = calibrate(&mut c, acoustic()).unwrap();
    assert!((read + 3.94).abs() < 0.1, "{read}");
    shutdown_driving(h, Some(d));
}
