//! The INPUTS section reads another rig's input as that rig declares and calibrates it.

use super::*;
use ac2_proto::model::CalStatus;

/// The INPUTS row naming `name`.
fn row<'a>(t: &'a str, name: &str) -> &'a str {
    t.lines()
        .skip_while(|l| !l.starts_with("INPUTS"))
        .find(|l| l.trim_start().starts_with(name))
        .unwrap_or_else(|| panic!("no row {name}: {t}"))
}

const PI_IN_1: &str = "ac2 on ac2pi-0ab1c6 in 1";

/// The pupu page with the Pi's input as the Pi declares and calibrates it.
fn pupu_with(setup: Option<InputKind>, cal: CalStatus, audio: RemoteAudio) -> State {
    let mut st = pupu();
    let i = &mut st.remote.inputs[0];
    i.setup = setup.map(|kind| InputSetup {
        channel: 0,
        kind,
        pair: None,
    });
    i.cal_status = cal;
    i.calibration = None;
    i.curve = None;
    i.audio = audio;
    st
}

#[test]
fn a_remote_line_input_reads_line_with_its_rigs_dbu() {
    let line = CalStatus::Line {
        calibrated_at: WallNs(NOW.0 - 3 * 3600 * S),
        dbu_fs: ac2_proto::units::Dbu(18.0),
    };
    let st = pupu_with(Some(InputKind::Line), line, RemoteAudio::Streaming);
    let t = page("pupu", &st, false);
    let r = row(&t, PI_IN_1);
    assert!(r.contains(" line "), "{r}");
    assert!(r.contains("full scale +18.0 dBu · 3 h ago"), "{r}");
    assert!(!r.contains("mic") && !r.contains("uncalibrated"), "{r}");
}

#[test]
fn a_remote_input_not_declared_or_not_heard_is_said_so() {
    let st = pupu_with(None, CalStatus::Uncalibrated, RemoteAudio::Streaming);
    let t = page("pupu", &st, false);
    let r = row(&t, PI_IN_1);
    assert!(r.contains("not declared on ac2 on ac2pi-0ab1c6"), "{r}");
    assert!(r.ends_with("dBFS"), "{r}");

    let st = pupu_with(None, CalStatus::Uncalibrated, RemoteAudio::Waiting);
    let t = page("pupu", &st, false);
    let r = row(&t, PI_IN_1);
    assert!(r.contains("not heard from ac2 on ac2pi-0ab1c6 yet"), "{r}");
    assert!(!r.contains("mic") && !r.contains("uncalibrated"), "{r}");
}

/// A remote mic on which its rig applies no curve says so, with its name.
#[test]
fn a_remote_mic_without_a_curve_says_none_is_applied() {
    let mic = InputKind::Mic {
        mic: Some("MM1 34804".into()),
        curve: CurveChoice::Off,
    };
    let st = pupu_with(Some(mic), CalStatus::Uncalibrated, RemoteAudio::Streaming);
    let t = page("pupu", &st, false);
    let r = row(&t, PI_IN_1);
    assert!(r.contains("mic MM1 34804"), "{r}");
    assert!(r.contains("no curve applied · uncalibrated"), "{r}");
}
