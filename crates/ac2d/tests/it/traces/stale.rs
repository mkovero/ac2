//! A capture stores only a result the measurement is still renewing: once its reference
//! stops delivering, the averages it holds are refused with how old they are and why, a
//! stop and start leaves nothing from before to capture, and fresh audio makes it capture
//! again.

use super::*;

fn capture(c: &mut Client, name: &str) -> Result<ac2_proto::ReplyBody, ac2_proto::ProtoError> {
    c.call(Command::TraceCapture {
        meas: MeasId(1),
        name: name.into(),
        slot: None,
    })
}

const SILENT: &str = "the reference input is silent";

/// Refused for a silent reference: either nothing taken in since the stimulus stopped, or
/// what was (the fade-out) aged past the job's cadence.
#[track_caller]
fn refused_silent(c: &mut Client, name: &str) -> String {
    let e = capture(c, name).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let yet = format!("main: no result to capture yet ({SILENT})");
    let old = e
        .msg
        .starts_with("main: no current result to capture (the newest is ")
        && e.msg.ends_with(&format!(" s old: {SILENT})"));
    assert!(e.msg == yet || old, "{}", e.msg);
    e.msg
}

#[test]
fn a_starved_transfer_is_not_captured() {
    let mut r = rig("stale");
    let gain_db = 20.0 * f32::log10(ACOUSTIC_GAIN);
    r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "live".into(),
        slot: None,
    });

    // The reference goes silent: the job holds its averages and stops renewing them.
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    run(&mut r.d, 15.0);
    refused_silent(&mut r.c, "stale");
    // However often it is asked, at any later point.
    run(&mut r.d, 5.0);
    refused_silent(&mut r.c, "stale again");

    // Stopped, it keeps what it showed, which was already stale: still refused.
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    refused_silent(&mut r.c, "kept");

    // Started again, nothing from before is left; the reference is still silent.
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    let e = capture(&mut r.c, "restarted").unwrap_err();
    assert!(
        e.msg.starts_with("main: no result to capture yet"),
        "{}",
        e.msg
    );
    run(&mut r.d, 3.0);
    assert_eq!(
        capture(&mut r.c, "restarted").unwrap_err().msg,
        format!("main: no result to capture yet ({SILENT})")
    );

    // The stimulus back: fresh results capture again, of what plays now.
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    let t = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "fresh".into(),
        slot: None,
    });
    let d = data(&mut r.c, t.id);
    for i in band() {
        assert!((d.mag_db[i] - gain_db).abs() < 0.3, "{}", d.mag_db[i]);
    }
}
