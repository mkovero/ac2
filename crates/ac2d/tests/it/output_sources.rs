//! An output opened as a source (`docs/design/remote-outputs.md`): stream channel
//! `OUT_BASE + n` carries exactly what the stream hands output `n`, so a zero-delay cable
//! from that output reads the same samples and a transfer against it reads 0 dB, 0 delay;
//! what an output source cannot be is refused with its reason; a resumed stream and a
//! loaded session keep it, and a session loaded over a stream lacking one its measurements
//! read adds it; a replay and a paired rig take it as an input; a run referenced
//! to it must play on its output, as one referenced to the loopback's input must.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::resume::{daemon, on_disk, opened, resume};
use crate::sessions::{named, save};

use std::path::Path;
use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::frame::ValidityMask;
use ac2_proto::model::*;
use ac2_proto::units::{Dbfs, MeasId, Seconds, Volts};
use ac2_proto::{Command, DelayFindArgs, ErrorCode, ErrorDetail, OutputSourceRefusal};
use ac2_traces::raw::{self, WavReader};
use ac2d::Daemon;
use common::*;

/// Out 2 (zero-based 1) is the output opened as a source.
const OUT: u16 = 1;
const SOURCE: u16 = OUT_BASE + OUT;

/// Out 2 cabled to in 1 without delay or noise: in 1 reads exactly what left out 2.
fn cabled_rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 3,
        paths: vec![FakePath::loopback(OUT, 0, 0)],
        ..FakeConfig::default()
    })
    .unwrap()
}

/// In 1, in 2 and out 2 as a source.
fn with_source() -> StreamConfig {
    let mut s = stream(false);
    s.input_channels = vec![0, 1, SOURCE];
    s
}

fn pink_on_out() -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![OUT],
    }
}

fn source_tf() -> MeasConfig {
    let mut m = transfer("out 2 → in 1");
    let MeasKind::Transfer { config } = &mut m.kind else {
        unreachable!()
    };
    config.reference_input = SOURCE;
    config.measurement_input = 0;
    m
}

fn refusal(e: &ac2_proto::ProtoError) -> Option<(u16, OutputSourceRefusal)> {
    match e.detail {
        Some(ErrorDetail::OutputSource { output, refusal }) => Some((output, refusal)),
        _ => None,
    }
}

/// Every frame of `name`'s file, as rows of its channels.
fn frames(dir: &Path, name: &str) -> Vec<Vec<f32>> {
    let mut r = WavReader::open(&raw::audio_path(dir, name)).unwrap();
    let ch = usize::from(r.info().channels);
    let n = r.info().frames as usize;
    let mut all = vec![0.0f32; n * ch];
    let mut got = 0;
    while got < n {
        let k = r.read(&mut all[got * ch..]).unwrap();
        assert!(k > 0);
        got += k;
    }
    all.chunks(ch).map(<[f32]>::to_vec).collect()
}

#[test]
fn an_output_source_carries_what_the_output_plays() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let mut cfg = config(backend.clone(), inproc(&unique("out-source")));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.recording_dir = Some(dir.path().to_owned());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: with_source(),
    });
    let open = c.state().stream.open.unwrap();
    assert_eq!(open.config.input_channels, vec![0, 1, SOURCE]);
    c.ok(Command::MeasCreate {
        config: source_tf(),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = c.acquire();
    c.arm_fire(tok, pink_on_out());
    let mut d = driver(&backend);
    run(&mut d, 0.2);
    c.ok(Command::RecStart {
        request: RecordRequest {
            inputs: vec![SOURCE, 0, 1],
            name: Some("source".into()),
            max_duration: Seconds(0.5),
            max_bytes: None,
        },
    });
    for _ in 0..4 {
        crate::transfer::run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    let f = crate::transfer::run_tf(&mut d, &sub, 0.5, 0);
    let t = crate::transfer::tf(&f);
    let cols: Vec<usize> = (0..t.mag.len())
        .filter(|&i| (100.0..=10_000.0).contains(&tf_freq(i)))
        .filter(|&i| t.validity[i] == ValidityMask::NONE)
        .collect();
    assert!(cols.len() > 200, "settled columns: {}", cols.len());
    for &i in &cols {
        let at = tf_freq(i);
        assert!(t.mag[i].abs() < 0.01, "mag at {at:.0} Hz: {}", t.mag[i]);
        assert!(
            t.phase[i].abs() < 0.1,
            "phase at {at:.0} Hz: {}",
            t.phase[i]
        );
        assert!(t.coh[i] > 0.999, "coherence at {at:.0} Hz: {}", t.coh[i]);
    }
    let found = c.delay_finding(Command::DelayFind(DelayFindArgs {
        meas: MeasId(1),
        band: FinderBand::Full,
        observation: None,
    }));
    let DelayOutcome::Accepted { first, .. } = found.outcome else {
        panic!("{found:?}");
    };
    assert!(first.delay.0.abs() < 0.5 / f64::from(FS), "{found:?}");

    // The recorded source column is in 1's, sample for sample, and not silence.
    run(&mut d, 0.6);
    let rows = frames(dir.path(), "source");
    assert!(rows.len() >= usize::try_from(FS / 4).unwrap());
    assert!(rows.iter().any(|r| r[0] != 0.0));
    for (k, r) in rows.iter().enumerate() {
        assert_eq!(r[0].to_bits(), r[1].to_bits(), "frame {k}: {r:?}");
    }

    // A replay opens no outputs: the recorded source column is an input after the device's.
    let replay = c.stream(Command::StreamReplay {
        recording: RecordingRef::Name {
            name: "source".into(),
        },
        pace: ReplayPace::Fast,
    });
    let open = replay.open.unwrap();
    assert_eq!(open.config.output_channels, 0);
    assert_eq!(open.config.input_channels, vec![2, 0, 1]);
    h.shutdown();
}

/// Spare inputs are device inputs: an output source is captured after them, and still
/// carries exactly what its output plays.
#[test]
fn an_output_source_beside_spare_inputs() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let mut cfg = config(backend.clone(), inproc(&unique("out-source-spare")));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.recording_dir = Some(dir.path().to_owned());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let mut s = with_source();
    s.spare_inputs = 1;
    s.input_channels = vec![0, 2, SOURCE];
    c.ok(Command::StreamOpen { config: s });
    assert_eq!(
        c.state().stream.open.unwrap().config.input_channels,
        vec![0, 2, SOURCE]
    );
    let tok = c.acquire();
    c.arm_fire(tok, pink_on_out());
    let mut d = driver(&backend);
    run(&mut d, 0.2);
    c.ok(Command::RecStart {
        request: RecordRequest {
            inputs: vec![SOURCE, 0, 2],
            name: Some("spare".into()),
            max_duration: Seconds(0.25),
            max_bytes: None,
        },
    });
    run(&mut d, 0.4);
    let rows = frames(dir.path(), "spare");
    assert!(!rows.is_empty());
    assert!(rows.iter().any(|r| r[0] != 0.0));
    for (k, r) in rows.iter().enumerate() {
        assert_eq!(r[0].to_bits(), r[1].to_bits(), "frame {k}: {r:?}");
        assert_eq!(r[2], 0.0, "frame {k}: {r:?}");
    }
    h.shutdown();
}

#[test]
fn what_an_output_source_cannot_be_is_refused() {
    init_log();
    let backend = cabled_rig();
    let h = Daemon::start(config(backend, inproc(&unique("out-source-refusals")))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let open = |c: &mut Client, s: StreamConfig| c.call(Command::StreamOpen { config: s });

    // Not one of the stream's outputs.
    let mut s = with_source();
    s.input_channels.push(OUT_BASE + 2);
    let e = open(&mut c, s).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid);
    assert_eq!(
        refusal(&e),
        Some((2, OutputSourceRefusal::NotAnOutput)),
        "{e:?}"
    );
    // The loopback input.
    let mut s = with_source();
    s.loopback = Some(LoopbackRoute {
        output: OUT,
        input: SOURCE,
    });
    let e = open(&mut c, s).unwrap_err();
    assert_eq!(
        refusal(&e),
        Some((OUT, OutputSourceRefusal::Loopback)),
        "{e:?}"
    );
    // Alone: an output source never paces the stream.
    let mut s = with_source();
    s.input_channels = vec![SOURCE];
    let e = open(&mut c, s).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid);
    assert!(e.msg.contains("paces the stream"), "{e:?}");
    assert!(c.state().stream.open.is_none());

    c.ok(Command::StreamOpen {
        config: with_source(),
    });
    let not_input = Some((OUT, OutputSourceRefusal::NotAnInput));
    // No input setup: a mic on it is refused.
    let e = c
        .call(Command::StreamInputs {
            inputs: vec![InputSetup {
                channel: SOURCE,
                kind: InputKind::Mic {
                    mic: None,
                    curve: CurveChoice::Off,
                },
                pair: None,
            }],
            pairs: Vec::new(),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert_eq!(refusal(&e), not_input, "{e:?}");
    // No SPL meter on it.
    let e = c
        .call(Command::MeasCreate {
            config: spl("spl", SOURCE),
        })
        .unwrap_err();
    assert_eq!(refusal(&e), not_input, "{e:?}");
    // No calibration.
    let e = c
        .call(Command::CalLine {
            channel: SOURCE,
            volts: Volts(1.0),
        })
        .unwrap_err();
    assert_eq!(refusal(&e), not_input, "{e:?}");

    // A reopen adds an output source and another removes it.
    let mut s = with_source();
    s.input_channels.push(OUT_BASE);
    c.ok(Command::StreamOpen { config: s });
    assert_eq!(
        c.state().stream.open.unwrap().config.input_channels,
        vec![0, 1, SOURCE, OUT_BASE]
    );
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    assert_eq!(
        c.state().stream.open.unwrap().config.input_channels,
        vec![0, 1]
    );
    h.shutdown();
}

/// A paired rig takes an output this rig opened as a source as a remote input; it is no
/// more a microphone there than here.
#[test]
fn a_paired_rig_takes_an_opened_output_source() {
    use crate::remote_inputs::{Paired, paired, remote, wait_remote};
    let Paired {
        _dir,
        a,
        b,
        mut ca,
        mut cb,
        ..
    } = paired();
    let b_id = remote(&mut ca).peers[0].rig;
    cb.ok(Command::StreamOpen {
        config: with_source(),
    });
    let take = StreamConfig {
        input_channels: vec![0, REMOTE_BASE],
        remote_inputs: vec![RemoteInput {
            slot: 0,
            rig: b_id,
            rig_name: "rig-b".into(),
            channel: SOURCE,
        }],
        ..stream(false)
    };
    // Rig A refuses the source until it has read rig B's reopened stream; any other
    // refusal is the failure itself.
    let t0 = std::time::Instant::now();
    while let Err(e) = ca.call(Command::StreamOpen {
        config: take.clone(),
    }) {
        let not_known_yet = e.code == ErrorCode::Refused
            && e.msg == format!("rig-b does not capture out {} (open it there)", OUT + 1);
        assert!(not_known_yet, "{e:?}");
        assert!(t0.elapsed() < Duration::from_secs(20), "{e:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
    wait_remote(&mut ca, "rig-b's out 2 streaming", |r| {
        r.inputs.first().map(|i| i.audio) == Some(RemoteAudio::Streaming)
    });
    let e = ca
        .call(Command::MeasCreate {
            config: spl("spl", REMOTE_BASE),
        })
        .unwrap_err();
    assert_eq!(
        refusal(&e),
        Some((OUT, OutputSourceRefusal::NotAnInput)),
        "{e:?}"
    );
    a.shutdown();
    b.shutdown();
}

/// A stream resumed at the next start opens its output source again, and a saved session
/// whose transfer is referenced to it loads with that reference.
#[test]
fn a_resumed_stream_and_a_loaded_session_keep_it() {
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let h = Daemon::start(daemon(
        "out-source-keep",
        dir.path(),
        backend.clone(),
        false,
    ))
    .unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: with_source(),
    });
    c.ok(Command::MeasCreate {
        config: source_tf(),
    });
    save(&mut c, "source", false).unwrap();
    assert_eq!(
        on_disk(dir.path()).unwrap().input_channels,
        vec![0, 1, SOURCE]
    );
    h.shutdown();

    let h = Daemon::start(daemon("out-source-keep-2", dir.path(), backend, false)).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let open = opened(&mut c, "the stream resumed");
    assert_eq!(open.config.input_channels, vec![0, 1, SOURCE]);
    c.ok(Command::FileNew { discard: true });
    c.ok(Command::FileLoad {
        session: named("source"),
        discard: true,
    });
    let st = c.state();
    let [m] = st.measurements.as_slice() else {
        panic!("{:?}", st.measurements);
    };
    assert_eq!(m.config, source_tf());
    h.shutdown();
}

/// A transfer referenced to output `out` (zero-based) against in 1.
fn tf_off(out: u16) -> MeasConfig {
    let mut m = source_tf();
    let MeasKind::Transfer { config } = &mut m.kind else {
        unreachable!()
    };
    config.reference_input = OUT_BASE + out;
    m
}

/// Saves a session of one measurement, `meas`, as `name`.
fn save_one(c: &mut Client, name: &str, meas: MeasConfig) {
    c.ok(Command::FileNew { discard: true });
    c.ok(Command::MeasCreate { config: meas });
    save(c, name, false).unwrap();
}

/// Loads session `name`; returns the stream's inputs after it and the load's warnings.
fn load_inputs(c: &mut Client, name: &str) -> (Vec<u16>, Vec<ac2_proto::Warning>) {
    let id = c.next_id();
    let r = c.call_req(ac2_proto::Request::new(
        id,
        Command::FileLoad {
            session: named(name),
            discard: true,
        },
    ));
    assert!(r.result.is_ok(), "{:?}", r.result);
    (
        c.state().stream.open.unwrap().config.input_channels,
        r.warnings,
    )
}

/// A loaded session whose transfer reads an output the open stream does not take as a
/// source adds it to the stream, and the transfer runs on it. An output the stream does not
/// have, the loopback's output and one taken already leave the stream's inputs as they were.
#[test]
fn a_loaded_session_adds_the_output_sources_it_reads() {
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let h = Daemon::start(daemon(
        "out-source-load",
        dir.path(),
        backend.clone(),
        false,
    ))
    .unwrap();
    let (mut c, sub) = connect(&h, &[b"d/"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    save_one(&mut c, "out2", source_tf());
    save_one(&mut c, "out3", tf_off(2));
    save_one(&mut c, "out1", tf_off(0));

    // Out 3: the stream opens two outputs. The reply says so.
    use ac2_proto::{SourceNotCaptured, Warning};
    let not = |output, why| Warning::OutputSourceNotCaptured { output, why };
    assert_eq!(
        load_inputs(&mut c, "out3"),
        (vec![0, 1], vec![not(2, SourceNotCaptured::NotAnOutput)])
    );
    // Out 1 is the loopback's output.
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    assert_eq!(
        load_inputs(&mut c, "out1"),
        (vec![0, 1], vec![not(0, SourceNotCaptured::LoopbackOutput)])
    );

    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    assert_eq!(
        load_inputs(&mut c, "out2"),
        (
            vec![0, 1, SOURCE],
            vec![Warning::OutputSourceAdded { output: 1 }]
        )
    );
    // Taken already: not taken twice, and nothing to say.
    assert_eq!(load_inputs(&mut c, "out2"), (vec![0, 1, SOURCE], vec![]));

    let st = c.state();
    let [m] = st.measurements.as_slice() else {
        panic!("{:?}", st.measurements);
    };
    assert_eq!(m.config, source_tf());
    c.ok(Command::MeasStart { meas: m.id });
    let tok = c.acquire();
    c.arm_fire(tok, pink_on_out());
    let mut d = driver(&backend);
    let mut f = crate::transfer::run_tf(&mut d, &sub, 0.5, 0);
    for _ in 0..4 {
        c.ok(Command::GenRefresh { lease_token: tok });
        f = crate::transfer::run_tf(&mut d, &sub, 0.5, 0);
    }
    // The cable from out 2 to in 1 reads 0 dB against out 2.
    let t = crate::transfer::tf(&f);
    let cols: Vec<usize> = (0..t.mag.len())
        .filter(|&i| (100.0..=10_000.0).contains(&tf_freq(i)))
        .filter(|&i| t.validity[i] == ValidityMask::NONE)
        .collect();
    assert!(cols.len() > 200, "settled columns: {}", cols.len());
    assert!(cols.iter().all(|&i| t.mag[i].abs() < 0.01));
    h.shutdown();
}

/// Inputs and outputs on two devices (the fake's `Split`): no sample index is common to
/// both, so a loaded session's output source is not added, and the reply says why. The
/// stream stays as it was and keeps running.
#[test]
fn a_loaded_session_on_separate_callbacks_adds_no_output_source() {
    use ac2_audio::fake::{FAKE_INPUT_ID, FAKE_OUTPUT_ID, FakeEndpoints};
    use ac2_proto::{SourceNotCaptured, Warning};
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new(FakeConfig {
        endpoints: FakeEndpoints::Split,
        ..cabled_rig().config().clone()
    })
    .unwrap();
    let h = Daemon::start(daemon("out-source-split", dir.path(), backend, false)).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let id = |s: &str| DeviceSelector::Id {
        id: DeviceId(s.into()),
    };
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_device: id(FAKE_INPUT_ID),
            output_device: id(FAKE_OUTPUT_ID),
            ..stream(false)
        },
    });
    save_one(&mut c, "out2", source_tf());
    assert_eq!(
        load_inputs(&mut c, "out2"),
        (
            vec![0, 1],
            vec![Warning::OutputSourceNotCaptured {
                output: OUT,
                why: SourceNotCaptured::SeparateClocks,
            }]
        )
    );
    assert!(c.state().stream.stopped.is_none());
    h.shutdown();
}

/// A load whose reopen fails says no source was added: the stopped stream takes it into the
/// configuration it is being reopened with. A load while the audio is stopped does the
/// same, and the stream that comes back captures it.
#[test]
fn a_load_with_the_audio_stopped_takes_its_output_source_into_the_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let h = Daemon::start(daemon(
        "out-source-stopped",
        dir.path(),
        backend.clone(),
        false,
    ))
    .unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    save_one(&mut c, "out2", source_tf());
    save_one(&mut c, "out3", tf_off(2));
    save_one(&mut c, "plain", transfer("in 1 → in 2"));
    c.ok(Command::FileNew { discard: true });

    // The reopen fails: nothing said, the stopped stream shows the source.
    backend.vanish(None);
    assert_eq!(load_inputs(&mut c, "out2"), (vec![0, 1, SOURCE], vec![]));
    assert!(c.state().stream.stopped.is_some());
    backend.restore();
    assert_eq!(back(&mut c), vec![0, 1, SOURCE]);

    // Stopped without it, then a load while stopped.
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    backend.vanish(None);
    assert_eq!(load_inputs(&mut c, "plain"), (vec![0, 1], vec![]));
    assert!(c.state().stream.stopped.is_some());
    // What the stopped stream could not take is refused by it as by a running one.
    assert_eq!(
        load_inputs(&mut c, "out3"),
        (
            vec![0, 1],
            vec![ac2_proto::Warning::OutputSourceNotCaptured {
                output: 2,
                why: ac2_proto::SourceNotCaptured::NotAnOutput
            }]
        )
    );
    assert_eq!(load_inputs(&mut c, "out2"), (vec![0, 1, SOURCE], vec![]));
    backend.restore();
    assert_eq!(back(&mut c), vec![0, 1, SOURCE]);
    h.shutdown();
}

/// A load while a reopen attempt is under way (the open blocked behind a hung host): the
/// stream that comes back has the output source the session reads, in an epoch newer than
/// the loaded state's, not the attempt's own from before the load.
#[test]
fn a_load_during_a_reopen_attempt_keeps_its_output_source() {
    let dir = tempfile::tempdir().unwrap();
    let backend = cabled_rig();
    let h = Daemon::start(daemon(
        "out-source-opening",
        dir.path(),
        backend.clone(),
        false,
    ))
    .unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    save_one(&mut c, "out2", source_tf());
    save_one(&mut c, "plain", transfer("in 1 → in 2"));
    backend.vanish(None);
    assert_eq!(load_inputs(&mut c, "plain"), (vec![0, 1], vec![]));
    backend.stall(None);
    crate::resume::until(&mut c, "an attempt under way", |st| {
        st.stream
            .stopped
            .as_ref()
            .is_some_and(|s| matches!(s.recovery, Recovery::Opening { .. }))
    });
    assert_eq!(load_inputs(&mut c, "out2"), (vec![0, 1, SOURCE], vec![]));
    let loaded = c.state().stream.epoch;
    backend.restore();
    assert_eq!(back(&mut c), vec![0, 1, SOURCE]);
    assert!(c.state().stream.epoch > loaded);
    h.shutdown();
}

/// The inputs of the stream once its audio runs again.
fn back(c: &mut Client) -> Vec<u16> {
    let st = crate::resume::until(c, "the stream back", |st| {
        st.stream.open.is_some() && st.stream.stopped.is_none()
    });
    st.stream.open.unwrap().config.input_channels
}

fn not_played(e: &ac2_proto::ProtoError) {
    assert_eq!(
        (e.code, &e.detail),
        (
            ErrorCode::Refused,
            &Some(ErrorDetail::ReferenceNotPlayed { output: OUT })
        ),
        "{e:?}"
    );
}

/// A sweep referenced to out 2 plays on out 2 or is refused at the arm; played, the cable's
/// response against it reads flat at 0 dB. A level-steps or dynamics run off out 2 is refused
/// at its arm.
#[test]
fn a_run_referenced_to_an_output_source_plays_on_that_output() {
    use crate::sweep::{LEVEL, arm, create, request, run_until, start};
    init_log();
    let backend = cabled_rig();
    let h = Daemon::start(config(backend.clone(), inproc(&unique("out-source-run")))).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    c.ok(Command::StreamOpen {
        config: with_source(),
    });
    let token = c.acquire();
    let off = SweepConfig {
        reference_input: SOURCE,
        measurement_inputs: vec![0],
        outputs: vec![0],
        ..request(LEVEL)
    };
    let unheard = create(&mut c, "unheard", off.clone());
    not_played(&c.call(arm_meas_cmd(token, unheard)).unwrap_err());
    assert!(!c.state().generator.armed_or_firing());

    let heard = create(
        &mut c,
        "heard",
        SweepConfig {
            outputs: vec![OUT],
            ..off
        },
    );
    arm(&mut c, token, heard);
    let mut d = driver(&backend);
    let r = start(&mut c, token, heard);
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("sweep failed: {:?}", done.status);
    };
    let raw = crate::sweep::csv_columns(&c.export_text(Command::TraceExport {
        trace: traces[0],
        format: ExportFormat::Ac2Csv,
    }));
    let band: Vec<f64> = raw["freq_hz"]
        .iter()
        .zip(&raw["mag_db"])
        .filter(|(f, m)| (200.0..=4000.0).contains(*f) && m.is_finite())
        .map(|(_, m)| *m)
        .collect();
    assert!(band.len() > 50, "{} points", band.len());
    assert!(band.iter().all(|m| m.abs() < 0.1), "{band:?}");

    let steps = c
        .measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "steps".into(),
                kind: MeasKind::LevelSteps {
                    config: LevelStepsConfig {
                        reference_input: SOURCE,
                        measurement_inputs: vec![0],
                        outputs: vec![0],
                        frequencies: vec![ac2_proto::units::Hz(1000.0)],
                        levels: vec![Dbfs(-30.0), Dbfs(-20.0)],
                        dwell: Seconds(0.5),
                    },
                },
                stimulus: None,
            },
        })
        .id;
    not_played(&c.call(arm_meas_cmd(token, steps)).unwrap_err());

    let dynamics = c
        .measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "dynamics".into(),
                kind: MeasKind::Dynamics {
                    config: DynamicsConfig {
                        reference_input: SOURCE,
                        measurement_inputs: vec![0],
                        outputs: vec![0],
                        carrier: ac2_proto::units::Hz(1000.0),
                        onset: DynamicsOnset::Zero,
                        pilot: Dbfs(-33.0),
                        bursts: vec![Dbfs(-20.0)],
                        durations: vec![Seconds(0.01)],
                        rest_max: Seconds(4.0),
                    },
                },
                stimulus: None,
            },
        })
        .id;
    not_played(&c.call(arm_meas_cmd(token, dynamics)).unwrap_err());
    h.shutdown();
}

/// A sweep of several inputs whose analysis fails on an output source names it by its output.
#[test]
fn a_sweep_failing_on_an_output_source_names_its_output() {
    use crate::sweep::{LEVEL, arm, create, request, run_until, start};
    init_log();
    let backend = cabled_rig();
    let h = Daemon::start(config(backend.clone(), inproc(&unique("out-source-fail")))).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    let mut s = with_source();
    // Out 1 plays nothing: its samples are silence.
    s.input_channels.push(OUT_BASE);
    c.ok(Command::StreamOpen { config: s });
    let token = c.acquire();
    let meas = create(
        &mut c,
        "silent",
        SweepConfig {
            reference_input: SOURCE,
            measurement_inputs: vec![0, OUT_BASE],
            outputs: vec![OUT],
            ..request(LEVEL)
        },
    );
    arm(&mut c, token, meas);
    let mut d = driver(&backend);
    let r = start(&mut c, token, meas);
    let ended = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Failed { msg, .. } = ended.status else {
        panic!("{:?}", ended.status);
    };
    assert_eq!(msg, "out 1: the measurement input is silent");
    h.shutdown();
}

/// Out 2 read by a run or a measurement while the stream does not take it as a source: each
/// refusal names it as the operator does and gives the edit that adds it.
#[test]
fn a_reader_of_an_uncaptured_output_source_is_told_how_to_capture_it() {
    use crate::sweep::{LEVEL, arm, request};
    init_log();
    let h = Daemon::start(config(cabled_rig(), inproc(&unique("out-uncaptured")))).unwrap();
    let mut c = connect(&h, &[]).0;
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let told = |e: ac2_proto::ProtoError, role: &str| {
        assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
        assert_eq!(
            e.msg,
            format!(
                "{role}out 2 is not captured by the stream: \
                 `ac2 stream edit --add-out-source 2` adds it"
            )
        );
    };
    let tf = c.measurement(Command::MeasCreate {
        config: source_tf(),
    });
    told(c.call(Command::MeasStart { meas: tf.id }).unwrap_err(), "");

    h.shutdown();

    // A daemon each: a run armed and refused leaves its output fading, which stands still
    // with the audio.
    let runs = [
        MeasKind::Sweep {
            config: SweepConfig {
                reference_input: SOURCE,
                measurement_inputs: vec![0],
                outputs: vec![OUT],
                ..request(LEVEL)
            },
        },
        MeasKind::LevelSteps {
            config: LevelStepsConfig {
                reference_input: SOURCE,
                measurement_inputs: vec![0],
                outputs: vec![OUT],
                frequencies: vec![ac2_proto::units::Hz(1000.0)],
                levels: vec![Dbfs(-30.0), Dbfs(-20.0)],
                dwell: Seconds(0.5),
            },
        },
        MeasKind::Dynamics {
            config: DynamicsConfig {
                reference_input: SOURCE,
                measurement_inputs: vec![0],
                outputs: vec![OUT],
                carrier: ac2_proto::units::Hz(1000.0),
                onset: DynamicsOnset::Zero,
                pilot: Dbfs(-33.0),
                bursts: vec![Dbfs(-20.0)],
                durations: vec![Seconds(0.01)],
                rest_max: Seconds(4.0),
            },
        },
    ];
    for kind in runs {
        let h = Daemon::start(config(cabled_rig(), inproc(&unique("out-uncaptured")))).unwrap();
        let mut c = connect(&h, &[]).0;
        c.ok(Command::StreamOpen {
            config: stream(false),
        });
        let lease_token = c.acquire();
        let make = |kind| Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "run".into(),
                kind,
                stimulus: None,
            },
        };
        let meas = c.measurement(make(kind.clone())).id;
        arm(&mut c, lease_token, meas);
        let name = None;
        let run = match &kind {
            MeasKind::Sweep { .. } => Command::SweepRun(ac2_proto::SweepRunArgs {
                lease_token,
                meas,
                name,
            }),
            MeasKind::LevelSteps { .. } => Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
                lease_token,
                meas,
                name,
            }),
            _ => Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
                lease_token,
                meas,
                name,
                rests_from: None,
            }),
        };
        told(c.call(run).unwrap_err(), "reference ");

        // Measured too, it is refused as the reference by the same name.
        let mut own = kind;
        match &mut own {
            MeasKind::Sweep { config } => config.measurement_inputs = vec![SOURCE],
            MeasKind::LevelSteps { config } => config.measurement_inputs = vec![SOURCE],
            MeasKind::Dynamics { config } => config.measurement_inputs = vec![SOURCE],
            _ => unreachable!(),
        }
        let e = c.call(make(own)).unwrap_err();
        assert!(e.msg.contains("out 2 is the reference"), "{}", e.msg);
        h.shutdown();
    }
}
