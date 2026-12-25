//! Autosave on the fake rig: a captured trace and its measurement are written shortly after
//! they change (one write per burst of edits), the status reaches clients as the `autosave`
//! entity, a restarted daemon comes back with them disarmed and without an audio I/O,
//! the previous autosave is kept as a backup, an unwritable directory shows as a failure,
//! another format version and `--no-restore` move the autosave aside.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ac2_proto::event::Patch;
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Change, Command, DelaySetArgs};
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(10);
/// The daemon's wait before writing again after a failed autosave write.
const RETRY: Duration = Duration::from_secs(10);

pub(crate) fn start(name: &str, dir: &Path, restore: bool) -> (Handle, ac2_audio::FakeBackend) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(&unique(name)));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore,
    });
    (Daemon::start(cfg).unwrap(), backend)
}

fn trace_data(c: &mut Client, id: TraceId) -> TraceData {
    c.trace_data(Command::TraceGet {
        trace: id,
        peaks: Vec::new(),
    })
}

/// The next `autosave` event matching `pred`.
pub(crate) fn autosave_event(sub: &Sub, pred: impl Fn(&Autosave) -> bool) -> Autosave {
    let e = sub
        .event(T, |e| matches!(&e.change, Change::Autosave(a) if pred(a)))
        .expect("autosave event");
    match e.change {
        Change::Autosave(a) => a,
        _ => unreachable!(),
    }
}

/// Stream open, a running transfer measurement with a result, a capture into slot 1.
pub(super) fn capture(h: &Handle, backend: &ac2_audio::FakeBackend, c: &mut Client) -> TraceMeta {
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let tf = Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/tf"]);
    let mut d = driver(backend);
    for _ in 0..4 {
        run(&mut d, 0.5);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    tf.frame(T, |f| matches!(f.data, ac2_proto::FrameData::Tf(_)))
        .expect("tf frame");
    c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "kept".into(),
        slot: Some(1),
    })
}

fn rename(c: &mut Client, t: &TraceMeta, name: &str) {
    let mut edit = t.edit.clone();
    edit.name = name.into();
    c.ok(Command::TraceUpdate { trace: t.id, edit });
}

/// From an empty daemon: a trace is captured, the status goes pending → saved, the daemon
/// restarts, and the trace (data and slot) and the measurement are back, disarmed, without
/// an audio I/O. The next change keeps the first autosave as the backup.
#[test]
fn traces_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("autosave-restart", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let first = c.state().autosave;
    assert_eq!(
        first,
        Autosave {
            state: AutosaveState::Saved,
            saved_at: None,
            log_failures: Vec::new(),
            rig_logs_held: false,
        }
    );

    let kept = capture(&h, &backend, &mut c);
    assert_eq!(kept.edit.owner, TraceOwner::Meas { meas: MeasId(1) });
    let kept_data = trace_data(&mut c, kept.id);
    // A colour changes how the running measurement is drawn, nothing of its job.
    let before = c.state().measurements[0].clone();
    let after = c.measurement(Command::MeasColour {
        meas: MeasId(1),
        colour: Some(ColourFamily::Neutral),
    });
    assert_eq!(after.colour, Some(ColourFamily::Neutral));
    assert_eq!(after.config_rev, before.config_rev);
    assert!(after.running);
    assert!(
        c.call(Command::MeasColour {
            meas: MeasId(1),
            colour: Some(ColourFamily::Hue { index: 8 }),
        })
        .is_err(),
        "no theme has a ninth hue"
    );
    // So does a layout: what clients show while it is selected.
    let layout = ac2_proto::samples::pane_layout();
    let after = c.measurement(Command::MeasLayout {
        meas: MeasId(1),
        layout: Some(layout.clone()),
        automatic: false,
    });
    assert_eq!(after.layout, Some(layout.clone()));
    assert_eq!(after.config_rev, before.config_rev);
    assert!(after.running);
    let mut bad = layout.clone();
    if let ac2_proto::model::PaneLayout::Split { ratio, .. } = &mut bad {
        *ratio = 1.0;
    }
    assert!(
        c.call(Command::MeasLayout {
            meas: MeasId(1),
            layout: Some(bad),
            automatic: false,
        })
        .is_err(),
        "a split that leaves one side no room"
    );
    let mut bad = layout.clone();
    bad.panes_mut()[0].levels.transfer =
        Some(ac2_proto::model::layout::LevelRange { lo: 6.0, hi: -24.0 });
    assert!(
        c.call(Command::MeasLayout {
            meas: MeasId(1),
            layout: Some(bad),
            automatic: false,
        })
        .is_err(),
        "a level range upside down"
    );
    // A settings change keeps it.
    let kept_layout = c
        .update_ok(MeasId(1), after.config.clone())
        .measurement()
        .layout;
    assert_eq!(kept_layout, Some(layout.clone()));
    // A sweep measurement is restored with its settings (and never as running).
    let sweep = MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: "Genelec 1 m".into(),
        kind: MeasKind::Sweep {
            config: SweepConfig {
                reference_input: 0,
                measurement_inputs: vec![1],
                crosstalk_inputs: Vec::new(),
                outputs: vec![0],
                levels: vec![Dbfs(-50.0)],
                sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
                repeats: 2,
                gate: None,
                tail: None,
                lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
                resolution: ac2_proto::model::Resolution::FortyEighth,
            },
        },
        stimulus: None,
    };
    c.ok(Command::MeasCreate {
        config: sweep.clone(),
    });
    autosave_event(&sub, |a| a.state == AutosaveState::Pending);
    let saved = autosave_event(&sub, |a| a.state == AutosaveState::Saved);
    let saved_at = saved.saved_at.expect("saved_at");
    assert_eq!(c.state().autosave, saved);
    assert!(dir.path().join("autosave/session.json").exists());
    assert!(!dir.path().join("autosave/session.prev.json").exists());
    drop((c, sub));
    h.shutdown();

    let (h, _backend) = start("autosave-restart-2", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert_eq!(st.traces, vec![kept.clone()]);
    assert_eq!(st.traces[0].edit.slot, Some(1));
    let back = trace_data(&mut c, kept.id);
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back.mag_db), bits(&kept_data.mag_db));
    assert_eq!(st.measurements.len(), 2);
    assert_eq!(st.measurements[0].config, transfer("main"));
    assert_eq!(st.measurements[1].config, sweep);
    assert_eq!(st.measurements[0].colour, Some(ColourFamily::Neutral));
    assert_eq!(st.measurements[1].colour, None);
    assert_eq!(st.measurements[0].layout, Some(layout));
    assert_eq!(st.measurements[1].layout, None);
    assert!(!st.measurements[1].running);
    assert_eq!(
        st.traces[0].edit.owner,
        TraceOwner::Meas { meas: MeasId(1) }
    );
    assert!(st.stream.open.is_none(), "no audio I/O is opened");
    assert!(!st.generator.armed() && !st.generator.firing());
    assert_eq!(st.generator.owner(), None);
    assert_eq!(
        st.autosave,
        Autosave {
            state: AutosaveState::Saved,
            saved_at: Some(saved_at),
            log_failures: Vec::new(),
            rig_logs_held: false,
        }
    );

    // A change after the restore: written again, the restored autosave becomes the backup.
    rename(&mut c, &kept, "renamed");
    // (The restore's own status may still be queued on a subscriber that connected first.)
    let again = autosave_event(&sub, |a| {
        a.state == AutosaveState::Saved && a.saved_at != Some(saved_at)
    });
    assert!(again.saved_at.expect("saved_at") > saved_at);
    let prev = ac2_traces::session::read_manifest_named(
        &dir.path().join("autosave"),
        ac2_traces::session::PREV_MANIFEST,
    )
    .unwrap();
    assert_eq!(prev.saved_at, saved_at);
    assert_eq!(prev.traces[0].meta.edit.name, "kept");
    let cur = ac2_traces::session::read_manifest(&dir.path().join("autosave")).unwrap();
    assert_eq!(cur.traces[0].meta.edit.name, "renamed");
    drop((c, sub));
    h.shutdown();
}

/// A burst of edits is one write, after the edits stop.
#[test]
fn slow_a_burst_of_edits_is_one_write() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("autosave-burst", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let t = c.import_trace(Import {
        file_name: "target.txt".into(),
        format: ImportFormat::Auto,
        role: ImportRole::Target,
        ir: None,
        content: Blob(b"20 -3.0\n1000 0.0\n20000 -6.0\n".to_vec()),
        owner: ac2_proto::model::TraceOwner::Imported,
    });
    autosave_event(&sub, |a| a.state == AutosaveState::Saved);

    let mut last = Instant::now();
    for i in 0..5 {
        rename(&mut c, &t, &format!("edit {i}"));
        last = Instant::now();
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while let Some(e) = sub.event(deadline.saturating_duration_since(Instant::now()), |e| {
        matches!(e.change, Change::Autosave(_))
    }) {
        if let Change::Autosave(a) = e.change {
            if a.state == AutosaveState::Saved {
                assert!(
                    last.elapsed() >= Duration::from_millis(1400),
                    "written {:?} after the last edit",
                    last.elapsed()
                );
            }
            events.push(a.state);
        }
    }
    assert_eq!(events, [AutosaveState::Pending, AutosaveState::Saved]);
    let cur = ac2_traces::session::read_manifest(&dir.path().join("autosave")).unwrap();
    assert_eq!(cur.traces[0].meta.edit.name, "edit 4");
    drop((c, sub));
    h.shutdown();
}

/// A change made just before shutdown is written on the way out.
#[test]
fn shutdown_writes_what_is_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("autosave-flush", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spl("level", 1),
    });
    drop(c);
    h.shutdown();
    let m = ac2_traces::session::read_manifest(&dir.path().join("autosave")).unwrap();
    assert_eq!(m.measurements.len(), 1);
    assert_eq!(m.measurements[0].config, spl("level", 1));
}

/// A directory that cannot be written shows as a failure with the file system's reason.
#[cfg(unix)]
#[test]
fn an_unwritable_directory_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    // Nothing there yet, and the parent refuses a new directory.
    let parent = dir.path().join("locked");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
    let unlock = || std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755));
    if std::fs::create_dir(parent.join("probe")).is_ok() {
        unlock().unwrap();
        assert!(
            std::env::var_os("CI").is_none(),
            "a read-only directory had no effect under CI"
        );
        return;
    }
    let (h, _backend) = start("autosave-fail", &parent, true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spl("level", 1),
    });
    let a = autosave_event(&sub, |a| matches!(a.state, AutosaveState::Failed { .. }));
    let AutosaveState::Failed { reason } = &a.state else {
        unreachable!()
    };
    assert!(reason.contains("locked"), "{reason}");
    assert_eq!(a.saved_at, None);
    assert_eq!(c.state().autosave, a);
    drop((c, sub));
    h.shutdown();
    unlock().unwrap();
}

/// A path the autosave cannot even be looked for at (a file where its parent should be)
/// is not "nothing there": it is reported, and autosave is off for the run.
// Windows reports a path through a file as not found, which is nothing there.
#[cfg(unix)]
#[test]
fn an_autosave_path_that_cannot_be_looked_at_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"").unwrap();
    let (h, _backend) = start("autosave-blocked", &blocker, true);
    let (mut c, sub) = connect(&h, &[]);
    let st = c.state();
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(d.kind, StateFile::Autosave);
    assert_eq!(d.set_aside_as, None);
    assert!(d.reason.contains("Not a directory"), "{}", d.reason);
    assert_eq!(
        st.autosave.state,
        AutosaveState::OffThisRun {
            reason: "autosave path unusable (not a directory); fix it, restart ac2d".into()
        }
    );
    assert_eq!(std::fs::read(&blocker).unwrap(), b"");
    drop((c, sub));
    h.shutdown();
}

/// The same with `--no-restore`: no free name is looked for where none can be, the daemon
/// starts, autosave off for the run.
// Windows reports a path through a file as not found, which is nothing there.
#[cfg(unix)]
#[test]
fn no_restore_with_a_file_as_parent_starts_held() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"").unwrap();
    let (h, _backend) = start("autosave-blocked-no-restore", &blocker, false);
    let (mut c, sub) = connect(&h, &[]);
    assert_eq!(
        c.state().autosave.state,
        AutosaveState::OffThisRun {
            reason: "autosave path unusable (not a directory); fix it, restart ac2d".into()
        }
    );
    assert_eq!(std::fs::read(&blocker).unwrap(), b"");
    drop((c, sub));
    h.shutdown();
}

/// An SPL meter's log the daemon cannot write shows in the `autosave` entity (which meter,
/// which log, a reason, since when) and clears once the log is written again: the write
/// after a failed one waits out `RETRY` (10 s), hence `slow_`.
#[test]
fn slow_a_log_that_cannot_be_written_is_reported_until_it_is() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the log directory should be.
    let blocker = dir
        .path()
        .join("autosave")
        .join(ac2_traces::session::SPL_DIR);
    std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    std::fs::write(&blocker, b"").unwrap();
    let (h, _backend) = start("autosave-log-fail", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    let a = autosave_event(&sub, |a| !a.log_failures.is_empty());
    let f = &a.log_failures[0];
    assert_eq!((f.meas, f.log), (MeasId(1), MeterLog::Spl));
    assert!(!f.reason.is_empty());
    assert!(f.since.0 > 0);
    assert_eq!(c.state().autosave.log_failures, a.log_failures);

    // The disk is fixed; the next write of the autosave tries the log again. The whole
    // autosave failed on the same path, so that write waits out the retry delay counted
    // from the failure, which a slow runner can place right at the edge of `T`.
    let _ = std::fs::remove_file(&blocker);
    c.ok(Command::MeasCreate {
        config: spl("other", 1),
    });
    sub.event(
        RETRY + T,
        |e| matches!(&e.change, Change::Autosave(a) if a.log_failures.is_empty()),
    )
    .expect("autosave event without log failures");
    assert!(c.state().autosave.log_failures.is_empty());
    drop((c, sub));
    h.shutdown();
}

fn write_autosave(dir: &Path, version: Option<u32>) -> PathBuf {
    let (h, _backend) = start("autosave-seed", dir, true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spl("level", 1),
    });
    drop(c);
    h.shutdown();
    let p = dir.join("autosave");
    if let Some(v) = version {
        let m = p.join("session.json");
        let text = std::fs::read_to_string(&m).unwrap();
        let other = text.replace(
            &format!("\"version\": {}", ac2_traces::session::VERSION),
            &format!("\"version\": {v}"),
        );
        assert_ne!(text, other);
        std::fs::write(&m, other).unwrap();
    }
    p
}

/// An autosave of another session format version is set aside, not deleted; the daemon
/// starts empty.
#[test]
fn another_version_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    write_autosave(dir.path(), Some(999));
    let (h, _backend) = start("autosave-version", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert!(st.measurements.is_empty());
    assert!(!dir.path().join("autosave").exists());
    assert!(dir.path().join("autosave.v999/session.json").exists());
    drop(c);
    h.shutdown();
}

/// `--no-restore`: an empty start, the autosave kept aside.
#[test]
fn no_restore_starts_empty() {
    let dir = tempfile::tempdir().unwrap();
    write_autosave(dir.path(), None);
    let (h, _backend) = start("autosave-norestore", dir.path(), false);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    assert!(c.state().measurements.is_empty());
    let aside = ac2_traces::session::read_manifest(&dir.path().join("autosave.unrestored"));
    assert_eq!(aside.unwrap().measurements.len(), 1);
    drop(c);
    h.shutdown();
}

fn log_page(c: &mut Client, meas: MeasId) -> SplLogPage {
    c.spl_log_page(Command::SplLogGet {
        meas,
        log: SplLogWhich::Current,
        from: 0,
        max: 1000,
    })
}

/// The SPL log file the autosave's manifest names, and its rows.
fn spl_file(dir: &Path) -> (String, usize) {
    let (s, on_disk) =
        ac2_traces::session::load_named(&dir.join("autosave"), ac2_traces::session::MANIFEST)
            .unwrap();
    (on_disk[0].file.clone(), s.spl_logs[0].rows.len())
}

/// An SPL meter's per-second log is in the autosave: after a restart the meter, its Leq
/// windows and every logged second are back. The log growing is not an autosave write: the
/// rows are appended to one file, which carries on after the restart.
#[test]
fn slow_spl_log_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("autosave-spl", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    autosave_event(&sub, |a| a.state == AutosaveState::Saved);
    let mut d = driver(&backend);
    run(&mut d, 3.5);
    let deadline = Instant::now() + T;
    let logged = loop {
        let p = log_page(&mut c, MeasId(1));
        if p.total >= 3 {
            break p;
        }
        assert!(Instant::now() < deadline, "seconds never logged");
        run(&mut d, 0.1);
    };
    assert!(logged.rows.iter().all(|r| r.measured == Seconds(1.0)));
    // Logging seconds is no change to write.
    assert!(
        sub.event(Duration::from_secs(2), |e| matches!(
            e.change,
            Change::Autosave(_)
        ))
        .is_none(),
        "an autosave while only the log grew"
    );
    drop((c, sub));
    h.shutdown();
    let (file, rows) = spl_file(dir.path());
    assert!(
        rows >= logged.rows.len(),
        "the last rows are written at shutdown"
    );

    let (h, _backend) = start("autosave-spl-2", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert_eq!(st.measurements.len(), 1);
    assert_eq!(st.spl_logs.len(), 1);
    assert_eq!(st.spl_logs[0].windows.len(), 5);
    let back = log_page(&mut c, MeasId(1));
    assert!(back.total >= logged.total);
    for (a, b) in back.rows.iter().zip(&logged.rows) {
        assert_eq!(
            (a.start, a.measured, a.sensitivity),
            (b.start, b.measured, b.sensitivity)
        );
        assert!((a.laeq.0 - b.laeq.0).abs() < 1e-3 || a.laeq.0 == b.laeq.0);
    }
    drop(c);
    h.shutdown();

    // Running again after the restart: the run clock starts where the log does, not at
    // the restart, and the time the daemon was down is a gap.
    let (h, backend) = start("autosave-spl-3", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt", b"d/1/leq"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let mut d = driver(&backend);
    let deadline = Instant::now() + T;
    let run_after = loop {
        run(&mut d, 1.2);
        let f = sub.frame(
            Duration::from_millis(200),
            |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > back.total),
        );
        if let Some(f) = f
            && let ac2_proto::FrameData::Leq(l) = f.data
        {
            break l.meta.run.expect("a run");
        }
        assert!(Instant::now() < deadline, "no leq frame after the restart");
    };
    assert_eq!(run_after.started_at, logged.rows[0].start);
    assert!(run_after.until.0 > logged.rows[logged.rows.len() - 1].start.0);
    assert!(run_after.gaps.0 >= 0.0);
    assert!(!run_after.trimmed);
    let total = log_page(&mut c, MeasId(1)).total;
    drop((c, sub));
    h.shutdown();
    // The same file, appended to across the restarts, holds every row.
    let (again, rows) = spl_file(dir.path());
    assert_eq!(again, file);
    assert_eq!(rows as u64, total);
}

fn read_json(p: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn write_json(p: &Path, v: &serde_json::Value) {
    std::fs::write(p, serde_json::to_string_pretty(v).unwrap()).unwrap();
}

/// The first value under `key` anywhere in `v`.
fn find_mut<'a>(v: &'a mut serde_json::Value, key: &str) -> Option<&'a mut serde_json::Value> {
    match v {
        serde_json::Value::Object(m) => {
            if m.contains_key(key) {
                return m.get_mut(key);
            }
            m.values_mut().find_map(|x| find_mut(x, key))
        }
        serde_json::Value::Array(a) => a.iter_mut().find_map(|x| find_mut(x, key)),
        _ => None,
    }
}

/// The directories beside the autosave whose names start with `prefix`.
fn beside(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect()
}

/// A measurement the autosave holds that this build refuses (a dynamics burst shorter than
/// the 3 carrier periods a check added since requires) costs only itself: the other
/// measurements and their traces are restored, the refused one is reported by id, name and
/// reason and kept as a session of its own beside the autosave, and the trace it owned stays,
/// filed under no measurement. The next write leaves it out, so the next start finds nothing
/// to set aside.
#[test]
fn a_refused_measurement_costs_only_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("autosave-item-seed", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let kept = capture(&h, &backend, &mut c);
    let kept_data = trace_data(&mut c, kept.id);
    let orphan = c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "orphan".into(),
        slot: Some(2),
    });
    let vca = c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "VCA".into(),
            kind: MeasKind::Dynamics {
                config: DynamicsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![1],
                    outputs: vec![0],
                    carrier: Hz(100.0),
                    onset: DynamicsOnset::Zero,
                    pilot: Dbfs(-33.0),
                    bursts: vec![Dbfs(-20.0)],
                    durations: vec![Seconds(0.05), Seconds(0.1)],
                    rest_max: Seconds(4.0),
                },
            },
            stimulus: None,
        },
    });
    let level = c.measurement(Command::MeasCreate {
        config: spl("level", 1),
    });
    drop(c);
    h.shutdown();

    // A file this build wrote, but with a burst that today's check refuses, and the second
    // trace filed under that measurement.
    let m = dir.path().join("autosave/session.json");
    let mut v = read_json(&m);
    let meas = v["measurements"].as_array_mut().unwrap();
    let saved = meas
        .iter_mut()
        .find(|x| x["id"] == serde_json::json!(vca.id.0))
        .unwrap();
    *find_mut(saved, "durations").unwrap() = serde_json::json!([0.003, 0.1]);
    let traces = v["traces"].as_array_mut().unwrap();
    let t = traces
        .iter_mut()
        .find(|x| x.to_string().contains("\"orphan\""))
        .unwrap();
    *find_mut(t, "owner").unwrap() = serde_json::json!({ "type": "meas", "meas": vca.id.0 });
    write_json(&m, &v);

    let (h, _backend) = start("autosave-item", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    let ids: Vec<MeasId> = st.measurements.iter().map(|m| m.id).collect();
    assert_eq!(
        ids,
        [MeasId(1), level.id],
        "the rest of the session is restored"
    );
    assert_eq!(st.traces.len(), 2);
    let back = trace_data(&mut c, kept.id);
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back.mag_db), bits(&kept_data.mag_db));
    assert_eq!(back.meta.edit, kept_data.meta.edit);
    let o = st.traces.iter().find(|t| t.id == orphan.id).unwrap();
    assert_eq!(
        o.edit.owner,
        TraceOwner::Imported,
        "kept, as meas.delete keeps"
    );
    let damaged = &st.rig.damaged_files;
    assert_eq!(damaged.len(), 1, "{damaged:?}");
    let d = &damaged[0];
    assert_eq!(d.kind, StateFile::Autosave);
    assert!(
        d.reason.contains(&format!("measurement {} (VCA)", vca.id))
            && d.reason.contains("shorter than 3 carrier periods"),
        "{}",
        d.reason
    );
    let aside = PathBuf::from(d.set_aside_as.as_ref().unwrap());
    assert_eq!(
        beside(dir.path(), "autosave.set-aside-"),
        std::slice::from_ref(&aside)
    );
    assert!(beside(dir.path(), "autosave.damaged").is_empty());
    let kept_aside = ac2_traces::session::read_manifest(&aside).unwrap();
    assert_eq!(kept_aside.measurements.len(), 1);
    assert_eq!(kept_aside.measurements[0].id, vca.id);
    drop(c);
    h.shutdown();

    let written = ac2_traces::session::read_manifest(&dir.path().join("autosave")).unwrap();
    assert!(written.measurements.iter().all(|m| m.id != vca.id));
    let (h, _backend) = start("autosave-item-again", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    assert_eq!(st.measurements.len(), 2);
    assert_eq!(beside(dir.path(), "autosave.set-aside-").len(), 1);
    drop(c);
    h.shutdown();
}

/// A transfer delay the live commands would refuse costs its measurement, set aside; the
/// session it was the only measurement of starts empty.
#[test]
fn an_autosave_with_a_delay_out_of_range_sets_its_measurement_aside() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("autosave-delay-seed", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: transfer("tf"),
    });
    drop(c);
    h.shutdown();
    let m = dir.path().join("autosave/session.json");
    let mut v = read_json(&m);
    v["measurements"][0]["delay"] =
        serde_json::json!({ "applied": 1e12, "nudged": 0.0, "tracking": false });
    write_json(&m, &v);

    let (h, _backend) = start("autosave-delay", dir.path(), true);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert!(st.measurements.is_empty());
    assert_eq!(st.rig.damaged_files.len(), 1);
    assert!(
        st.rig.damaged_files[0]
            .reason
            .contains("measurement 1 (tf)"),
        "{}",
        st.rig.damaged_files[0].reason
    );
    assert_eq!(beside(dir.path(), "autosave.set-aside-").len(), 1);
    assert!(beside(dir.path(), "autosave.damaged").is_empty());
    drop(c);
    h.shutdown();
}

/// A delay set while everything is on disk: its commit makes the autosave pending, a commit
/// of its own right after it. The delay's rev stays that of the delay's commit, in the
/// event, in the reply and in the frames computed under it, and the daemon goes on.
#[test]
fn a_delay_moved_on_a_saved_session_keeps_its_own_rev() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start("autosave-delay-rev", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let mut d = driver(&backend);
    run(&mut d, 0.5);
    autosave_event(&sub, |a| a.state == AutosaveState::Saved);
    while c.state().autosave.state != AutosaveState::Saved {
        autosave_event(&sub, |a| a.state == AutosaveState::Saved);
    }
    let set = c.delay(Command::DelaySet(DelaySetArgs {
        meas: MeasId(1),
        delay: Seconds(0.002),
    }));
    let moved = sub
        .event(
            T,
            |e| matches!(&e.change, Change::Delay(Patch::Set(d)) if d.applied == set.applied),
        )
        .expect("the delay's event");
    assert_eq!(moved.rev, set.rev);
    let pending = sub
        .event(T, |e| matches!(&e.change, Change::Autosave(_)))
        .expect("the autosave turns pending");
    assert!(pending.rev > set.rev);
    let tf = Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/tf"]);
    run(&mut d, 0.5);
    tf.frame(T, |f| {
        f.stamp.config_rev == set.rev
            && matches!(&f.data, ac2_proto::FrameData::Tf(t) if t.meta.delay == set.applied)
    })
    .expect("a frame under the delay's rev");
    h.shutdown();
}
