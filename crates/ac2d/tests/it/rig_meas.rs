//! Rig SPL meters on the fake rig: a meter of the rig (`scope: rig`) is kept in the rig
//! settings, not in session files; a load, a new session and a restart keep it with its
//! id; a loaded session's measurements are numbered around it; `rig.monitor_at_start` is
//! rev-guarded, and with it on a restarted daemon reopens the recorded device capture-only
//! and the meter meters and logs on with no client.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::model::layout::{EntryRef, PaneContent, PaneEntry, PaneKind, RigRef};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode};
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(10);

fn start(name: &str, dir: &Path) -> (Handle, ac2_audio::FakeBackend) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(&unique(name)));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.rig_settings = Some(dir.join("rig.json"));
    cfg.rig_id = ac2d::config::RigIdSource::File(dir.join("rig-id"));
    cfg.rig_logs = Some(dir.join("rig-logs"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    (Daemon::start(cfg).unwrap(), backend)
}

fn rig_meter(name: &str) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Rig,
        ..spl(name, 1)
    }
}

fn named(name: &str) -> SessionRef {
    SessionRef::Name { name: name.into() }
}

fn save(c: &mut Client, name: &str) {
    c.ok(Command::FileSave {
        session: named(name),
        overwrite: true,
    });
}

fn load(c: &mut Client, name: &str) {
    c.ok(Command::FileLoad {
        session: named(name),
        discard: true,
    });
}

/// The measurements as (id, name, scope), by id.
fn listed(c: &mut Client) -> Vec<(u32, String, MeasScope)> {
    let mut v: Vec<_> = c
        .state()
        .measurements
        .into_iter()
        .map(|m| (m.id.0, m.config.name, m.config.scope))
        .collect();
    v.sort_by_key(|(id, _, _)| *id);
    v
}

fn rig_json(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("rig.json")).unwrap()).unwrap()
}

fn log_total(c: &mut Client, meas: MeasId) -> u64 {
    c.spl_log_page(Command::SplLogGet {
        meas,
        log: SplLogWhich::Current,
        from: 0,
        max: 1000,
    })
    .total
}

#[test]
fn rig_meter_survives_loads_and_stays_out_of_session_files() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-load", dir.path());
    let (mut c, _sub) = connect(&h, &[]);

    // A session with a meter numbered 1, saved.
    c.ok(Command::MeasCreate {
        config: spl("FOH", 1),
    });
    save(&mut c, "a");

    // The meter becomes the rig's: it keeps its id, and the rig settings hold it.
    c.update_ok(MeasId(1), rig_meter("FOH"));
    let rj = rig_json(dir.path());
    assert_eq!(rj["meters"].as_array().unwrap().len(), 1);
    assert_eq!(rj["meters"][0]["id"], 1);

    // A session meter beside it; a save holds that one only.
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    save(&mut c, "b");
    let b = ac2_traces::session::load(&dir.path().join("sessions/b")).unwrap();
    let saved: Vec<_> = b
        .measurements
        .iter()
        .map(|m| m.config.name.clone())
        .collect();
    assert_eq!(saved, vec!["main".to_string()]);

    // Loading "a" brings its meter 1 back; the rig meter holds 1, so it is numbered past
    // every id there is, and the rig meter is untouched.
    load(&mut c, "a");
    assert_eq!(
        listed(&mut c),
        vec![
            (1, "FOH".into(), MeasScope::Rig),
            (3, "FOH".into(), MeasScope::Session),
        ]
    );
    // A new session and another load keep it too.
    c.ok(Command::FileNew { discard: true });
    assert_eq!(listed(&mut c), vec![(1, "FOH".into(), MeasScope::Rig)]);
    load(&mut c, "b");
    assert_eq!(
        listed(&mut c),
        vec![
            (1, "FOH".into(), MeasScope::Rig),
            (2, "main".into(), MeasScope::Session),
        ]
    );
    // A rig meter is not session content: the working state is clean after the load.
    assert!(!c.state().working.dirty);

    // Back to the stream: the rig settings let it go.
    c.update_ok(MeasId(1), spl("FOH", 1));
    assert!(
        rig_json(dir.path())["meters"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    drop(c);
    h.shutdown();
}

#[test]
fn rig_meters_come_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-restart-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    drop(c);
    h.shutdown();

    let (h, _backend) = start("rig-meas-restart-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert_eq!(
        listed(&mut c),
        vec![
            (1, "Stage".into(), MeasScope::Rig),
            (2, "main".into(), MeasScope::Session),
        ]
    );
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert!(m.running, "a running rig meter comes back running");
    assert!(st.spl_logs.iter().any(|l| l.meas == MeasId(1)));
    // New measurements are numbered past both.
    let m = c.measurement(Command::MeasCreate {
        config: spl("new", 0),
    });
    assert_eq!(m.id, MeasId(3));
    drop(c);
    h.shutdown();
}

#[test]
fn monitor_start_is_rev_guarded() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-monitor-rev", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let rig = c.state().rig;
    let stale = Rev(rig.rev.0 + 100);
    let e = c
        .call(Command::RigMonitorAtStart {
            base: stale,
            on: true,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    c.ok(Command::RigMonitorAtStart {
        base: rig.rev,
        on: true,
    });
    let now = c.state().rig;
    assert!(now.monitor_at_start);
    assert!(now.rev > rig.rev);
    assert_eq!(rig_json(dir.path())["monitor_at_start"], true);
    // The old base is stale now.
    let e = c
        .call(Command::RigMonitorAtStart {
            base: rig.rev,
            on: false,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    drop(c);
    h.shutdown();
}

/// With the monitor at start on, a restarted daemon reopens the recorded device capture
/// only, with no client: the rig meter's log carries on from its file and grows, and the
/// generator has nowhere to play.
#[test]
fn monitor_at_start_meters_with_no_client() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("rig-meas-monitor-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let rev = c.state().rig.rev;
    c.ok(Command::RigMonitorAtStart {
        base: rev,
        on: true,
    });
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let mut d = driver(&backend);
    run(&mut d, 3.5);
    let deadline = Instant::now() + T;
    let logged = loop {
        let n = log_total(&mut c, MeasId(1));
        if n >= 3 {
            break n;
        }
        assert!(Instant::now() < deadline, "seconds never logged");
        run(&mut d, 0.1);
    };
    // A load does not end the rig meter's log.
    c.ok(Command::FileNew { discard: true });
    assert!(log_total(&mut c, MeasId(1)) >= logged);
    let recorded = rig_json(dir.path())["monitor_stream"].clone();
    assert_eq!(recorded["output_channels"], 2, "recorded as opened");
    drop(c);
    drop(d);
    h.shutdown();

    let (h, backend) = start("rig-meas-monitor-2", dir.path());
    // No client has asked for anything: the daemon opened the device on its own.
    let mut d = driver(&backend);
    let (mut c, sub) = connect(&h, &[b"d/1/leq"]);
    let st = c.state();
    let open = st
        .stream
        .open
        .expect("the monitor at start opened the audio");
    assert_eq!(open.config.output_channels, 0, "capture only");
    assert_eq!(open.config.loopback, None);
    assert!(!st.generator.armed && !st.generator.firing);
    let back = log_total(&mut c, MeasId(1));
    assert!(back >= logged, "the rig log carried on: {back} < {logged}");
    let deadline = Instant::now() + T;
    loop {
        run(&mut d, 1.2);
        let f = sub.frame(
            Duration::from_millis(200),
            |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > back),
        );
        if f.is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "the rig meter never metered");
    }
    // The generator has no output to play on.
    let tok = c.acquire();
    let e = c
        .try_arm_fire(
            tok,
            GeneratorSettings {
                signal: Signal::Pink,
                level: Dbfs(-40.0),
                band: None,
                outputs: vec![0],
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    drop((c, sub, d));
    h.shutdown();
}

/// The monitor at start reopens a recorded stream whose remote input could not be added
/// now (here: it names this very rig): an add-time refusal is for the operator, so the
/// audio opens with the input marked rather than retrying for ever with no meter up.
#[test]
fn monitor_at_start_keeps_a_remote_input_it_could_not_add() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-monitor-remote-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let w = c.welcome(Command::Hello {
        client: "test".into(),
    });
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    let rev = c.state().rig.rev;
    c.ok(Command::RigMonitorAtStart {
        base: rev,
        on: true,
    });
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, 1, REMOTE_BASE],
            remote_inputs: vec![RemoteInput {
                slot: 0,
                rig: RigId(w.rig_id.0 ^ 1),
                rig_name: "elsewhere".into(),
                channel: 0,
            }],
            ..stream(false)
        },
    });
    drop(c);
    h.shutdown();
    // The recorded input now names this rig, as a stream copied between rigs would.
    let mut rig = rig_json(dir.path());
    rig["monitor_stream"]["remote_inputs"][0]["rig"] = serde_json::to_value(w.rig_id).unwrap();
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec(&rig).unwrap(),
    )
    .unwrap();

    let (h, _backend) = start("rig-meas-monitor-remote-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let open = st
        .stream
        .open
        .expect("the monitor at start opened the audio");
    assert_eq!(open.config.remote_inputs.len(), 1);
    assert_eq!(
        st.remote.inputs.first().map(|i| i.audio),
        Some(RemoteAudio::OnThisRig)
    );
    drop(c);
    h.shutdown();
}

/// Reply warnings: `stream.close`, and `stream.open` of another input device, while a rig
/// meter exists say so in the reply; the same device again, or no rig meter, says nothing.
#[test]
fn stream_close_and_device_change_warn_of_rig_meters() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-warnings", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let warned = |c: &mut Client, cmd: Command| {
        let id = c.next_id();
        let r = c.call_req(ac2_proto::Request::new(id, cmd));
        assert!(r.result.is_ok(), "{:?}", r.result);
        r.warnings
    };
    // No rig meter: nothing to warn about.
    assert!(
        warned(
            &mut c,
            Command::StreamOpen {
                config: stream(false)
            }
        )
        .is_empty()
    );
    assert!(warned(&mut c, Command::StreamClose).is_empty());

    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    assert!(
        warned(
            &mut c,
            Command::StreamOpen {
                config: stream(false)
            }
        )
        .is_empty()
    );
    // The same device again.
    assert!(
        warned(
            &mut c,
            Command::StreamOpen {
                config: stream(false)
            }
        )
        .is_empty()
    );
    let dev = c.state().stream.open.unwrap().input_device;
    let other = StreamConfig {
        input_device: DeviceSelector::Id { id: dev },
        ..stream(false)
    };
    assert_eq!(
        warned(&mut c, Command::StreamOpen { config: other }),
        vec![ac2_proto::Warning::RigMonitorMoved {
            meas: vec![MeasId(1)]
        }]
    );
    assert_eq!(
        warned(&mut c, Command::StreamClose),
        vec![ac2_proto::Warning::RigMonitorBlind {
            meas: vec![MeasId(1)]
        }]
    );
    // Already closed: the meters were blind before this close.
    assert!(warned(&mut c, Command::StreamClose).is_empty());
    drop(c);
    h.shutdown();
}

/// Copies a saved session folder (flat: manifest, data files, subfolders of files).
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

#[test]
fn a_loaded_measurements_pane_references_follow_its_new_number() {
    // Rig X: its meter is 1, the stream's A and B are 2 and 3. B's panes draw A's group
    // with B's, A's live curve beside another rig's measurement 2, meter 1, A as a meter
    // (an SPL pane naming a moved id) and walk 1.
    let dx = tempfile::tempdir().unwrap();
    let (hx, _bx) = start("rig-meas-remap-x", dx.path());
    let (mut c, _sub) = connect(&hx, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasCreate {
        config: transfer("A"),
    });
    c.ok(Command::MeasCreate {
        config: transfer("B"),
    });
    let this = |what| PaneEntry {
        rig: RigRef::ThisRig,
        what,
    };
    let other = PaneEntry {
        rig: RigRef::Rig {
            id: ac2_proto::units::RigId(7),
            name: "ketunkolo".into(),
        },
        what: EntryRef::Live { meas: MeasId(2) },
    };
    let contents = |a: u32, walk: PaneContent| {
        vec![
            (
                PaneKind::Transfer,
                PaneContent::Curves {
                    entries: vec![
                        this(EntryRef::Group { meas: MeasId(3) }),
                        this(EntryRef::Group { meas: MeasId(a) }),
                    ],
                },
            ),
            (
                PaneKind::Transfer,
                PaneContent::Curves {
                    entries: vec![this(EntryRef::Live { meas: MeasId(a) }), other.clone()],
                },
            ),
            (
                PaneKind::Spl,
                PaneContent::Meter {
                    rig: RigRef::ThisRig,
                    meas: MeasId(1),
                },
            ),
            (
                PaneKind::Spl,
                PaneContent::Meter {
                    rig: RigRef::ThisRig,
                    meas: MeasId(a),
                },
            ),
            (PaneKind::Walk, walk),
        ]
    };
    let mut layout = None::<PaneLayout>;
    let walk = PaneContent::Walk {
        rig: RigRef::ThisRig,
        walk: ac2_proto::units::WalkId(2),
    };
    for (kind, content) in contents(2, walk) {
        let mut p = ac2_proto::samples::pane_layout().panes()[0].clone();
        p.kind = kind;
        p.content = content;
        let leaf = PaneLayout::Pane { pane: Box::new(p) };
        layout = Some(match layout {
            None => leaf,
            Some(l) => PaneLayout::Split {
                axis: ac2_proto::model::layout::SplitAxis::Row,
                ratio: 0.5,
                a: Box::new(l),
                b: Box::new(leaf),
            },
        });
    }
    c.ok(Command::MeasLayout {
        meas: MeasId(3),
        layout,
    });
    save(&mut c, "s");
    drop(c);
    hx.shutdown();

    // Rig Y holds meters 1 and 2: loading X's session moves A off 2 (to 4, past B's 3);
    // B keeps 3. Every reference of this rig to A follows it; the one naming meter 1 (a
    // rig meter, not in the file) still names it, and another rig's measurement 2 is that
    // rig's id, untouched. Walk ids are not renumbered by a load; walk 2 is not in the
    // stream, so its pane is pruned to nothing.
    let dy = tempfile::tempdir().unwrap();
    let (hy, _by) = start("rig-meas-remap-y", dy.path());
    let (mut c, _sub) = connect(&hy, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasCreate {
        config: rig_meter("Side"),
    });
    copy_dir(&dx.path().join("sessions/s"), &dy.path().join("sessions/s"));
    load(&mut c, "s");
    assert_eq!(
        listed(&mut c),
        vec![
            (1, "Stage".into(), MeasScope::Rig),
            (2, "Side".into(), MeasScope::Rig),
            (3, "B".into(), MeasScope::Session),
            (4, "A".into(), MeasScope::Session),
        ]
    );
    let st = c.state();
    let b = st.measurements.iter().find(|m| m.id == MeasId(3)).unwrap();
    let shown: Vec<(PaneKind, PaneContent)> = b
        .layout
        .as_ref()
        .unwrap()
        .panes()
        .iter()
        .map(|p| (p.kind, p.content.clone()))
        .collect();
    assert_eq!(shown, contents(4, PaneContent::Nothing));
    drop(c);
    hy.shutdown();
}

/// A start whose restore changes a rig meter (its pane naming a measurement the session
/// does not hold is pruned) writes the rig settings while starting: the rigs paired with
/// this one are in that write, so the next start still has them.
#[test]
fn a_rig_meter_changed_while_starting_keeps_the_paired_rigs() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-peers-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    drop(c);
    h.shutdown();

    let mut pane = ac2_proto::samples::pane_layout().panes()[0].clone();
    pane.kind = PaneKind::Spl;
    pane.content = PaneContent::Meter {
        rig: RigRef::ThisRig,
        meas: MeasId(9),
    };
    let layout = PaneLayout::Pane {
        pane: Box::new(pane),
    };
    let peer = RigPeer {
        rig: RigId(0x00ab_cdef_0123_4567),
        name: "rig-b".into(),
        ctrl: "tcp://127.0.0.1:9".into(),
        key: ac2_zmq::KeyPair::generate().unwrap().public.to_z85(),
    };
    let mut rj = rig_json(dir.path());
    rj["meters"][0]["layout"] = serde_json::to_value(&layout).unwrap();
    rj["peers"] = serde_json::to_value([&peer]).unwrap();
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec_pretty(&rj).unwrap(),
    )
    .unwrap();

    let (h, _backend) = start("rig-meas-peers-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(c.state().remote.peers, std::slice::from_ref(&peer));
    drop(c);
    h.shutdown();
    let rj = rig_json(dir.path());
    let meter: PaneLayout = serde_json::from_value(rj["meters"][0]["layout"].clone()).unwrap();
    assert_eq!(
        meter.panes()[0].content,
        PaneContent::Nothing,
        "the start pruned the meter's pane and wrote the rig settings"
    );
    let peers: Vec<RigPeer> = serde_json::from_value(rj["peers"].clone()).unwrap();
    assert_eq!(peers, [peer], "the paired rig is still in the rig settings");
}

/// The rig log directory's SPL log files (the band logs left out).
fn rig_log_files(dir: &Path) -> Vec<String> {
    let spl = dir.join("rig-logs").join(ac2_traces::session::SPL_DIR);
    let mut v: Vec<String> = std::fs::read_dir(spl)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".csv") && !n.ends_with(".bands.csv"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The rig log manifest's (meter, file) pairs.
fn manifest_logs(dir: &Path) -> Vec<(u32, String)> {
    let m = ac2_traces::session::read_manifest(&dir.join("rig-logs")).unwrap();
    m.spl_logs
        .iter()
        .map(|l| (l.meas.0, l.file.clone()))
        .collect()
}

/// One start of a daemon whose rig meter 1 is in the rig settings, running: the audio
/// opened, the meter metering until its log holds `rows` more rows than it came back with. Returns
/// the log's rows and the `leq` windows' measured seconds from a frame after them.
fn meter_one_start(name: &str, dir: &Path, rows: u64) -> (Vec<SplLogRow>, Vec<f32>) {
    let (h, backend) = start(name, dir);
    let (mut c, sub) = connect(&h, &[b"d/1/leq"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    // Running from the rig settings: nothing here edits the meter.
    assert!(c.meas(MeasId(1)).running);
    let want = log_total(&mut c, MeasId(1)) + rows;
    let mut d = driver(&backend);
    let deadline = Instant::now() + T;
    while log_total(&mut c, MeasId(1)) < want {
        assert!(Instant::now() < deadline, "the rig meter never logged");
        run(&mut d, 0.5);
    }
    let page = c.spl_log_page(Command::SplLogGet {
        meas: MeasId(1),
        log: SplLogWhich::Current,
        from: 0,
        max: 10_000,
    });
    let measured = loop {
        run(&mut d, 0.5);
        if let Some(f) = sub.frame(
            Duration::from_millis(200),
            |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > page.total),
        ) && let ac2_proto::FrameData::Leq(l) = f.data
        {
            break l.measured;
        }
        assert!(Instant::now() < deadline, "no leq frame");
    };
    drop((c, sub));
    shutdown_driving(h, Some(d));
    (page.rows, measured)
}

/// A rig meter provisioned in the rig settings with no log manifest beside it (a fresh
/// host, a lost manifest) and never edited: the first start writes the manifest, so the
/// next start carries its log on in the same file, its Leq windows holding both runs.
#[test]
fn a_rig_meter_without_a_manifest_carries_its_log_into_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-nomanifest-0", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: rig_meter("Stage"),
    });
    // Saved running: the starts below change nothing a manifest would name.
    c.ok(Command::MeasStart { meas: MeasId(1) });
    drop(c);
    h.shutdown();
    // The rig settings alone, as provisioned.
    std::fs::remove_dir_all(dir.path().join("rig-logs")).unwrap();

    let (first, _) = meter_one_start("rig-meas-nomanifest-1", dir.path(), 3);
    assert!(first.iter().all(|r| r.run == 0), "{first:?}");
    let files = rig_log_files(dir.path());
    assert_eq!(files.len(), 1, "{files:?}");

    let (rows, measured) = meter_one_start("rig-meas-nomanifest-2", dir.path(), 2);
    assert_eq!(
        rig_log_files(dir.path()),
        files,
        "the log went on in its file"
    );
    assert!(
        rows.len() > first.len() && rows.iter().any(|r| r.run >= 1),
        "the log carried on: {} rows after {}, runs {:?}",
        rows.len(),
        first.len(),
        rows.iter().map(|r| r.run).collect::<Vec<_>>()
    );
    let before: f32 = rows
        .iter()
        .filter(|r| r.run == 0)
        .map(|r| r.measured.0 as f32)
        .sum();
    assert!(before > 0.0);
    assert!(
        measured[0] > before + 0.5,
        "the minute window holds the first start's {before} s and the new run: {measured:?}"
    );
}

/// A manifest naming a measurement that is not a rig meter in the rig settings: its log
/// file is left where it is, the manifest is written without it, and the rig meter that is
/// still there carries on in its file.
#[test]
fn a_manifest_entry_of_no_rig_meter_is_left_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("rig-meas-unknown-0", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    for name in ["Stage", "Gone"] {
        c.ok(Command::MeasCreate {
            config: rig_meter(name),
        });
    }
    c.ok(Command::MeasStart { meas: MeasId(1) });
    drop(c);
    h.shutdown();
    let (first, _) = meter_one_start("rig-meas-unknown-1", dir.path(), 3);
    let both = manifest_logs(dir.path());
    assert_eq!(both.len(), 2, "{both:?}");
    let gone = both.iter().find(|(m, _)| *m == 2).unwrap().1.clone();
    let kept = both.iter().find(|(m, _)| *m == 1).unwrap().1.clone();

    let mut rj = rig_json(dir.path());
    let meters = rj["meters"].as_array_mut().unwrap();
    meters.retain(|m| m["config"]["name"] != "Gone");
    assert_eq!(meters.len(), 1);
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec_pretty(&rj).unwrap(),
    )
    .unwrap();

    let (rows, _) = meter_one_start("rig-meas-unknown-2", dir.path(), 2);
    assert!(
        rows.len() > first.len() && rows.iter().any(|r| r.run >= 1),
        "the kept meter's log carried on"
    );
    let rig_logs = dir.path().join("rig-logs");
    assert!(rig_logs.join(&gone).exists(), "{gone} left where it was");
    assert_eq!(manifest_logs(dir.path()), [(1, kept.clone())]);
}
