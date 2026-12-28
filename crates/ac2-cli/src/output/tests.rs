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

/// Another rig's output taken as a remote input is named in JSON as the CLI takes it.
#[test]
fn a_remote_output_source_is_named_rig_out_n_in_json() {
    use ac2_proto::model::RemoteAudio;
    let mut s = with_remote(None, CalStatus::Uncalibrated, RemoteAudio::Streaming);
    if let Some(o) = s.stream.open.as_mut() {
        o.config.remote_inputs[0].channel = ac2_proto::model::OUT_BASE + 5;
    }
    let (_, j) = remote_row(&s, WallNs(0));
    assert_eq!(j["remote"], "pupu:out6", "{j}");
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

/// `stream status` ends the output line with the stimulus outputs and the loopback route,
/// and says each remote input as `status` does under its rig.
#[test]
fn stream_status_names_stimulus_outputs_and_each_remote_input() {
    let st = ac2_proto::samples::state();
    let t = stream(&st.stream, Some(&st));
    assert!(
        t.contains("output hw:UMC1820 × 2 · stimulus Main L · loopback out 2 → in 1\n"),
        "{t}"
    );
    let mut st = with_remote(
        Some(InputKind::Line),
        CalStatus::Uncalibrated,
        ac2_proto::model::RemoteAudio::Streaming,
    );
    let mut rig = ac2_proto::samples::state()
        .remote
        .rigs
        .first()
        .cloned()
        .expect("a sample rig");
    rig.rig = ac2_proto::units::RigId(7);
    rig.link = ac2_proto::model::RemoteLink::Up;
    rig.name = "pupu".into();
    st.remote.rigs = vec![rig];
    let o = st.stream.open.as_mut().expect("open");
    o.config.stimulus_outputs.clear();
    o.config.loopback = None;
    let t = stream(&st.stream, Some(&st));
    assert!(t.contains("× 2 · no stimulus output\n"), "{t}");
    let remote: Vec<_> = t.lines().filter(|l| l.starts_with("  remote ")).collect();
    assert_eq!(remote.len(), 1, "{t}");
    assert!(remote[0].starts_with("  remote pupu in 2 "), "{t}");
    // Without the state (`stream open`): numbers, and no remote lines.
    assert!(!stream(&st.stream, None).contains("remote"), "{t}");
}

/// `trace show` dates a trace in UTC to the second.
#[test]
fn trace_show_dates_the_trace() {
    let mut t = ac2_proto::samples::state().traces[0].clone();
    t.created_at = WallNs(1_797_185_512_000_000_000);
    let text = trace_meta(&t);
    assert!(
        text.contains("\n  created     2026-12-13 18:11:52 UTC"),
        "{text}"
    );
}

/// `trace show` names the mic of each crosstalk input beside the trace's own.
#[test]
fn trace_show_names_the_crosstalk_inputs_mics() {
    let s = ac2_proto::samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ac2_proto::ReplyBody::TraceData(d)) => d.sweep,
            _ => None,
        })
        .expect("a sweep's data");
    let text = crosstalk_mics(&s);
    let lines: Vec<_> = text.lines().skip(1).collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].starts_with("  crosstalk   Input 3: mic M30 #1235 (curve ")
            && lines[0].contains("applied after capture, 0 dB at 1000 Hz"),
        "{text}"
    );
    assert_eq!(
        lines[1],
        "  crosstalk   pupu in 6: mic — (not corrected for this input's mic)"
    );
}

/// `trace show` reads a captured spectrum's band level as the plate does; one taken of an
/// input of digital silence, at the frame's floor, reads no value, not −400 dB SPL.
#[test]
fn trace_show_reads_a_silent_capture_as_no_value() {
    let mut t = ac2_proto::samples::state().traces[1].clone();
    let text = trace_meta(&t);
    assert!(
        text.contains("\n  level       20 Hz – 20 kHz  31.2 dB SPL\n"),
        "{text}"
    );
    let floor = ac2_proto::frame::NOISE_DB_MIN;
    if let Some(sc) = t.spectrum.as_deref_mut() {
        sc.noise = Some(ac2_proto::frame::SpecNoise {
            reading: ac2_proto::frame::NoiseReading::Read { level: floor },
            ..sc.noise.expect("band levels")
        });
    }
    let text = trace_meta(&t);
    assert!(
        text.contains("\n  level       20 Hz – 20 kHz  —\n"),
        "{text}"
    );
}

#[test]
fn a_line_names_an_output_source_by_its_name_alone() {
    use ac2_proto::model::{OUT_BASE, REMOTE_BASE, RemoteInput};
    let remote = [
        RemoteInput {
            slot: 0,
            rig: ac2_proto::units::RigId(7),
            rig_name: "ketunkolo".into(),
            channel: OUT_BASE + 1,
        },
        RemoteInput {
            slot: 1,
            rig: ac2_proto::units::RigId(7),
            rig_name: "ketunkolo".into(),
            channel: 0,
        },
    ];
    let names = StreamInputNames::new(&remote, None);
    assert_eq!(input_label(&names, 1), "in 2");
    assert_eq!(input_label(&names, OUT_BASE + 5), "out 6");
    assert_eq!(input_label(&names, REMOTE_BASE), "ketunkolo out 2");
    assert_eq!(input_label(&names, REMOTE_BASE + 1), "in ketunkolo in 1");
}

/// Under a sweep nothing reads as measured now: the state says so, the offset and the drift
/// are named as from before, and no reference is offered.
#[test]
fn timing_under_a_sweep_names_what_is_from_before() {
    let mut t = ac2_proto::samples::state().timing;
    t.state = TimingState::Sweeping;
    t.internal_reference = false;
    assert_eq!(
        timing(&t, Some(48_000)),
        "timing   not measured while a sweep plays\n\
         offset   312 samples (6.50 ms), from before the sweep\n\
         drift    +0.40 ppm over 30.0 s, from before the sweep\n\
         reference none while a sweep plays"
    );
    t.last_lock = None;
    t.drift = None;
    assert_eq!(
        timing(&t, None),
        "timing   not measured while a sweep plays\nreference none while a sweep plays"
    );
}

/// A transfer measurement's delay, and beside it the one without the device latency the
/// backend states where the daemon gives it, in the line and in the table alike.
#[test]
fn a_delay_reads_raw_and_without_the_stated_device_latency() {
    let s = ac2_proto::samples::state();
    let mut d = s.delays.first().cloned().expect("a sample delay");
    let m = s
        .measurements
        .iter()
        .find(|m| m.id == d.meas)
        .expect("its measurement");
    let text = measurement(m, Some(&d), Some(&s));
    let both = "delay 12.50 ms (+0.005 ms from arrival) · 600.25 samples · 4.50 ms without \
                stated device latency, tracking";
    assert!(text.contains(both), "{text}");
    let table = measurements(&s);
    assert!(table.contains("4.50 ms without"), "{table}");
    d.without_stated_latency = None;
    let text = measurement(m, Some(&d), Some(&s));
    assert!(text.contains("600.25 samples, tracking"), "{text}");
}

/// A measurement whose stream's audio stopped does not read `running` in the list or in its
/// own line; one that was stopped says that, whatever the audio does.
#[test]
fn a_measurement_row_says_that_the_audio_stopped() {
    let mut s = ac2_proto::samples::state();
    assert!(s.stream.stopped.is_some(), "the sample's audio stopped");
    s.measurements.truncate(1);
    s.measurements[0].running = true;
    let row = |s: &State| {
        let line = measurement(&s.measurements[0], None, Some(s));
        (measurements(s), line)
    };
    let (table, line) = row(&s);
    assert!(table.contains(" audio stopped "), "{table}");
    assert!(line.contains("  audio stopped"), "{line}");
    assert!(!table.contains("running") && !line.contains("running"));
    s.measurements[0].running = false;
    let (table, line) = row(&s);
    assert!(
        table.contains(" stopped ") && !table.contains("audio"),
        "{table}"
    );
    assert!(
        line.contains("  stopped") && !line.contains("audio"),
        "{line}"
    );
    s.measurements[0].running = true;
    s.stream.stopped = None;
    let (table, line) = row(&s);
    assert!(table.contains(" running "), "{table}");
    assert!(line.contains("  running"), "{line}");
}
