//! An SPL meter's figures are of one mic curve: another correction in force on its input
//! starts them over like another sensitivity does, the same one carries them on.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use ac2_proto::frame::{BandLeqFrame, FrameData};
use ac2_proto::model::*;
use ac2_proto::units::{Blob, ClientInstance, Db, DbSpl, Hz, MeasId, Seconds};
use ac2_proto::{CalCurveImportArgs, Command};

use crate::band_leq::tone;
use crate::cal_logs::{Up, cal, limited, store};
use crate::common::*;

const M: MeasId = MeasId(1);
const TONE_HZ: f64 = 8000.0;
/// The tone's level at the meter without the curve: −20 dBFS through the 6.02 dB acoustic
/// path at 120 dB SPL of 0 dBFS.
const PLAIN: f64 = 93.98;
/// With it: the curve says the mic reads 8 kHz 6 dB hot, 0 dB at the calibrator's 1 kHz.
const CORRECTED: f64 = PLAIN - 6.0;

const CURVE: &[u8] = b"* test mic\n20 0\n1000 0\n4000 0\n8000 6\n24000 6\n";

fn row(ch: u16, mic: &str, curve: CurveChoice) -> InputSetup {
    InputSetup {
        channel: ch,
        kind: InputKind::Mic {
            mic: Some(mic.into()),
            curve,
        },
        pair: None,
    }
}

fn label(l: &str) -> CurveChoice {
    CurveChoice::Curve { label: l.into() }
}

fn import(up: &mut Up, mic: &str, label: &str, content: &[u8]) {
    up.c.ok(Command::CalCurveImport(CalCurveImportArgs {
        mic: mic.into(),
        label: Some(label.into()),
        file_name: "c.txt".into(),
        content: Blob(content.to_vec()),
        channel: None,
    }));
}

/// Windows on every figure that sums over time, the limits between the two levels.
fn meter() -> MeasConfig {
    let mut m = limited(1);
    if let MeasKind::Spl { config } = &mut m.kind {
        // Short: a full window is over its limit, a filling one still on its budget.
        config.leq.windows[0].duration = Seconds(3.0);
        config.leq.windows[0].limit = Some(DbSpl(91.0));
        config.leq.windows[0].warn_margin = Db(1.0);
        let w = BandWindow {
            limit: Some(DbSpl(91.0)),
            warn_margin: Db(1.0),
            ..BandWindow::minutes(Hz(TONE_HZ), 1, Weighting::Z)
        };
        config.bands = Some(Box::new(BandLeqConfig {
            windows: vec![w],
            predicted: None,
            correction: Default::default(),
            transfer: None,
        }));
    }
    m
}

fn up(name: &str, dir: &Path, playing: bool) -> Up {
    let mut up = Up::with(name, dir, Some(meter()));
    if playing {
        play(&mut up);
    }
    up
}

fn play(up: &mut Up) {
    let l = up.c.lease(Command::GenAcquire {
        instance: ClientInstance(1),
    });
    up.c.ok(arm_cmd(l.lease_token, tone(TONE_HZ, -20.0)));
    up.c.ok(fire_cmd(l.lease_token, l.lease));
    run(&mut up.d, 2.0);
}

fn band(up: &mut Up, ok: impl Fn(&BandLeqFrame) -> bool) -> BandLeqFrame {
    up.frame(|d| match d {
        FrameData::BandLeq(b) if ok(b) => Some((**b).clone()),
        _ => None,
    })
}

/// Every second of `p` reads `want`: none holds audio of both corrections.
fn all_read(p: &SplLogPage, want: f64) {
    assert!(!p.rows.is_empty());
    for r in &p.rows {
        let l = r.lzeq.0 + r.sensitivity.unwrap().0;
        assert!((l - want).abs() < 0.15, "second {}: {l} {want}", r.second);
    }
}

/// Everything the running meter says reads `want` alone. Frames sent before the last command
/// may still wait: the first whose Leq is `want` counts, which no sum over both levels
/// gets to in the few seconds a test meters.
fn figures(up: &mut Up, want: f64) {
    let is = |v: f64| (v - want).abs() < 0.2;
    let near = |v: f64, what: &str| assert!(is(v), "{what}: {v}, not {want}");
    let s = up.spl(|s| s.meta.lmin.is_finite() && s.meta.duration.0 > 1.0 && is(s.meta.leq));
    near(s.meta.lmax, "Lmax");
    near(s.meta.lmin, "Lmin");
    up.leq(|l| is(f64::from(l.leq[0])));
    band(up, |b| is(f64::from(b.leq[0])));
}

/// Curve on, off, and another one of the same mic: each time the interval, the windows,
/// the band Leq, the limits' states and the log start over and read the tone as the curve
/// now in force has it, nothing of the one before.
#[test]
fn another_mic_curve_starts_every_figure_and_the_log_over() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0)],
        &[row(1, "M30", CurveChoice::Off)],
    );
    let mut up = up("curve-another", dir, true);
    import(&mut up, "M30", "0°", CURVE);
    // The silence before the tone goes with a new log.
    up.c.ok(Command::SplLogNew { meas: M });
    up.c.ok(Command::MeasReset { meas: M });
    up.meter_to(4);
    all_read(&up.current(), PLAIN);
    figures(&mut up, PLAIN);
    assert_eq!(up.judgement(), LeqJudgement::Over);
    let plain = up.current();

    up.set_mic(row(1, "M30", label("0°")));
    assert_eq!(up.judgement(), LeqJudgement::Ok);
    up.meter_to(3);
    let before = up.log(SplLogWhich::Previous);
    assert_eq!(before.started_at, plain.started_at);
    all_read(&before, PLAIN);
    all_read(&up.current(), CORRECTED);
    figures(&mut up, CORRECTED);
    assert_eq!(up.judgement(), LeqJudgement::Ok);
    assert!(up.c.state().spl_logs[0].alarms.is_empty());

    // A steeper curve under the same name is another correction.
    import(&mut up, "M30", "0°", b"20 0\n1000 0\n8000 12\n24000 12\n");
    up.meter_to(3);
    all_read(&up.log(SplLogWhich::Previous), CORRECTED);
    all_read(&up.current(), PLAIN - 12.0);

    up.set_mic(row(1, "M30", CurveChoice::Off));
    up.meter_to(3);
    all_read(&up.current(), PLAIN);
    figures(&mut up, PLAIN);
    up.stop();
}

/// The curve picked again, renamed, imported anew from the same file, and one changed on
/// another input: the correction on the meter's input is the same, so nothing starts over.
#[test]
fn the_same_correction_carries_everything_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0)],
        &[
            row(0, "ECM", CurveChoice::Off),
            row(1, "M30", CurveChoice::NotChosen),
        ],
    );
    let mut up = up("curve-same", dir, true);
    import(&mut up, "M30", "0°", CURVE);
    import(&mut up, "ECM", "0°", CURVE);
    up.meter_to(3);
    let first = up.current().started_at;
    let long = up.spl(|s| s.meta.duration.0 > 3.0).meta.duration.0;

    up.set_mic(row(1, "M30", label("0°")));
    up.set_mic(row(0, "ECM", label("0°")));
    import(&mut up, "M30", "0°", CURVE);
    up.c.ok(Command::CalCurveRename {
        curve: MicCurveId {
            mic: "M30".into(),
            label: "0°".into(),
        },
        label: "on axis".into(),
    });
    let n = up.current().total;
    up.meter_to(n + 2);
    assert_eq!(up.current().started_at, first);
    assert!(up.spl(|_| true).meta.duration.0 > long);
    up.stop();
}

/// The log on disk says which correction its rows carry: after a restart the same one goes
/// on in it, and a curve chosen while the daemon was down starts a new one.
#[test]
fn a_restart_goes_on_in_the_log_only_under_the_same_curve() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0)],
        &[row(1, "M30", CurveChoice::Off)],
    );
    let mut a = up("curve-restart-a", dir, false);
    import(&mut a, "M30", "0°", CURVE);
    a.set_mic(row(1, "M30", label("0°")));
    a.meter_to(3);
    let first = a.current().started_at;
    a.stop();

    let mut b = up("curve-restart-b", dir, false);
    let n = b.current().total;
    assert!(n >= 3, "{n} rows read back");
    b.meter_to(n + 2);
    assert_eq!(b.current().started_at, first);
    b.stop();

    let path = dir.join("calibrations.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    json["inputs"] = serde_json::to_value([row(1, "M30", CurveChoice::Off)]).unwrap();
    std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    let mut c = up("curve-restart-c", dir, false);
    c.meter_to(2);
    assert_ne!(c.current().started_at, first);
    assert_eq!(c.log(SplLogWhich::Previous).started_at, first);
    c.stop();
}

/// A curve chosen while the meter is stopped ends its log when it starts.
#[test]
fn a_stopped_meter_gets_its_new_log_when_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0)],
        &[row(1, "M30", CurveChoice::Off)],
    );
    let mut up = up("curve-stopped", dir, false);
    import(&mut up, "M30", "0°", CURVE);
    up.meter_to(3);
    let first = up.current().started_at;
    up.c.ok(Command::MeasStop { meas: M });
    up.set_mic(row(1, "M30", label("0°")));
    assert_eq!(up.current().started_at, first);
    up.c.ok(Command::MeasStart { meas: M });
    up.meter_to(2);
    assert_ne!(up.current().started_at, first);
    assert_eq!(up.log(SplLogWhich::Previous).started_at, first);
    up.stop();
}
