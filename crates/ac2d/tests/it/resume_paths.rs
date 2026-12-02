//! Resume stream at start on the paths beside a client's plain open and close: a session
//! load whose reopen fails, a replay whose open fails after its checks, and the monitor at
//! start waiting while a device preview is open.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::resume::{
    T, daemon, full, monitor, on_disk, open_now, opened, resume, start, with_remote,
};
use crate::rig_meas::{log_total, rig_meter};

use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::Daemon;
use common::*;

fn session(c: &mut Client, save: bool, name: &str) {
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
}

/// A client's session load whose stream does not reopen (the device gone) never stores
/// the stream it asked for: it never opened. The stream stored before stays.
#[test]
fn a_load_whose_stream_does_not_reopen_stores_nothing_new() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("resume-load-fails", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let w = c.welcome(Command::Hello {
        client: "test".into(),
    });
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: with_remote(&w),
    });
    session(&mut c, true, "remote");
    c.ok(Command::StreamOpen { config: full() });
    let local = open_now(&mut c);
    backend.vanish(None);
    session(&mut c, false, "remote");
    let st = c.state();
    assert_eq!(st.rig.resume_stream, Some(local.clone()), "{:?}", st.stream);
    assert_eq!(on_disk(dir.path()), Some(local));
    drop(c);
    h.shutdown();
}

/// A recording whose sidecar passes the replay's checks but whose stream does not open
/// (two channels said to be the same input): the client's stream stays open and stored.
#[test]
fn a_replay_that_does_not_open_leaves_the_stored_stream() {
    let dir = tempfile::tempdir().unwrap();
    let backend = manual_rig();
    let mut cfg = daemon("resume-replay-open", dir.path(), backend.clone(), false);
    let rec_dir = dir.path().join("recordings");
    cfg.recording_dir = Some(rec_dir.clone());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let mut d = driver(&backend);
    c.ok(Command::RecStart {
        request: RecordRequest {
            inputs: vec![0, 1],
            name: Some("take".into()),
            max_duration: Seconds(0.5),
            max_bytes: None,
        },
    });
    run(&mut d, 1.0);
    sub.event(
        T,
        |e| matches!(&e.change, ac2_proto::Change::Recording(r) if !r.active()),
    )
    .expect("the recording ends");
    let stored = open_now(&mut c);
    let side = ac2_traces::raw::sidecar_path(&rec_dir, "take");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&side).unwrap()).unwrap();
    v["audio"]["channels"][1]["input"] = 0.into();
    std::fs::write(&side, serde_json::to_vec(&v).unwrap()).unwrap();

    let r = c.call(Command::StreamReplay {
        recording: RecordingRef::Name {
            name: "take".into(),
        },
        pace: ReplayPace::Fast,
    });
    assert!(r.is_err(), "{r:?}");
    let st = c.state();
    assert_eq!(st.stream.open.map(|o| o.as_opened()), Some(stored.clone()));
    assert_eq!(st.rig.resume_stream, Some(stored.clone()));
    assert_eq!(on_disk(dir.path()), Some(stored));
    drop((c, sub, d));
    h.shutdown();
}

/// The monitor at start (resume off) does not open while a client's device preview is
/// open, which its open would close; once the preview ends it opens within a couple of
/// seconds.
#[test]
fn slow_the_monitor_waits_for_a_device_preview() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("monitor-preview-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    monitor(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let h = Daemon::start(daemon(
        "monitor-preview-2",
        dir.path(),
        backend.clone(),
        false,
    ));
    let h = h.unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    // The start's attempt fails at once; the next is a second away.
    std::thread::sleep(Duration::from_millis(200));
    assert!(c.state().stream.open.is_none());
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
    c.ok(Command::StreamPreviewStop);
    let open = opened(&mut c, "after the preview");
    assert_eq!(open.config.output_channels, 0, "capture only");
    let mut d = driver(&backend);
    let before = log_total(&mut c, MeasId(1));
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) <= before {
        assert!(Instant::now() < deadline, "the rig meter never metered");
        run(&mut d, 1.2);
    }
    drop((c, d));
    h.shutdown();
}
