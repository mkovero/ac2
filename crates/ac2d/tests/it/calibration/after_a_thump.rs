//! A calibrator tone that follows a louder and then a quieter sound.

use crate::common::*;
use ac2_audio::fake::FakeDriver;
use ac2_proto::model::{CalEntry, GeneratorSettings, Signal};
use ac2_proto::units::{ClientInstance, DbSpl, Dbfs, Hz};
use ac2_proto::{Command, ErrorCode, ReplyBody};
use ac2d::Daemon;

pub(super) fn tone(level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
        },
        level: Dbfs(level),
        band: None,
        outputs: vec![0],
    }
}

/// `cal.spl` of input 1 on the audio so far: the calibration, or `None` for "not steady".
fn cal_spl(c: &mut Client, d: &FakeDriver) -> Option<CalEntry> {
    taken(d);
    match c.call(Command::CalSpl {
        channel: 1,
        mic: "M30".into(),
        calibrator_level: DbSpl(94.0),
        calibrator_freq: Hz(1000.0),
    }) {
        Ok(ReplyBody::Calibration(e)) => Some(e),
        Err(e) if e.code == ErrorCode::Refused && e.msg.contains("not steady") => None,
        other => panic!("{other:?}"),
    }
}

/// While the fast mean square rises through the slow one the two agree for an instant, both
/// well below the tone. Asked after every block, the daemon must refuse there, and store
/// the tone's own level once it has settled.
#[test]
fn a_calibrator_after_a_thump_is_refused_until_the_level_has_settled() {
    init_log();
    let backend = manual_rig();
    let cfg = steady_config(backend.clone(), inproc("cal-thump"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let mut d = driver(&backend);
    let l = c.lease(Command::GenAcquire {
        instance: ClientInstance(1),
    });
    // The thump, the pause, then the tone: −26.02 dBFS through the acoustic path.
    c.ok(arm_cmd(l.lease_token, tone(-14.0)));
    c.ok(fire_cmd(l.lease_token, l.lease));
    run(&mut d, 1.0);
    c.ok(settings_cmd(l.lease_token, l.lease, tone(-60.0)));
    run(&mut d, 1.6);
    c.ok(settings_cmd(l.lease_token, l.lease, tone(-20.0)));

    let mut refused = 0;
    let blocks_per_s = f64::from(FS) / f64::from(BLOCK);
    let entry = loop {
        if let Some(e) = cal_spl(&mut c, &d) {
            break e;
        }
        refused += 1;
        assert!(f64::from(refused) < 8.0 * blocks_per_s, "never steady");
        d.run_blocks(1);
    };
    let after_s = f64::from(refused) / blocks_per_s;
    assert!(
        (entry.spl.measured.0 + 26.02).abs() < 0.1,
        "stored {:?} {after_s:.2} s after the tone went on",
        entry.spl.measured
    );
    shutdown_driving(h, Some(d));
}
