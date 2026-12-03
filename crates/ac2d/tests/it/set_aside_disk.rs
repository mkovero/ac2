//! A state file of another format version that cannot be renamed aside (its directory
//! read-only): left in place and never written over, and the entry says so and what the
//! run is held to.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_file::VERSION as RIG_VERSION;
use crate::set_aside::{
    LOST, ceiling, curve, entry, meters, old_rig_json, set_version, shown, start_with,
};
use ac2_traces::session::VERSION as SESSION_VERSION;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode};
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
    assert!(
        d.reason
            .starts_with("left in place and never written over ("),
        "{}",
        d.reason
    );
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
        "left in place and never written over; the store is empty and read-only until the \
         file is moved away and ac2d restarted"
    );
    assert!(st.mics.is_empty(), "{:?}", st.mics);
    assert_eq!(std::fs::read(&store).unwrap(), bytes, "never written over");
}

/// The autosave of another session format version that cannot be renamed aside (its
/// parent read-only, itself writable): the start is empty, and the entry says what this
/// build's writes do to it, which the files then show.
#[test]
fn an_autosave_of_another_version_that_cannot_be_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let ro = dir.join("ro");
    std::fs::create_dir(&ro).unwrap();
    let autosave = ro.join("autosave");
    let at_ro = |cfg: &mut ac2d::DaemonConfig| {
        cfg.autosave = Some(ac2d::AutosaveConfig {
            dir: autosave.clone(),
            restore: true,
        });
    };
    let (h, backend) = start_with("set-aside-autosave-ro-seed", dir, false, at_ro);
    meters(h, &backend);
    let manifest = autosave.join("session.json");
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let logs: Vec<String> = written["spl_logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["file"].as_str().unwrap().to_owned())
        .collect();
    assert!(!logs.is_empty());
    assert!(logs.iter().all(|f| autosave.join(f).is_file()));
    let found = SESSION_VERSION - 1;
    set_version(&manifest, found);
    let Some(_guard) = read_only(&ro) else {
        return;
    };

    let (h, backend) = start_with("set-aside-autosave-ro", dir, false, at_ro);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::Autosave, found, SESSION_VERSION);
    assert_eq!(d.path, shown(&autosave));
    assert_eq!(d.set_aside_as, None);
    assert_eq!(
        d.reason,
        "started with an empty session; left in place, where the next writes delete its \
         trace and log files and then its manifest"
    );
    assert!(
        logs.iter().all(|f| !autosave.join(f).exists()),
        "the first write deletes them"
    );
}
