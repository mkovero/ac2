//! A state file of another format version that cannot be renamed aside (its directory
//! read-only): never written over, and the entry says so and what the
//! run is held to.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_file::VERSION as RIG_VERSION;
use crate::rig_meas::rig_meter;
use crate::set_aside::{
    LOST, RIG_METER, ceiling, curve, entry, meters, meters_for, meters_then, old_rig_json,
    set_version, shown, start_with,
};
use ac2_traces::session::VERSION as SESSION_VERSION;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ac2_proto::model::*;
use ac2_proto::spl_log;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode};
use ac2d::Handle;
use common::*;

/// `dir` read-only while held; writable again when dropped, a failed assertion included,
/// so the temporary directory can be removed.
struct ReadOnly<'a>(&'a Path);

impl Drop for ReadOnly<'_> {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// Makes `dir` read-only; `None` when read-only does not stop a write here (a run with
/// rights over every file), so the test has nothing to show. On CI that is a failure: a
/// test that passes without testing hides the gap.
fn read_only(dir: &Path) -> Option<ReadOnly<'_>> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let guard = ReadOnly(dir);
    let probe = dir.join(".probe");
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        assert!(
            std::env::var_os("CI").is_none(),
            "a read-only directory is writable for this user: nothing tested"
        );
        eprintln!("skipped: a read-only directory is writable for this user");
        return None;
    }
    Some(guard)
}

/// `rig.json` of another version that cannot be renamed aside: left in place, never
/// written over; the entry says so, and that the level the start began at cannot be
/// raised for the run, while a lowering takes force.
#[test]
fn rig_settings_of_another_version_that_cannot_be_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let ro = dir.join("ro");
    std::fs::create_dir(&ro).unwrap();
    let (file, bytes, found) = old_rig_json(&ro);
    let Some(_guard) = read_only(&ro) else {
        return;
    };

    let (h, backend) = start_with("set-aside-rig-json-ro", dir, true, |cfg| {
        cfg.rig_settings = Some(file.clone());
    });
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(ceiling(&mut c, -40.0, true), Err(ErrorCode::Refused));
    assert_eq!(ceiling(&mut c, -60.0, false).unwrap().ceiling, Dbfs(-60.0));
    drop(c);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::RigSettings, found, RIG_VERSION);
    assert_eq!(d.path, shown(&file));
    assert_eq!(d.set_aside_as, None);
    assert_eq!(d.start_max_level, Some(Dbfs(-50.0)));
    assert!(d.reason.starts_with("never written over ("), "{}", d.reason);
    assert!(
        d.reason.contains(&format!(
            "); no max level read: this start began at −50.0 dBFS, and it cannot be raised \
             until the file is moved away and ac2d restarted (a lowering takes force for this \
             run); {LOST}"
        )),
        "{}",
        d.reason
    );
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "never written over");
}

/// The calibration store of another version that cannot be renamed aside: left in place,
/// never written over, and the store empty and read-only for the run.
#[test]
fn a_calibration_store_of_another_version_that_cannot_be_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let ro = dir.join("ro");
    std::fs::create_dir(&ro).unwrap();
    let store = ro.join("calibrations.json");
    let at_ro = |cfg: &mut ac2d::DaemonConfig| cfg.cal_store = Some(store.clone());
    let (h, _backend) = start_with("set-aside-cal-ro-seed", dir, false, at_ro);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::CalCurveImport(curve()));
    drop(c);
    h.shutdown();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    let reads = u32::try_from(written["version"].as_u64().unwrap()).unwrap();
    let found = reads - 1;
    let bytes = set_version(&store, found);
    let Some(_guard) = read_only(&ro) else {
        return;
    };

    let (h, backend) = start_with("set-aside-cal-ro", dir, false, at_ro);
    let (mut c, _sub) = connect(&h, &[]);
    let e = c.call(Command::CalCurveImport(curve())).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    drop(c);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::Calibrations, found, reads);
    assert_eq!(d.path, shown(&store));
    assert_eq!(d.set_aside_as, None);
    assert_eq!(
        d.reason,
        "never written over; the store is empty and read-only until the \
         file is moved away and ac2d restarted"
    );
    assert!(st.mics.is_empty(), "{:?}", st.mics);
    assert_eq!(std::fs::read(&store).unwrap(), bytes, "never written over");
}

/// Every file under `dir` and its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else {
                out.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Longer than the autosave waits after a change before it writes (1.5 s).
const PAST_AN_AUTOSAVE: Duration = Duration::from_secs(2);

/// Which session folder a test holds.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    Autosave,
    RigLogs,
}

/// A session folder of `which` with a log in it, inside `<tmp>/ro`: the autosave with a
/// logging session meter, or the rig logs of a logging rig meter.
struct Seeded {
    tmp: tempfile::TempDir,
    which: Which,
    folder: PathBuf,
}

impl Seeded {
    fn new(which: Which, name: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let ro = tmp.path().join("ro");
        std::fs::create_dir(&ro).unwrap();
        let folder = ro.join(match which {
            Which::Autosave => "autosave",
            Which::RigLogs => "rig-logs",
        });
        let s = Self { tmp, which, folder };
        if which == Which::RigLogs {
            let (h, _backend) = s.start(&format!("{name}-provision"), true);
            let (mut c, _sub) = connect(&h, &[]);
            c.ok(Command::MeasCreate {
                config: rig_meter("Stage"),
            });
            c.ok(Command::MeasStart { meas: RIG_METER });
            drop(c);
            h.shutdown();
        }
        let (h, backend) = s.start(&format!("{name}-seed"), true);
        meters_for(h, &backend, &s.also(), Duration::ZERO);
        let logs = files(&s.folder);
        assert!(
            logs.keys().any(|p| p.starts_with(s.folder.join("spl"))),
            "{logs:?}"
        );
        s
    }

    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    /// The meters a run waits for: the rig meter when it is the rig logs.
    fn also(&self) -> Vec<MeasId> {
        match self.which {
            Which::Autosave => Vec::new(),
            Which::RigLogs => vec![RIG_METER],
        }
    }

    fn start(&self, name: &str, restore: bool) -> (Handle, ac2_audio::FakeBackend) {
        let folder = self.folder.clone();
        let which = self.which;
        start_with(name, self.dir(), false, move |cfg| match which {
            Which::Autosave => {
                cfg.autosave = Some(ac2d::AutosaveConfig {
                    dir: folder,
                    restore,
                });
            }
            Which::RigLogs => cfg.rig_logs = Some(folder),
        })
    }

    /// The folder's manifest moved to the previous one's name, as a cut between a write's
    /// rename and its new manifest leaves it.
    fn only_previous(&self) {
        std::fs::rename(
            self.folder.join("session.json"),
            self.folder.join("session.prev.json"),
        )
        .unwrap();
    }

    /// A start with the folder's parent read-only (the folder itself writable), lingering
    /// past an autosave's wait; the state then, and the folder unchanged throughout.
    fn held_run(&self, name: &str, restore: bool) -> Option<State> {
        let before = files(&self.folder);
        let _guard = read_only(self.folder.parent().unwrap())?;
        let (h, backend) = self.start(name, restore);
        let st = meters_for(h, &backend, &self.also(), PAST_AN_AUTOSAVE);
        assert_eq!(files(&self.folder), before, "the old folder as it was");
        Some(st)
    }
}

const AUTOSAVE_HELD: &str = "started with an empty session; never written over; the session is not \
     autosaved until the folder is moved away and ac2d restarted";
const RIG_LOGS_HELD: &str = "the rig meters' logs and Leq windows start anew; never written over; \
     the rig meters meter without a log, their Leq windows not kept across a restart, until \
     the folder is moved away and ac2d restarted";

fn off_this_run(reason: &str) -> AutosaveState {
    AutosaveState::OffThisRun {
        reason: reason.into(),
    }
}

/// The autosave of another session format version that cannot be renamed aside: left in
/// place and never written over, after a meter was made and the autosave's wait passed,
/// and after the shutdown. The start is empty and autosaves nothing for the run, saying so
/// in the entry and the autosave status; it still meters.
#[test]
fn an_autosave_of_another_version_that_cannot_be_set_aside() {
    let s = Seeded::new(Which::Autosave, "held-autosave");
    let found = SESSION_VERSION - 1;
    set_version(&s.folder.join("session.json"), found);
    let Some(st) = s.held_run("held-autosave", true) else {
        return;
    };
    let d = entry(&st, StateFile::Autosave, found, SESSION_VERSION);
    assert_eq!(
        (d.path.clone(), d.set_aside_as.clone()),
        (shown(&s.folder), None)
    );
    assert_eq!(d.reason, AUTOSAVE_HELD);
    assert_eq!(
        st.autosave.state,
        off_this_run("autosave folder of another format; move it away, restart ac2d")
    );
    assert!(
        st.measurements
            .iter()
            .any(|m| m.config.name == "check" && m.running)
    );
    assert!(!st.autosave.rig_logs_held);
}

/// The same when only the previous manifest is there, of another version.
#[test]
fn an_autosave_with_only_a_previous_manifest_of_another_version_is_held() {
    let s = Seeded::new(Which::Autosave, "held-autosave-prev");
    let found = SESSION_VERSION - 1;
    set_version(&s.folder.join("session.json"), found);
    s.only_previous();
    let Some(st) = s.held_run("held-autosave-prev", true) else {
        return;
    };
    let d = entry(&st, StateFile::Autosave, found, SESSION_VERSION);
    assert_eq!(d.reason, AUTOSAVE_HELD);
    assert!(matches!(
        st.autosave.state,
        AutosaveState::OffThisRun { .. }
    ));
}

/// A damaged autosave (no manifest readable) that cannot be set aside: held the same way,
/// the reason worded for damage.
#[test]
fn a_damaged_autosave_that_cannot_be_set_aside_is_held() {
    let s = Seeded::new(Which::Autosave, "held-autosave-damaged");
    std::fs::write(s.folder.join("session.json"), b"{").unwrap();
    let _ = std::fs::remove_file(s.folder.join("session.prev.json"));
    let Some(st) = s.held_run("held-autosave-damaged", true) else {
        return;
    };
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(
        (d.kind, d.cause),
        (StateFile::Autosave, SetAsideCause::Damaged)
    );
    assert_eq!(d.set_aside_as, None);
    assert!(
        d.reason.ends_with(&format!("; {AUTOSAVE_HELD}")),
        "{}",
        d.reason
    );
    assert_eq!(
        st.autosave.state,
        off_this_run("autosave folder unreadable; move it away, restart ac2d")
    );
}

/// `--no-restore` with an autosave that cannot be moved out of the way: not written this
/// run either.
#[test]
fn no_restore_with_an_autosave_that_cannot_be_moved_is_held() {
    let s = Seeded::new(Which::Autosave, "held-no-restore");
    let Some(st) = s.held_run("held-no-restore", false) else {
        return;
    };
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    assert_eq!(
        st.autosave.state,
        off_this_run("autosave folder not moved (--no-restore); move it, restart ac2d")
    );
}

/// The rig meters' log folder of another session format version that cannot be renamed
/// aside: never written over. The rig meter comes from the rig settings
/// and meters, without a log on disk for the run, and the entry says so.
#[test]
fn rig_logs_of_another_version_that_cannot_be_set_aside() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs");
    let found = SESSION_VERSION - 1;
    set_version(&s.folder.join("session.json"), found);
    let Some(st) = s.held_run("held-rig-logs", true) else {
        return;
    };
    let d = entry(&st, StateFile::RigLogs, found, SESSION_VERSION);
    assert_eq!(
        (d.path.clone(), d.set_aside_as.clone()),
        (shown(&s.folder), None)
    );
    assert_eq!(d.reason, RIG_LOGS_HELD);
    assert!(
        st.measurements
            .iter()
            .any(|m| m.id == RIG_METER && m.running)
    );
    assert!(st.autosave.rig_logs_held);
}

/// The same with only the previous manifest there, of another version.
#[test]
fn rig_logs_with_only_a_previous_manifest_of_another_version_are_held() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs-prev");
    let found = SESSION_VERSION - 1;
    set_version(&s.folder.join("session.json"), found);
    s.only_previous();
    let Some(st) = s.held_run("held-rig-logs-prev", true) else {
        return;
    };
    let d = entry(&st, StateFile::RigLogs, found, SESSION_VERSION);
    assert_eq!(d.reason, RIG_LOGS_HELD);
    assert!(st.autosave.rig_logs_held);
}

/// Damaged rig logs that cannot be set aside: held the same way.
#[test]
fn damaged_rig_logs_that_cannot_be_set_aside_are_held() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs-damaged");
    std::fs::write(s.folder.join("session.json"), b"{").unwrap();
    let _ = std::fs::remove_file(s.folder.join("session.prev.json"));
    let Some(st) = s.held_run("held-rig-logs-damaged", true) else {
        return;
    };
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(
        (d.kind, d.cause),
        (StateFile::RigLogs, SetAsideCause::Damaged)
    );
    assert!(
        d.reason.ends_with(&format!("; {RIG_LOGS_HELD}")),
        "{}",
        d.reason
    );
    assert!(
        st.measurements
            .iter()
            .any(|m| m.id == RIG_METER && m.running)
    );
    assert!(st.autosave.rig_logs_held);
}

/// One SPL log of another version that can be neither moved nor renamed (its folder
/// refuses changes) in an autosave that reads: only that log is left out, the session is
/// restored and autosaved, and the file stays as it was; also once the folder accepts
/// changes again mid-run and two writes follow (set aside then, never deleted).
#[test]
fn a_log_that_cannot_be_set_aside_costs_only_itself() {
    let s = Seeded::new(Which::Autosave, "held-one-log");
    let spl = s.folder.join("spl");
    let m = ac2_traces::session::read_manifest(&s.folder).unwrap();
    let file = m.spl_logs[0].file.clone();
    let path = s.folder.join(&file);
    let found = spl_log::VERSION - 1;
    let old = std::fs::read_to_string(&path).unwrap().replacen(
        spl_log::HEADER_LINE,
        &format!("{}{found}", spl_log::HEADER_PREFIX),
        1,
    );
    std::fs::write(&path, &old).unwrap();
    let Some(parent) = read_only(s.folder.parent().unwrap()) else {
        return;
    };
    let Some(ro_spl) = read_only(&spl) else {
        return;
    };
    let (h, backend) = s.start("held-one-log", true);
    let mut during = None;
    let st = meters_then(h, &backend, &[], |c| {
        during = Some(std::fs::read_to_string(&path).unwrap());
        drop((ro_spl, parent));
        for name in ["one", "two"] {
            c.ok(Command::MeasCreate {
                config: common::spl(name, 1),
            });
            std::thread::sleep(PAST_AN_AUTOSAVE);
        }
    });
    assert_eq!(
        during.as_deref(),
        Some(old.as_str()),
        "as it was while held"
    );
    let same: Vec<_> = std::fs::read_dir(&spl)
        .unwrap()
        .flatten()
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t == old))
        .map(|e| e.file_name())
        .collect();
    assert_eq!(same.len(), 1, "kept whole after two writes: {same:?}");
    let e = entry(&st, StateFile::SplLog, found, spl_log::VERSION);
    assert_eq!(e.set_aside_as, None);
    assert!(
        e.reason.starts_with(
            "left out; it could not be moved or renamed and stays where it is while its folder \
             refuses changes"
        ),
        "{}",
        e.reason
    );
    assert!(!matches!(
        st.autosave.state,
        AutosaveState::OffThisRun { .. }
    ));
    assert!(st.measurements.iter().any(|m| m.config.name == "two"));
}

/// A damaged current manifest beside a readable previous one, in a folder that refuses
/// changes: the previous one is restored, the damaged one stays and says so; once the
/// folder accepts changes mid-run, writes set it aside and never rename it over the
/// previous one or delete it.
#[test]
fn a_damaged_manifest_beside_a_restored_previous_is_kept() {
    let s = Seeded::new(Which::Autosave, "held-damaged-current");
    std::fs::copy(
        s.folder.join("session.json"),
        s.folder.join("session.prev.json"),
    )
    .unwrap();
    std::fs::write(s.folder.join("session.json"), b"{").unwrap();
    let Some(ro) = read_only(&s.folder) else {
        return;
    };
    let (h, backend) = s.start("held-damaged-current", true);
    let st = meters_then(h, &backend, &[], |c| {
        drop(ro);
        for name in ["one", "two"] {
            c.ok(Command::MeasCreate {
                config: spl(name, 1),
            });
            std::thread::sleep(PAST_AN_AUTOSAVE);
        }
    });
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(
        (d.kind, d.cause, d.set_aside_as.clone()),
        (StateFile::Autosave, SetAsideCause::Damaged, None)
    );
    assert!(
        d.reason.ends_with(
            "; restored from the previous copy; the damaged session.json stays in place"
        ),
        "{}",
        d.reason
    );
    let kept: Vec<_> = std::fs::read_dir(&s.folder)
        .unwrap()
        .flatten()
        .filter(|e| std::fs::read(e.path()).is_ok_and(|b| b == b"{"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        matches!(kept.as_slice(), [n] if n.starts_with("session.json.damaged-")),
        "{kept:?}"
    );
    assert!(st.measurements.iter().any(|m| m.config.name == "two"));
}
