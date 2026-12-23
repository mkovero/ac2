//! The max level in the rig settings file, on the fake rig: kept across a restart with who set
//! it, never louder after damage, in force unstored where a lowering cannot be written, and a
//! start with none stored quiet where loudspeakers may listen.
#![allow(clippy::unwrap_used)]

use crate::common::*;
use ac2_proto::GenMaxLevelArgs;
use ac2_proto::model::{GenAction, MaxLevelNotStored, OutputSetup};
use ac2_proto::units::Dbfs;
use ac2_proto::{Command, ErrorCode, Request, Warning};
use ac2d::Daemon;

use super::max_level::{hello, lower, raise, set_by, white};

/// A lowering to `dbfs` that takes force unstored: what the reply warns, which the state
/// then carries beside the level.
fn lowered_unstored(c: &mut Client, dbfs: f64) -> MaxLevelNotStored {
    let id = c.next_id();
    let r = c.call_req(Request::new(
        id,
        Command::GenMaxLevel(GenMaxLevelArgs {
            max_level: Dbfs(dbfs),
            confirm: None,
        }),
    ));
    assert!(r.result.is_ok(), "{:?}", r.result);
    let [
        Warning::MaxLevelNotStored {
            max_level,
            not_stored,
        },
    ] = r.warnings.as_slice()
    else {
        panic!("{:?}", r.warnings)
    };
    assert_eq!(*max_level, Dbfs(dbfs));
    let g = c.state().generator;
    assert_eq!(g.max_level, Dbfs(dbfs));
    assert_eq!(g.max_level_not_stored.as_ref(), Some(not_stored));
    not_stored.clone()
}

#[test]
fn level_who_set_it_and_output_labels_survive_a_restart() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-restart"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let label = |channel: u16, l: &str| OutputSetup {
        channel,
        label: Some(l.into()),
    };

    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -32.0).unwrap();
    let by = set_by(&mut c).unwrap();
    assert!(by.starts_with("test on "), "{by}");
    let o = c.outputs(Command::StreamOutputs {
        outputs: vec![label(0, "Main L"), label(1, "Sub")],
    });
    assert_eq!(o, vec![label(0, "Main L"), label(1, "Sub")]);
    // A label clears with none; a bad one is refused.
    c.ok(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 1,
            label: None,
        }],
    });
    let e = c
        .call(Command::StreamOutputs {
            outputs: vec![label(2, " padded")],
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid);
    h.shutdown();

    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    let s = c.state();
    assert_eq!(s.generator.max_level, Dbfs(-32.0));
    let kept = s.generator.max_level_by.unwrap();
    assert_eq!(kept.name, by);
    assert_eq!(kept.client, None, "no client outlives the daemon");
    assert_eq!(s.outputs, vec![label(0, "Main L")]);
    h.shutdown();
}

/// The quiet start is stored right away; a file whose level is `null`, missing or no level
/// starts there too.
#[test]
fn a_file_with_no_level_starts_quiet() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-none"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let stored =
        || -> serde_json::Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let quiet = |what: &str| {
        let h = start();
        let (mut c, _) = connect(&h, &[b"evt"]);
        let g = c.state().generator;
        assert_eq!((g.max_level, g.max_level_by), (Dbfs(-50.0), None), "{what}");
        h.shutdown();
        assert_eq!(
            stored()["max_level_dbfs"],
            serde_json::json!(-50.0),
            "{what}"
        );
        let _ = std::fs::remove_file(dir.path().join("rig.json.prev"));
    };
    quiet("no file");
    for (what, level) in [
        ("null", serde_json::Value::Null),
        ("text", "-10".into()),
        ("above full scale", 6.0.into()),
    ] {
        let mut v = stored();
        v["max_level_dbfs"] = level;
        v["max_level_by"] = "CLI on pupu".into();
        std::fs::write(&file, v.to_string()).unwrap();
        quiet(what);
    }
    let mut v = stored();
    v.as_object_mut().unwrap().remove("max_level_dbfs");
    std::fs::write(&file, v.to_string()).unwrap();
    quiet("missing");
}

/// A torn rig settings file is set aside and its previous copy read: the start writes the
/// file again with the level in force and the labels, so the next start finds them there. The copy's
/// level is no louder than the quiet start: a lowering may be what the torn write held.
#[test]
fn a_recovered_file_is_written_back_at_start() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-recovered"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -20.0).unwrap();
    c.outputs(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    });
    h.shutdown();
    // The previous copy holds what is in force; the file itself is torn.
    std::fs::copy(&file, dir.path().join("rig.json.prev")).unwrap();
    std::fs::write(&file, b"{\"max").unwrap();

    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    h.shutdown();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["max_level_dbfs"], serde_json::json!(-50.0));

    // The next start reads it back.
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    let s = c.state();
    assert_eq!(s.generator.max_level, Dbfs(-50.0));
    assert_eq!(s.outputs.len(), 1);
    h.shutdown();
}

/// A start whose level cannot be stored (the settings directory read-only) runs at the
/// level in force; setting that same level then reports the failure instead of claiming it
/// stored, and it does once the file can be written.
#[cfg(unix)]
#[test]
fn a_level_not_stored_at_start_is_stored_when_set() {
    use std::os::unix::fs::PermissionsExt;
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-readonly"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let mode =
        |m: u32| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    // Root writes anyway: nothing to test then.
    if std::fs::write(dir.path().join("probe"), b"").is_ok() {
        mode(0o755);
        assert!(
            std::env::var_os("CI").is_none(),
            "a read-only directory had no effect under CI"
        );
        return;
    }
    // No file yet, and none can be written.
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    assert!(lower(&mut c, -50.0).is_err());
    mode(0o755);
    lower(&mut c, -50.0).unwrap();
    h.shutdown();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["max_level_dbfs"], serde_json::json!(-50.0));
}

/// A directory made read-only, its mode restored however the test ends so that it can be
/// removed. `None` when writes go through anyway (root): nothing to test then.
#[cfg(unix)]
struct ReadOnlyDir<'a>(&'a std::path::Path);

#[cfg(unix)]
impl<'a> ReadOnlyDir<'a> {
    fn new(dir: &'a std::path::Path) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let guard = Self(dir);
        if std::fs::write(dir.join("probe"), b"").is_err() {
            return Some(guard);
        }
        // CI never passes a test whose read-only folder did not hold.
        assert!(
            std::env::var_os("CI").is_none(),
            "a read-only directory had no effect under CI"
        );
        None
    }
}

#[cfg(unix)]
impl Drop for ReadOnlyDir<'_> {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// Settings in force but not stored (a torn file whose damaged copy cannot be made): a
/// lowering takes force for this run without writing, and asking for it again changes
/// nothing; a raise, even back to the file's own level, and any other change stay refused;
/// a restart does not know of the lowering.
#[cfg(unix)]
#[test]
fn a_lowering_takes_force_when_the_settings_cannot_be_stored() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-not-stored"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -20.0).unwrap();
    h.shutdown();
    std::fs::copy(&file, dir.path().join("rig.json.prev")).unwrap();
    let torn = b"{\"max";
    std::fs::write(&file, torn).unwrap();
    let Some(ro) = ReadOnlyDir::new(dir.path()) else {
        return;
    };
    let names = || {
        let mut n: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        n.sort();
        n
    };
    let before = names();
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));

    // The level the file holds is not known (it is torn): no figure for the restart.
    let n = lowered_unstored(&mut c, -60.0);
    assert!(n.reason.starts_with("the rig settings "), "{}", n.reason);
    assert_eq!(n.restart_takes, None);
    let g = c.state().generator;
    assert_eq!(g.last_action.unwrap().action, GenAction::MaxLevelLowered);
    assert_eq!(c.state().generator.max_level, Dbfs(-60.0));
    assert_eq!(lower(&mut c, -60.0).unwrap().max_level, Dbfs(-60.0));
    // A raise is one from the level in force: back to where the start began is a raise.
    assert_eq!(raise(&mut c, -55.0), Err(ErrorCode::Refused));
    assert_eq!(raise(&mut c, -50.0), Err(ErrorCode::Refused));
    assert_eq!(c.state().generator.max_level, Dbfs(-60.0));
    let other = c.call(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    });
    assert_eq!(
        other.map(|_| ()).map_err(|e| e.code),
        Err(ErrorCode::Refused)
    );
    h.shutdown();
    drop(ro);
    assert_eq!(std::fs::read(&file).unwrap(), torn);
    assert_eq!(names(), before);

    // The next start does not know of the lowering: it recovers the file as before.
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    h.shutdown();
}

/// Lowering the level leaves no copy on disk with a higher one: torn after a lowering, the
/// file's previous copy gives the lowered level back, never the one before.
#[test]
fn a_lowered_level_survives_a_torn_file() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-torn-lowered"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -10.0).unwrap();
    lower(&mut c, -60.0).unwrap();
    h.shutdown();
    std::fs::write(&file, b"{\"max").unwrap();

    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-60.0));
    h.shutdown();
}

/// A start whose level could not be stored: the next setting saved stores the level in force
/// with it.
#[cfg(unix)]
#[test]
fn another_setting_saved_stores_the_level_in_force() {
    use std::os::unix::fs::PermissionsExt;
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-other-setting"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let mode =
        |m: u32| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(dir.path().join("probe"), b"").is_ok() {
        mode(0o755);
        assert!(
            std::env::var_os("CI").is_none(),
            "a read-only directory had no effect under CI"
        );
        return;
    }
    let h = start();
    mode(0o755);
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    c.outputs(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    });
    h.shutdown();

    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["max_level_dbfs"], serde_json::json!(-50.0));
}

/// Lowering the level writes the previous copy first: when that write fails the file keeps
/// its level, so no copy on disk ever holds more than the file, and the lowering takes
/// force for this run only. A raise whose write fails is refused.
#[test]
fn a_lowering_that_cannot_write_its_copy_takes_force_unstored() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-prev-first"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -20.0).unwrap();
    let before = std::fs::read(&file).unwrap();
    // A directory where the copy goes: no file can be written there.
    let prev = dir.path().join("rig.json.prev");
    let _ = std::fs::remove_file(&prev);
    std::fs::create_dir(&prev).unwrap();
    // The file holds the level last written: a restart takes it.
    let n = lowered_unstored(&mut c, -30.0);
    assert_eq!(n.restart_takes, Some(Dbfs(-20.0)));
    assert_eq!(std::fs::read(&file).unwrap(), before, "the file as it was");
    assert!(raise(&mut c, -25.0).is_err());
    assert_eq!(c.state().generator.max_level, Dbfs(-30.0));
    // Once a write holds the level in force, it is no longer for this run only.
    std::fs::remove_dir(&prev).unwrap();
    let g = lower(&mut c, -35.0).unwrap();
    assert_eq!((g.max_level, g.max_level_not_stored), (Dbfs(-35.0), None));
    h.shutdown();
}

/// A writable store whose directory turns read-only while running (a filled disk, a
/// read-only remount): a lowering takes force unstored, a raise is refused.
#[cfg(unix)]
#[test]
fn a_lowering_whose_write_fails_takes_force_unstored() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let mut cfg = hardware_config(manual_rig(), inproc("max-level-write-fails"));
    cfg.rig_settings = Some(file.clone());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -20.0).unwrap();
    let before = std::fs::read(&file).unwrap();
    let Some(_ro) = ReadOnlyDir::new(dir.path()) else {
        h.shutdown();
        return;
    };
    let n = lowered_unstored(&mut c, -30.0);
    assert_eq!(n.restart_takes, Some(Dbfs(-20.0)));
    // Every client reads it: the reason names no path on this host.
    assert_eq!(
        n.reason,
        "cannot write rig settings: Permission denied (os error 13)"
    );
    assert!(raise(&mut c, -25.0).is_err());
    assert_eq!(c.state().generator.max_level, Dbfs(-30.0));
    assert_eq!(std::fs::read(&file).unwrap(), before);
    // Writable again: another setting written stores the level in force with it.
    drop(_ro);
    c.outputs(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    });
    let g = c.state().generator;
    assert_eq!((g.max_level, g.max_level_not_stored), (Dbfs(-30.0), None));
    h.shutdown();
}

/// A level in force for this run only stays marked while the file holds another level (a
/// rig meter's write failing while the store cannot be written), and the marker goes once
/// a rig meter's write stores the level in force with it.
#[cfg(unix)]
#[test]
fn a_rig_meter_written_stores_the_level_in_force() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let mut cfg = hardware_config(manual_rig(), inproc("max-level-rig-meter"));
    cfg.rig_settings = Some(file.clone());
    cfg.rig_logs = Some(dir.path().join("rig-logs"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -20.0).unwrap();
    let Some(ro) = ReadOnlyDir::new(dir.path()) else {
        h.shutdown();
        return;
    };
    lowered_unstored(&mut c, -30.0);
    // Taken, its write failing: the file still holds -20.
    c.ok(Command::MeasCreate {
        config: crate::rig_meas::rig_meter("Stage"),
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    let g = c.state().generator;
    assert_eq!(g.max_level, Dbfs(-30.0));
    assert!(g.max_level_not_stored.is_some(), "the file holds -20");
    drop(ro);
    c.ok(Command::MeasCreate {
        config: crate::rig_meas::rig_meter("Stage 2"),
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while c.state().generator.max_level_not_stored.is_some() {
        assert!(std::time::Instant::now() < deadline, "still marked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(c.state().generator.max_level, Dbfs(-30.0));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("-30"), "{text}");
    h.shutdown();
}

/// A rig whose outputs may reach loudspeakers (here the fake rig presented as JACK) with no
/// level stored (no file, or one set aside as damaged) starts at −50 dBFS and refuses to
/// play above it; a stored level is taken back; and a raise from the quiet start is stored
/// and survives a restart.
#[test]
fn a_rig_with_no_level_stored_starts_quiet() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("max-level-quiet-start"));
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let in_force = || {
        let h = start();
        let (mut c, _) = connect(&h, &[b"evt"]);
        let g = c.state().generator;
        h.shutdown();
        g.max_level.0
    };
    let fresh = || {
        for e in std::fs::read_dir(dir.path()).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
    };
    let stored_at = |level: f64| {
        fresh();
        let h = start();
        let (mut c, _) = connect(&h, &[b"evt"]);
        hello(&mut c);
        assert_eq!(lower(&mut c, level), Err(ErrorCode::Refused), "a raise");
        raise(&mut c, level).unwrap();
        h.shutdown();
    };

    // No file: −50 dBFS reported and enforced.
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let tok = c.acquire();
    let e = c.try_arm_fire(tok, white(-40.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    c.arm_fire(tok, white(-50.0));
    drop(c);
    h.shutdown();

    // A damaged file with no previous copy: set aside, and the start is quiet.
    fresh();
    std::fs::write(&file, b"\xff\xfe not a rig file").unwrap();
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    let st = c.state();
    h.shutdown();
    assert_eq!(st.generator.max_level, Dbfs(-50.0));
    assert_eq!(st.rig.damaged_files.len(), 1, "{:?}", st.rig.damaged_files);
    assert!(
        std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .starts_with("rig.json.damaged-")),
        "the damaged file set aside"
    );

    // A file that cannot be read at all (a directory in its place): quiet, and no raise,
    // which could not be stored.
    fresh();
    std::fs::create_dir(&file).unwrap();
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    assert_eq!(raise(&mut c, -40.0), Err(ErrorCode::Refused));
    h.shutdown();
    std::fs::remove_dir(&file).unwrap();

    // A stored level comes back.
    stored_at(-30.0);
    assert_eq!(in_force(), -30.0);

    // A loud level stored, then the file torn with no previous copy to read: quiet, and
    // the next start stays quiet (nothing louder comes back).
    stored_at(-10.0);
    std::fs::remove_file(dir.path().join("rig.json.prev")).unwrap();
    std::fs::write(&file, b"{\"max").unwrap();
    assert_eq!(in_force(), -50.0);
    assert_eq!(in_force(), -50.0);
}

/// A simulated rig (fake backend) with no level stored starts at −10 dBFS: nothing outside
/// the process hears it, and it starts ready to measure.
#[test]
fn a_simulated_rig_with_no_level_stored_starts_ready() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc("max-level-simulated-start"));
    cfg.rig_settings = Some(dir.path().join("rig.json"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-10.0));
    h.shutdown();
}

/// A simulated rig never stores a max level: a real rig on the same settings file starts
/// as it would without the simulated run, quiet or at what a real rig stored, and a raise
/// on the simulated rig is admitted though not stored.
#[test]
fn a_simulated_rig_never_stores_its_level() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = |hardware: bool| {
        let name = inproc("max-level-simulated-keeps");
        let mut cfg = if hardware {
            hardware_config(manual_rig(), name)
        } else {
            config(manual_rig(), name)
        };
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    // The level in force on a real rig, and that a stimulus above it is refused.
    let real_rig = || {
        let h = start(true);
        let (mut c, _) = connect(&h, &[b"evt"]);
        let level = c.state().generator.max_level.0;
        c.ok(Command::StreamOpen {
            config: stream(false),
        });
        let tok = c.acquire();
        let e = c.try_arm_fire(tok, white(level + 10.0)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
        drop(c);
        h.shutdown();
        level
    };

    // A simulated start, then a real one: quiet.
    let h = start(false);
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-10.0));
    h.shutdown();
    assert_eq!(real_rig(), -50.0);

    // The simulated rig reads the quiet start the real one stored; a raise there
    // is admitted, and still not stored.
    let h = start(false);
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    assert_eq!(lower(&mut c, -10.0), Err(ErrorCode::Refused));
    assert_eq!(raise(&mut c, -10.0).unwrap().max_level, Dbfs(-10.0));
    h.shutdown();
    assert_eq!(real_rig(), -50.0);

    // A real rig's stored level survives a simulated run that raised the level and saved
    // another setting.
    let h = start(true);
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -30.0).unwrap();
    h.shutdown();
    let h = start(false);
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    assert_eq!(c.state().generator.max_level, Dbfs(-30.0));
    assert_eq!(raise(&mut c, -10.0).unwrap().max_level, Dbfs(-10.0));
    c.outputs(Command::StreamOutputs {
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    });
    h.shutdown();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["max_level_dbfs"], serde_json::json!(-30.0));
    assert_eq!(real_rig(), -30.0);
}

/// A simulated start that recovers a torn rig settings file from its previous copy writes
/// the recovered settings back, its level as read: held to the quiet start for a real rig.
#[test]
fn a_simulated_start_writes_back_a_recovered_file() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = |hardware: bool| {
        let name = inproc("max-level-simulated-recovers");
        let mut cfg = if hardware {
            hardware_config(manual_rig(), name)
        } else {
            config(manual_rig(), name)
        };
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let label = OutputSetup {
        channel: 0,
        label: Some("Main L".into()),
    };
    let h = start(true);
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    raise(&mut c, -30.0).unwrap();
    c.outputs(Command::StreamOutputs {
        outputs: vec![label.clone()],
    });
    h.shutdown();
    // The previous copy holds what is in force; the file itself is torn.
    std::fs::copy(&file, dir.path().join("rig.json.prev")).unwrap();
    std::fs::write(&file, b"{\"max").unwrap();

    let h = start(false);
    let (mut c, _) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    h.shutdown();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["max_level_dbfs"], serde_json::json!(-50.0));

    let h = start(true);
    let (mut c, _) = connect(&h, &[b"evt"]);
    let s = c.state();
    h.shutdown();
    assert_eq!(s.generator.max_level, Dbfs(-50.0));
    assert!(s.outputs.contains(&label), "{:?}", s.outputs);
}
