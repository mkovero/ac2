use super::*;
use ac2_proto::model::{InputKind, State};

#[test]
fn autosave_line() {
    const S: u64 = 1_000_000_000;
    let now = WallNs(1_000 * S);
    let a = |state, saved_at: Option<u64>| Autosave {
        state,
        saved_at: saved_at.map(WallNs),
        log_failures: Vec::new(),
        rig_logs_held: false,
    };
    assert_eq!(
        autosave(&a(AutosaveState::Off, None), now),
        "autosave     off"
    );
    assert_eq!(
        autosave(&a(AutosaveState::Saved, Some(400 * S)), now),
        "autosave     autosaved 10 min ago"
    );
    assert_eq!(
        autosave(&a(AutosaveState::Pending, None), now),
        "autosave     saving…"
    );
    let reason = "x".repeat(100);
    assert_eq!(
        autosave(
            &a(
                AutosaveState::Failed {
                    reason: reason.clone()
                },
                None
            ),
            now
        ),
        format!("autosave     FAILED: {reason}")
    );
    let held = "autosave folder of another format; move it away, restart ac2d";
    assert_eq!(
        autosave(
            &a(
                AutosaveState::OffThisRun {
                    reason: held.into()
                },
                None
            ),
            now
        ),
        format!("autosave     OFF FOR THIS RUN: {held}")
    );
}

#[test]
fn log_failure_lines() {
    use ac2_proto::model::{LogWriteFailure, MeterLog};
    const S: u64 = 1_000_000_000;
    let now = WallNs(1_000 * S);
    let mut a = Autosave {
        state: AutosaveState::Saved,
        saved_at: None,
        log_failures: Vec::new(),
        rig_logs_held: false,
    };
    assert!(log_failures(&a, &[], now).is_empty());
    a.log_failures.push(LogWriteFailure {
        meas: ac2_proto::units::MeasId(3),
        log: MeterLog::Bands,
        reason: "disk full".into(),
        since: WallNs(400 * S),
    });
    assert_eq!(
        log_failures(&a, &[], now),
        ["log          NOT SAVED: band log of measurement 3 not saved for 10 min: disk full"]
    );
}

/// A state whose stream takes pupu's input 2 as its only remote input, pupu declaring
/// `kind` on it (`None`: nothing) with calibration `cal`.
fn with_remote(
    kind: Option<InputKind>,
    cal: CalStatus,
    audio: ac2_proto::model::RemoteAudio,
) -> State {
    use ac2_proto::model::{InputSetup, REMOTE_BASE, RemoteInput};
    let mut s = ac2_proto::samples::state();
    s.inputs.clear();
    s.pairs.clear();
    let o = s
        .stream
        .open
        .as_mut()
        .expect("the sample state has a stream");
    o.config.remote_inputs = vec![RemoteInput {
        slot: 0,
        rig: ac2_proto::units::RigId(7),
        rig_name: "pupu".into(),
        channel: 1,
    }];
    o.config.input_channels = vec![0, REMOTE_BASE];
    let mut r = s
        .remote
        .inputs
        .first()
        .cloned()
        .expect("a sample remote input");
    r.slot = 0;
    r.audio = audio;
    r.setup = kind.map(|kind| InputSetup {
        channel: 1,
        kind,
        pair: None,
    });
    r.cal_status = cal;
    r.calibration = None;
    r.curve = None;
    s.remote.inputs = vec![r];
    s.remote.rigs.clear();
    s
}

/// The `stream inputs` line of the remote input, and its JSON row.
fn remote_row(s: &State, now: WallNs) -> (String, serde_json::Value) {
    let text = inputs(s, now);
    let line = text.lines().last().expect("lines").to_owned();
    let json = inputs_json(s).as_array().expect("rows").last().cloned();
    (line, json.expect("a row"))
}

/// Another rig's input prints as that rig declares and calibrates it: a line input as
/// line with its dBu calibration, a calibrated mic calibrated, an undeclared one said so;
/// never this rig's default "mic · uncalibrated".
#[test]
fn a_remote_input_prints_its_rigs_kind_and_calibration() {
    use ac2_proto::model::RemoteAudio;
    const H: u64 = 3_600_000_000_000;
    let now = WallNs(3 * H);
    let line = CalStatus::Line {
        calibrated_at: WallNs(H),
        dbu_fs: ac2_proto::units::Dbu(18.0),
    };
    let s = with_remote(Some(InputKind::Line), line, RemoteAudio::Streaming);
    let (l, j) = remote_row(&s, now);
    assert_eq!(
        l,
        "in pupu in 2 · line · dBu · full scale +18.0 dBu · 2 h ago"
    );
    assert!(!l.contains("mic"), "{l}");
    assert_eq!(j["remote"], "pupu:2");
    assert_eq!(j["kind"]["type"], "line", "{j}");
    assert_eq!(j["cal"]["type"], "line", "{j}");

    let s = with_remote(
        Some(InputKind::Line),
        CalStatus::Uncalibrated,
        RemoteAudio::Streaming,
    );
    assert_eq!(remote_row(&s, now).0, "in pupu in 2 · line · dBFS");

    let verified = CalStatus::Verified {
        calibrated_at: WallNs(H),
        basis: ac2_proto::model::CalBasis::Acoustic {
            calibrator_level: ac2_proto::units::DbSpl(94.0),
        },
    };
    let mic = InputKind::Mic {
        mic: Some("MM1 34804".into()),
        curve: ac2_proto::model::CurveChoice::Off,
    };
    let s = with_remote(Some(mic), verified, RemoteAudio::Streaming);
    let (l, j) = remote_row(&s, now);
    // That rig applies no curve on its mic: said so, not read as no mic.
    assert!(
        l.starts_with("in pupu in 2 · mic MM1 34804 · no curve applied · "),
        "{l}"
    );
    assert!(!l.contains("uncalibrated"), "{l}");
    assert_eq!(j["mic"], "MM1 34804");
    assert_eq!(j["curve_text"], "no curve applied", "{j}");
    assert_eq!(j["cal"]["type"], "verified", "{j}");

    let s = with_remote(None, CalStatus::Uncalibrated, RemoteAudio::Streaming);
    let (l, j) = remote_row(&s, now);
    assert_eq!(l, "in pupu in 2 · not declared on pupu · dBFS");
    assert_eq!(j["kind"], serde_json::Value::Null, "{j}");

    let s = with_remote(None, CalStatus::Uncalibrated, RemoteAudio::Waiting);
    let (l, _) = remote_row(&s, now);
    assert_eq!(l, "in pupu in 2 · not heard from pupu yet · —");
}

/// A remote stream channel the stream does not carry names no rig: it is not in the audio
/// I/O, and nothing of any rig's setup is claimed for it.
#[test]
fn a_remote_channel_not_in_the_stream_names_no_rig() {
    use ac2_proto::model::{REMOTE_BASE, RemoteAudio};
    let mut s = with_remote(
        Some(InputKind::Line),
        CalStatus::Uncalibrated,
        RemoteAudio::Streaming,
    );
    if let Some(o) = s.stream.open.as_mut() {
        o.config.input_channels.push(REMOTE_BASE + 1);
    }
    let (l, j) = remote_row(&s, WallNs(0));
    assert_eq!(l, "in remote input 2 · not in the audio I/O · —");
    assert!(!l.contains("its rig") && !l.contains("pupu"), "{l}");
    assert_eq!(j["kind"], serde_json::Value::Null, "{j}");
}

/// A pair with a side on another rig: each side's kind as its rig declares it, the remote
/// side named by its rig.
#[test]
fn a_pair_with_a_remote_side_reads_each_sides_kind() {
    use ac2_proto::model::{REMOTE_BASE, RemoteAudio};
    let mut s = with_remote(
        Some(InputKind::Line),
        CalStatus::Uncalibrated,
        RemoteAudio::Streaming,
    );
    s.inputs = vec![ac2_proto::model::InputSetup {
        channel: 0,
        kind: InputKind::Digital,
        pair: None,
    }];
    s.pairs = vec![ac2_proto::model::Pair {
        left: 0,
        right: REMOTE_BASE,
        name: None,
    }];
    let text = inputs(&s, WallNs(0));
    assert_eq!(text, "in 1 + pupu in 2 · L digital · R line · pair · dBFS");
}
