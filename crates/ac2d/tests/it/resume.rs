//! Resume stream at start (`rig.resume_stream_at_start`) on the fake rig: off by default;
//! turning it on opens nothing; with it on, the stream a client had open when the daemon
//! stopped (or lost power) is reopened whole at the next start, as it opened (devices, rate
//! and buffer resolved), the generator disarmed and the outputs silent, the max level as
//! before; a close by a client means nothing to resume; a stored stream that does not open
//! as stored never opens anything else with outputs (the monitor at start's capture-only
//! open stands in where it applies) and is tried again only within the window after the
//! start, never while a device preview is open; a remote input whose rig is not up does
//! not hold the local inputs back. Writes that fail: `resume_disk`.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_meas::{copy_dir, log_total, rig_json, rig_meter};
use ac2_proto::GenMaxLevelArgs;

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::frame::{FrameData, StreamLevelsFrame};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode, Subscription};
use ac2d::{AutosaveConfig, Daemon, DaemonConfig, Handle};
use common::*;

pub(crate) const T: Duration = Duration::from_secs(10);

/// A daemon on `backend` keeping its rig settings, autosave and rig logs in `dir`;
/// `hardware`: presented as JACK, a rig whose outputs may reach loudspeakers (its max level
/// is stored and a start without one is quiet).
pub(crate) fn daemon(
    name: &str,
    dir: &Path,
    backend: ac2_audio::FakeBackend,
    hardware: bool,
) -> DaemonConfig {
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
    cfg
}

pub(crate) fn start_on(name: &str, dir: &Path, backend: ac2_audio::FakeBackend) -> Handle {
    Daemon::start(daemon(name, dir, backend, false)).unwrap()
}

pub(crate) fn start(name: &str, dir: &Path) -> (Handle, ac2_audio::FakeBackend) {
    let backend = manual_rig();
    (start_on(name, dir, backend.clone()), backend)
}

pub(crate) fn resume(c: &mut Client, on: bool) {
    let base = c.state().rig.rev;
    c.ok(Command::RigResumeStreamAtStart { base, on });
}

pub(crate) fn monitor(c: &mut Client, on: bool) {
    let base = c.state().rig.rev;
    c.ok(Command::RigMonitorAtStart { base, on });
}

/// The full stream: two inputs, both outputs, the reference loopback (out 1 → in 1).
pub(crate) fn full() -> StreamConfig {
    stream(true)
}

/// The stream open now, as it opened.
pub(crate) fn open_now(c: &mut Client) -> StreamConfig {
    c.state().stream.open.expect("a stream open").as_opened()
}

/// The stream stored to resume, as rig.json holds it.
pub(crate) fn on_disk(dir: &Path) -> Option<StreamConfig> {
    serde_json::from_value(rig_json(dir)["resume_stream"].clone()).unwrap()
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

/// Waits until the state meets `pred`.
pub(crate) fn until(c: &mut Client, what: &str, pred: impl Fn(&State) -> bool) -> State {
    let deadline = Instant::now() + T;
    loop {
        let st = c.state();
        if pred(&st) {
            return st;
        }
        assert!(Instant::now() < deadline, "{what}: {:?}", st.rig);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits for the daemon to open a stream on its own.
pub(crate) fn opened(c: &mut Client, what: &str) -> OpenStream {
    until(c, what, |st| st.stream.open.is_some())
        .stream
        .open
        .unwrap()
}

/// Off by default; on and off are rev-guarded; turning it on with no stream open opens
/// nothing and stores nothing to resume; on with a stream open stores that one as it
/// opened, on disk at once; opens and closes move the stored stream without moving the
/// rig's rev; off forgets it, and the next start is as with it never set.
#[test]
fn off_by_default_and_turning_it_on_or_off_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-toggle-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let rig = c.state().rig;
    assert!(!rig.resume_stream_at_start && rig.resume_stream.is_none());
    assert_eq!(rig.resume_progress, ResumeProgress::Idle);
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

    // Opens and closes move the stored stream, not the rev a setting is made on.
    let rev = c.state().rig.rev;
    c.ok(Command::StreamOpen { config: full() });
    let opened = open_now(&mut c);
    assert_eq!(c.state().rig.resume_stream, Some(opened.clone()));
    assert!(matches!(opened.input_device, DeviceSelector::Id { .. }));
    assert_eq!(opened.sample_rate_hz, Some(FS));
    c.ok(Command::StreamClose);
    assert_eq!(c.state().rig.resume_stream, None);
    assert_eq!(c.state().rig.rev, rev);

    // Off, then on with the stream open: that stream is kept, and nothing reopens.
    resume(&mut c, false);
    c.ok(Command::StreamOpen { config: full() });
    let epoch = c.state().stream.epoch;
    resume(&mut c, true);
    let st = c.state();
    assert_eq!(st.rig.resume_stream, Some(open_now(&mut c)));
    assert_eq!(st.stream.epoch, epoch, "the open stream untouched");
    assert_eq!(on_disk(dir.path()), Some(open_now(&mut c)));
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
    let h = Daemon::start(daemon("resume-whole-1", dir.path(), backend.clone(), true)).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::MeasCreate {
        config: spl("Stage", 1),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    c.ok(Command::GenMaxLevel(GenMaxLevelArgs {
        max_level: Dbfs(-55.0),
        confirm: None,
    }));
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    let mut d = driver(&backend);
    // Playing when the daemon stops.
    let tok = c.acquire();
    let g = c.arm_fire(tok, pink(-60.0));
    assert!(g.armed() && g.firing());
    run(&mut d, 0.5);
    drop(c);
    drop(d);
    h.shutdown();

    let backend = manual_rig();
    let h = Daemon::start(daemon("resume-whole-2", dir.path(), backend.clone(), true)).unwrap();
    let mut d = driver(&backend);
    let (mut c, sub) = connect(&h, &[&Subscription::InputMeters.prefix(), b"d/1/leq"]);
    let st = c.state();
    let open = st.stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, stored, "exactly the stored stream");
    assert_eq!(open.config.output_channels, 2);
    assert!(open.config.loopback.is_some());
    assert!(
        !st.generator.armed() && !st.generator.firing(),
        "{:?}",
        st.generator
    );
    assert_eq!(st.generator.max_level, Dbfs(-55.0), "the max level as set");
    assert!(st.rig.resume_stream_at_start);
    assert_eq!(st.rig.resume_stream, Some(stored));
    assert_eq!(st.rig.resume_progress, ResumeProgress::Idle);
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
    assert!(g.armed() && g.firing());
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
    let stored = open_now(&mut c);
    assert_eq!(
        on_disk(dir.path()),
        Some(stored.clone()),
        "before the reply"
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
    assert_eq!(open.config, stored);
    assert!(!c.state().generator.armed());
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
/// stands in so the rig meter meters, and the stored stream is kept for the next start,
/// whatever the client does that opens nothing; without it, the audio stays closed while
/// the stored stream is tried again, until a client opens a stream.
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
    let wider = on_disk(dir.path()).unwrap();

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
    assert!(!st.generator.armed() && !st.generator.firing());
    assert_eq!(
        st.rig.resume_stream,
        Some(wider.clone()),
        "kept for the next start"
    );
    assert!(
        matches!(
            st.rig.resume_progress,
            ResumeProgress::NotResumed {
                capture_only: true,
                ..
            }
        ),
        "{:?}",
        st.rig.resume_progress
    );
    let before = log_total(&mut c, MeasId(1));
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) <= before {
        assert!(Instant::now() < deadline, "the rig meter never metered");
        run(&mut d, 1.2);
    }
    // A client's open refused before it touches the stream changes nothing stored, nor
    // does the monitor's open become the stream to resume.
    let refused = StreamConfig {
        input_channels: Vec::new(),
        ..full()
    };
    assert!(c.call(Command::StreamOpen { config: refused }).is_err());
    assert_eq!(c.state().rig.resume_stream, Some(wider.clone()));
    assert_eq!(on_disk(dir.path()), Some(wider.clone()));
    // A client's open ends what the attempts said.
    monitor(&mut c, false);
    c.ok(Command::StreamOpen { config: full() });
    assert_eq!(c.state().rig.resume_progress, ResumeProgress::Idle);
    drop(c);
    drop(d);
    h.shutdown();
    // The wider stream stored again, the monitor off as set.
    rj["monitor_at_start"] = false.into();
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec(&rj).unwrap(),
    )
    .unwrap();

    // Without the monitor at start: nothing opens, then or at the next attempts.
    let (h, _backend) = start("resume-fallback-3", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(1500));
    let st = c.state();
    assert!(st.stream.open.is_none(), "{:?}", st.stream.open);
    assert_eq!(st.rig.resume_stream, Some(wider));
    let ResumeProgress::Waiting { error, .. } = &st.rig.resume_progress else {
        panic!("{:?}", st.rig.resume_progress)
    };
    assert!(error.contains("output"), "{error}");
    // A client's open ends the attempts, and is the stream to resume from now on.
    c.ok(Command::StreamOpen { config: full() });
    let st = c.state();
    assert_eq!(st.rig.resume_stream, Some(open_now(&mut c)));
    assert_eq!(st.rig.resume_progress, ResumeProgress::Idle);
    drop(c);
    h.shutdown();
}

/// The monitor at start's capture-only stream is the daemon's own: turning the resume on
/// while only it is open stores nothing to resume.
#[test]
fn the_monitors_stream_is_never_the_one_to_resume() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-monitor-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    monitor(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();

    let (h, _backend) = start("resume-monitor-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let open = opened(&mut c, "the monitor at start");
    assert_eq!(open.config.output_channels, 0);
    resume(&mut c, true);
    assert_eq!(c.state().rig.resume_stream, None);
    assert!(rig_json(dir.path())["resume_stream"].is_null());
    drop(c);
    h.shutdown();
}

/// The stream is stored as it opened: a default that resolves to another device at the
/// next start (here the interface now lists its directions as two devices) is not
/// reopened there; nothing opens, and the stored stream is tried again as stored.
#[test]
fn a_default_that_now_resolves_elsewhere_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-default-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let split = ac2_audio::FakeBackend::new(ac2_audio::fake::FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: ac2_audio::fake::FakeDrive::Manual,
        endpoints: ac2_audio::fake::FakeEndpoints::Split,
        ..Default::default()
    })
    .unwrap();
    let h = start_on("resume-default-2", dir.path(), split);
    let (mut c, _sub) = connect(&h, &[]);
    let st = until(&mut c, "an attempt", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::Waiting { .. })
    });
    assert!(st.stream.open.is_none(), "{:?}", st.stream.open);
    assert_eq!(st.rig.resume_stream, Some(stored));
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
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let h = start_on("resume-late-2", dir.path(), backend.clone());
    let (mut c, _sub) = connect(&h, &[]);
    let st = until(&mut c, "the first attempt", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::Waiting { .. })
    });
    assert!(st.stream.open.is_none());
    let ResumeProgress::Waiting { window_s, .. } = st.rig.resume_progress else {
        panic!("{:?}", st.rig.resume_progress)
    };
    assert_eq!(window_s, 120);
    backend.restore();
    let open = opened(&mut c, "once the device is back");
    assert_eq!(open.config, stored);
    assert!(!c.state().generator.armed());
    assert_eq!(c.state().rig.resume_progress, ResumeProgress::Idle);
    drop(c);
    h.shutdown();
}

/// The attempts end with the window after the start: a device that comes later is not
/// opened unattended.
#[test]
fn the_attempts_end_with_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-window-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let mut cfg = daemon("resume-window-2", dir.path(), backend.clone(), false);
    cfg.resume_window = Duration::from_secs(2);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let st = until(&mut c, "given up", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::NotResumed { .. })
    });
    assert!(
        matches!(
            st.rig.resume_progress,
            ResumeProgress::NotResumed {
                capture_only: false,
                ..
            }
        ),
        "{:?}",
        st.rig.resume_progress
    );
    backend.restore();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(c.state().stream.open.is_none());
    assert!(st.rig.resume_stream.is_some(), "kept for the next start");
    // A client's close ends what the attempts said, and is a close: nothing to resume.
    c.ok(Command::StreamClose);
    let st = c.state();
    assert_eq!(st.rig.resume_progress, ResumeProgress::Idle);
    assert_eq!(st.rig.resume_stream, None);
    drop(c);
    h.shutdown();
}

/// With the monitor at start on, the give-up hands over to its capture-only attempts,
/// which run without end: a device that comes after the window is opened capture-only,
/// the rig meter meters, no outputs open, and the stored stream is kept.
#[test]
fn after_the_window_the_monitor_takes_over() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-handover-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    monitor(&mut c, true);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let mut cfg = daemon("resume-handover-2", dir.path(), backend.clone(), false);
    cfg.resume_window = Duration::from_secs(2);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    until(&mut c, "given up", |st| {
        matches!(
            st.rig.resume_progress,
            ResumeProgress::NotResumed {
                capture_only: true,
                ..
            }
        )
    });
    assert!(c.state().stream.open.is_none());
    backend.restore();
    let open = opened(&mut c, "the monitor's capture-only open");
    assert_eq!(open.config.output_channels, 0, "capture only");
    assert_eq!(open.config.loopback, None);
    let st = c.state();
    assert!(!st.generator.armed());
    assert_eq!(st.rig.resume_stream, Some(stored.clone()), "kept");
    let mut d = driver(&backend);
    let before = log_total(&mut c, MeasId(1));
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) <= before {
        assert!(Instant::now() < deadline, "the rig meter never metered");
        run(&mut d, 1.2);
    }
    assert_eq!(on_disk(dir.path()), Some(stored));
    drop((c, d));
    h.shutdown();
}

/// A stored stream that opens, but as something other than stored (here: rig.json asks
/// for no rate, the device runs at one), is closed again at once; the file is unchanged
/// and the progress says what it opened as.
#[test]
fn a_stream_that_opens_as_another_is_closed_again() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-other-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();
    let mut rj = rig_json(dir.path());
    rj["resume_stream"]["sample_rate_hz"] = serde_json::Value::Null;
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec(&rj).unwrap(),
    )
    .unwrap();
    let stored = on_disk(dir.path());

    let (h, _backend) = start("resume-other-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = until(&mut c, "an attempt", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::Waiting { .. })
    });
    let ResumeProgress::Waiting { error, .. } = &st.rig.resume_progress else {
        unreachable!()
    };
    assert!(error.contains("opened as"), "{error}");
    assert!(st.stream.open.is_none(), "closed again");
    assert_eq!(st.rig.resume_stream, stored);
    assert_eq!(on_disk(dir.path()), stored);
    drop(c);
    h.shutdown();
}

/// A client's `stream.replay` refused in its checks (no such recording) forgets nothing.
#[test]
fn a_refused_replay_keeps_the_stored_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-replay", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    let r = c.call(Command::StreamReplay {
        recording: RecordingRef::Name {
            name: "no-such-recording".into(),
        },
        pace: ReplayPace::Fast,
    });
    assert!(r.is_err(), "{r:?}");
    let st = c.state();
    assert!(st.stream.open.is_some());
    assert_eq!(st.rig.resume_stream, Some(stored.clone()));
    assert_eq!(on_disk(dir.path()), Some(stored));
    drop(c);
    h.shutdown();
}

/// A client's session load saved with other remote inputs, on the stream the resume
/// reopened, leaves that stream and the stored one as they were.
#[test]
fn a_session_load_on_a_resumed_stream_keeps_the_stored_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-load-resumed-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let w = c.welcome(Command::Hello {
        client: "test".into(),
    });
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: with_remote(&w),
    });
    c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "remote".into(),
        },
        overwrite: true,
    });
    c.ok(Command::StreamOpen { config: full() });
    let local = open_now(&mut c);
    drop(c);
    h.shutdown();

    let (h, _backend) = start("resume-load-resumed-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(opened(&mut c, "resumed").config, local);
    c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "remote".into(),
        },
        discard: true,
    });
    let st = c.state();
    let stored = st.rig.resume_stream.clone().unwrap();
    assert_eq!(stored, local);
    assert_eq!(st.rig.resume_stream, Some(open_now(&mut c)));
    assert_eq!(on_disk(dir.path()), Some(stored));
    drop(c);
    h.shutdown();
}

/// A client's device preview open while the stored stream waits for its device defers
/// the attempts: the preview is never closed for it; once it ends, the stream opens.
#[test]
fn slow_a_device_preview_defers_the_resume() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-preview-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let h = start_on("resume-preview-2", dir.path(), backend.clone());
    let (mut c, _sub) = connect(&h, &[]);
    until(&mut c, "the first attempt", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::Waiting { .. })
    });
    backend.restore();
    let preview = || Command::StreamPreview {
        backend: BackendKind::Fake,
        device: DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
        inputs: Vec::new(),
        pairs: Vec::new(),
    };
    c.ok(preview());
    let deadline = Instant::now() + Duration::from_millis(3500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        c.ok(preview());
        assert!(c.state().stream.open.is_none(), "the preview kept");
    }
    let st = c.state();
    let ResumeProgress::Waiting { error, .. } = &st.rig.resume_progress else {
        panic!("{:?}", st.rig.resume_progress)
    };
    assert_eq!(error, "a device preview is open");
    c.ok(Command::StreamPreviewStop);
    opened(&mut c, "after the preview");
    drop(c);
    h.shutdown();
}

/// A client's session load saved with other remote inputs leaves the open stream, and so
/// the stored stream, as they were.
#[test]
fn a_session_load_keeps_the_stored_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-load", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let w = c.welcome(Command::Hello {
        client: "test".into(),
    });
    resume(&mut c, true);
    let session = |c: &mut Client, save: bool, name: &str| {
        let session = SessionRef::Name { name: name.into() };
        if save {
            c.ok(Command::FileSave {
                session,
                overwrite: true,
            });
        } else {
            c.ok(Command::FileLoad {
                session,
                discard: true,
            });
        }
    };
    c.ok(Command::StreamOpen { config: full() });
    session(&mut c, true, "local");
    c.ok(Command::StreamOpen {
        config: with_remote(&w),
    });
    session(&mut c, true, "remote");
    session(&mut c, false, "local");
    let st = c.state();
    assert_eq!(
        st.rig.resume_stream.as_ref().unwrap().remote_inputs.len(),
        1
    );
    assert_eq!(st.rig.resume_stream, Some(open_now(&mut c)));
    c.ok(Command::StreamOpen { config: full() });
    session(&mut c, false, "remote");
    let st = c.state();
    assert!(
        st.rig
            .resume_stream
            .as_ref()
            .unwrap()
            .remote_inputs
            .is_empty()
    );
    assert_eq!(st.rig.resume_stream, Some(open_now(&mut c)));
    assert_eq!(on_disk(dir.path()), st.rig.resume_stream);
    drop(c);
    h.shutdown();
}

/// [`full`] with one more input from a rig that is never up.
pub(crate) fn with_remote(w: &ac2_proto::Welcome) -> StreamConfig {
    StreamConfig {
        input_channels: vec![0, 1, REMOTE_BASE],
        remote_inputs: vec![RemoteInput {
            slot: 0,
            rig: RigId(w.rig_id.0 ^ 1),
            rig_name: "elsewhere".into(),
            channel: 0,
        }],
        ..full()
    }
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
    c.ok(Command::StreamOpen {
        config: with_remote(&w),
    });
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let (h, _backend) = start("resume-remote-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let open = st.stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, stored);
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
    c.ok(Command::StreamOpen { config: capture });
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let (h, backend) = start("resume-capture-2", dir.path());
    let mut d = driver(&backend);
    let (mut c, _sub) = connect(&h, &[]);
    let open = c.state().stream.open.expect("the resume opened the audio");
    assert_eq!(open.config, stored);
    assert_eq!(open.config.output_channels, 0);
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
