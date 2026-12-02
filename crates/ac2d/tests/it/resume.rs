//! Resume stream at start (`rig.resume_stream_at_start`) on the fake rig: off by default;
//! turning it on opens nothing; with it on, the stream a client had open when the daemon
//! stopped (or lost power) is reopened whole at the next start, the generator disarmed and
//! the outputs silent, the max level as before; a close by a client means nothing to resume;
//! a stored stream that does not open as stored never opens anything else with outputs
//! (the monitor at start's capture-only open stands in where it applies) and is tried again
//! until it opens; a remote input whose rig is not up does not hold the local inputs back.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_meas::{copy_dir, log_total, rig_json, rig_meter};

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::frame::{FrameData, StreamLevelsFrame};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode, Subscription};
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(10);

/// A daemon on `backend` keeping its rig settings, autosave and rig logs in `dir`;
/// `hardware`: presented as JACK, a rig whose outputs may reach loudspeakers (its max level
/// is stored and a start without one is quiet).
fn start_on(name: &str, dir: &Path, backend: ac2_audio::FakeBackend, hardware: bool) -> Handle {
    init_log();
    let mut cfg = if hardware {
        hardware_config(backend, inproc(&unique(name)))
    } else {
        config(backend, inproc(&unique(name)))
    };
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.rig_settings = Some(dir.join("rig.json"));
    cfg.rig_id = ac2d::config::RigIdSource::File(dir.join("rig-id"));
    cfg.rig_logs = Some(dir.join("rig-logs"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    Daemon::start(cfg).unwrap()
}

fn start(name: &str, dir: &Path) -> (Handle, ac2_audio::FakeBackend) {
    let backend = manual_rig();
    (start_on(name, dir, backend.clone(), false), backend)
}

fn resume(c: &mut Client, on: bool) {
    let base = c.state().rig.rev;
    c.ok(Command::RigResumeStreamAtStart { base, on });
}

fn monitor(c: &mut Client, on: bool) {
    let base = c.state().rig.rev;
    c.ok(Command::RigMonitorAtStart { base, on });
}

/// The full stream: two inputs, both outputs, the reference loopback (out 1 → in 1).
fn full() -> StreamConfig {
    stream(true)
}

fn pink(level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(level),
        band: None,
        outputs: vec![0],
    }
}

/// The input meters as of the audio run so far: one more block after the frame interval,
/// so the fan-out has a frame due.
fn meters_now(d: &mut ac2_audio::FakeDriver, s: &Sub) -> StreamLevelsFrame {
    std::thread::sleep(Duration::from_millis(40));
    run(d, f64::from(BLOCK) / f64::from(FS));
    let end = end_sample(d);
    let f = s
        .frame(T, |f| {
            matches!(f.data, FrameData::StreamLevels(_)) && f.stamp.audio_sample.0 + 1 >= end
        })
        .unwrap_or_else(|| panic!("no meter frame up to sample {end}"));
    let FrameData::StreamLevels(l) = f.data else {
        unreachable!()
    };
    l
}

/// Waits for the daemon to open a stream on its own.
fn opened(c: &mut Client, what: &str) -> OpenStream {
    let deadline = Instant::now() + T;
    loop {
        if let Some(o) = c.state().stream.open {
            return o;
        }
        assert!(Instant::now() < deadline, "{what}: no stream opened");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Off by default; on and off are rev-guarded; turning it on with no stream open opens
/// nothing and stores nothing to resume; on with a stream open stores that one, on disk
/// at once; off forgets it, and the next start is as with it never set.
#[test]
fn off_by_default_and_turning_it_on_or_off_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-toggle-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let rig = c.state().rig;
    assert!(!rig.resume_stream_at_start && rig.resume_stream.is_none());
    let e = c
        .call(Command::RigResumeStreamAtStart {
            base: Rev(rig.rev.0 + 100),
            on: true,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    resume(&mut c, true);
    let st = c.state();
    assert!(st.rig.resume_stream_at_start);
    assert_eq!(
        st.rig.resume_stream, None,
        "nothing open, nothing to resume"
    );
    assert!(st.stream.open.is_none(), "turning it on opened nothing");
    let rj = rig_json(dir.path());
    assert_eq!(rj["resume_at_start"], true);
    assert!(rj["resume_stream"].is_null());

    // Off, then on with the stream open: that stream is kept, and nothing reopens.
    resume(&mut c, false);
    c.ok(Command::StreamOpen { config: full() });
    let epoch = c.state().stream.epoch;
    resume(&mut c, true);
    let st = c.state();
    assert_eq!(st.rig.resume_stream, Some(full()));
    assert_eq!(st.stream.epoch, epoch, "the open stream untouched");
    assert_eq!(
        serde_json::from_value::<StreamConfig>(rig_json(dir.path())["resume_stream"].clone())
            .unwrap(),
        full()
    );
    // Off forgets it.
    resume(&mut c, false);
    let rj = rig_json(dir.path());
    assert_eq!(rj["resume_at_start"], false);
    assert!(rj["resume_stream"].is_null());
    assert_eq!(c.state().rig.resume_stream, None);
    drop(c);
    h.shutdown();

    // Off, monitor off: the start opens nothing, as before the setting existed.
    let (h, _backend) = start("resume-toggle-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(c.state().stream.open.is_none());
    drop(c);
    h.shutdown();
}

/// The stream open when the daemon stops is reopened whole (outputs, loopback) with no
/// client, on a rig whose outputs may reach loudspeakers: the generator that was firing at
/// the stop is disarmed, the loopback input hears nothing, the max level is the one set
/// before, and the restored measurement runs. The outputs are real: an explicit arm plays
/// on them.
#[test]
fn a_stream_open_at_the_stop_is_reopened_whole_and_silent() {
    let dir = tempfile::tempdir().unwrap();
    let backend = manual_rig();
    let h = start_on("resume-whole-1", dir.path(), backend.clone(), true);
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::MeasCreate {
        config: spl("Stage", 1),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    c.ok(Command::GenCeiling {
        ceiling: Dbfs(-55.0),
        confirm_raise: false,
    });
    c.ok(Command::StreamOpen { config: full() });
    let mut d = driver(&backend);
    // Playing when the daemon stops.
    let tok = c.acquire();
    let g = c.arm_fire(tok, pink(-60.0));
    assert!(g.armed && g.firing);
    run(&mut d, 0.5);
    drop(c);
    drop(d);
    h.shutdown();

    let backend = manual_rig();
    let h = start_on("resume-whole-2", dir.path(), backend.clone(), true);
    let mut d = driver(&backend);
    let (mut c, sub) = connect(&h, &[&Subscription::InputMeters.prefix(), b"d/1/leq"]);
    let st = c.state();
    let open = st.stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, full(), "exactly the stored stream");
    assert!(
        !st.generator.armed && !st.generator.firing,
        "{:?}",
        st.generator
    );
    assert_eq!(st.generator.ceiling, Dbfs(-55.0), "the max level as set");
    assert!(st.rig.resume_stream_at_start);
    assert_eq!(st.rig.resume_stream, Some(full()));
    // Out 1 loops back into in 1: anything emitted would show there.
    run(&mut d, 1.0);
    for _ in 0..5 {
        let l = meters_now(&mut d, &sub);
        assert_eq!(l.peak[0], f32::NEG_INFINITY, "silent: {:?}", l.peak);
    }
    // The restored measurement runs on the reopened stream.
    let m = c.meas(MeasId(1));
    assert!(m.running);
    let deadline = Instant::now() + T;
    loop {
        run(&mut d, 0.5);
        let f = sub.frame(Duration::from_millis(200), |f| {
            matches!(&f.data, FrameData::Leq(_))
        });
        if f.is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the restored measurement never ran"
        );
    }
    // Only an explicit arm plays, on the outputs the resume opened.
    let tok = c.acquire();
    let g = c.arm_fire(tok, pink(-60.0));
    assert!(g.armed && g.firing);
    run(&mut d, 1.0);
    let l = meters_now(&mut d, &sub);
    assert!(
        l.peak[0] > -90.0,
        "the output plays once armed: {:?}",
        l.peak
    );
    drop((c, sub, d));
    h.shutdown();
}

/// The stored stream is on disk from the moment it opens, so a power cut (here: the
/// daemon's files copied while it runs) resumes it; a close by a client stores nothing to
/// resume, and the next start opens nothing.
#[test]
fn stored_at_the_open_and_forgotten_at_a_close() {
    let dir = tempfile::tempdir().unwrap();
    let cut = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-cut-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    assert_eq!(
        serde_json::from_value::<StreamConfig>(rig_json(dir.path())["resume_stream"].clone())
            .unwrap(),
        full(),
        "on disk before the reply"
    );
    copy_dir(dir.path(), cut.path());
    c.ok(Command::StreamClose);
    assert!(rig_json(dir.path())["resume_stream"].is_null());
    assert_eq!(c.state().rig.resume_stream, None);
    drop(c);
    h.shutdown();

    // The power cut while the stream was open: resumed.
    let (h, _backend) = start("resume-cut-2", cut.path());
    let (mut c, _sub) = connect(&h, &[]);
    let open = opened(&mut c, "after the cut");
    assert_eq!(open.config, full());
    assert!(!c.state().generator.armed);
    drop(c);
    h.shutdown();

    // Closed by the client: nothing to resume.
    let (h, _backend) = start("resume-cut-3", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(200));
    let st = c.state();
    assert!(st.stream.open.is_none(), "{:?}", st.stream.open);
    assert!(st.rig.resume_stream_at_start);
    drop(c);
    h.shutdown();
}

/// A stored stream that does not open as stored (here: more outputs than the device has)
/// opens nothing else with outputs. With the monitor at start on, its capture-only open
/// stands in so the rig meter meters, and the stored stream is kept for the next start;
/// without it, the audio stays closed while the stored stream is tried again.
#[test]
fn a_stream_that_does_not_open_as_stored_falls_back_capture_only() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("resume-fallback-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    monitor(&mut c, true);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let mut d = driver(&backend);
    run(&mut d, 2.5);
    drop(c);
    drop(d);
    h.shutdown();
    // The device lost outputs since: the stored stream asks for more than it has.
    let mut rj = rig_json(dir.path());
    rj["resume_stream"]["output_channels"] = 8.into();
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec(&rj).unwrap(),
    )
    .unwrap();
    let mut wider = full();
    wider.output_channels = 8;

    let (h, backend) = start("resume-fallback-2", dir.path());
    let mut d = driver(&backend);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let open = st
        .stream
        .open
        .expect("the monitor at start opened the audio");
    assert_eq!(open.config.output_channels, 0, "capture only");
    assert_eq!(open.config.loopback, None);
    assert!(!st.generator.armed && !st.generator.firing);
    assert_eq!(
        st.rig.resume_stream,
        Some(wider.clone()),
        "kept for the next start"
    );
    let before = log_total(&mut c, MeasId(1));
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) <= before {
        assert!(Instant::now() < deadline, "the rig meter never metered");
        run(&mut d, 1.2);
    }
    // The monitor's open never becomes the stream to resume.
    assert!(rig_json(dir.path())["resume_stream"]["output_channels"] == 8);
    monitor(&mut c, false);
    drop(c);
    drop(d);
    h.shutdown();

    // Without the monitor at start: nothing opens, then or at the next attempts.
    let (h, _backend) = start("resume-fallback-3", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(1500));
    let st = c.state();
    assert!(st.stream.open.is_none(), "{:?}", st.stream.open);
    assert_eq!(st.rig.resume_stream, Some(wider));
    // A client's open ends the attempts, and is the stream to resume from now on.
    c.ok(Command::StreamOpen { config: full() });
    assert_eq!(c.state().rig.resume_stream, Some(full()));
    drop(c);
    h.shutdown();
}

/// A device not there at the start (a sound server still starting) is waited for: the
/// stored stream opens whole once it is, and nothing opens before.
#[test]
fn a_device_that_comes_late_is_resumed_when_it_comes() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-late-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let h = start_on("resume-late-2", dir.path(), backend.clone(), false);
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(c.state().stream.open.is_none());
    backend.restore();
    let open = opened(&mut c, "once the device is back");
    assert_eq!(open.config, full());
    assert!(!c.state().generator.armed);
    drop(c);
    h.shutdown();
}

/// A remote input whose rig is not up (never paired here) is reopened with the rest: the
/// local inputs and the outputs open at once, the remote input waits for its rig, as at a
/// client's `stream.open`.
#[test]
fn a_remote_input_whose_rig_is_down_does_not_hold_the_local_part() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-remote-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let w = c.welcome(Command::Hello {
        client: "test".into(),
    });
    resume(&mut c, true);
    let with_remote = StreamConfig {
        input_channels: vec![0, 1, REMOTE_BASE],
        remote_inputs: vec![RemoteInput {
            slot: 0,
            rig: RigId(w.rig_id.0 ^ 1),
            rig_name: "elsewhere".into(),
            channel: 0,
        }],
        ..full()
    };
    c.ok(Command::StreamOpen {
        config: with_remote.clone(),
    });
    drop(c);
    h.shutdown();

    let (h, _backend) = start("resume-remote-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let open = st.stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, with_remote);
    let audio = st.remote.inputs.first().map(|i| i.audio);
    assert!(
        !matches!(audio, Some(RemoteAudio::Streaming) | None),
        "{audio:?}"
    );
    drop(c);
    h.shutdown();
}

/// The standalone meter's stream (capture only, no outputs) with the resume on comes back
/// as it was; the rig meter meters with no client.
#[test]
fn a_capture_only_stream_is_resumed_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-capture-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    monitor(&mut c, true);
    resume(&mut c, true);
    let capture = StreamConfig {
        output_channels: 0,
        loopback: None,
        ..full()
    };
    c.ok(Command::StreamOpen {
        config: capture.clone(),
    });
    drop(c);
    h.shutdown();

    let (h, backend) = start("resume-capture-2", dir.path());
    let mut d = driver(&backend);
    let (mut c, _sub) = connect(&h, &[]);
    let open = c.state().stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, capture);
    let before = log_total(&mut c, MeasId(1));
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) <= before {
        assert!(Instant::now() < deadline, "the rig meter never metered");
        run(&mut d, 1.2);
    }
    drop(c);
    drop(d);
    h.shutdown();
}
