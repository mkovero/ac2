#![allow(clippy::unwrap_used)]

use super::super::file::{self, Read};
use super::*;
use ac2_proto::model::OutputSetup;
use serde_json::{Value, json};

fn settings(level: f64) -> RigSettings {
    RigSettings {
        max_level_dbfs: Some(level),
        outputs: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
        monitor_at_start: true,
        ..RigSettings::default()
    }
}

/// A current file holding `s` with its outputs section broken: that section is lost.
fn lost_outputs(s: &RigSettings) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(&file::write(s).unwrap()).unwrap();
    v["outputs"] = json!("garbage");
    serde_json::to_vec_pretty(&v).unwrap()
}

const TORN: &[u8] = b"{\"format\":\"ac2-rig-se";

fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("rig.json."))
        .collect();
    n.sort();
    n
}

/// The settings the file at `p` reads as, a current file with nothing lost.
fn on_disk(p: &Path) -> RigSettings {
    let Ok(Read::File { sections, lost }) = file::read(&std::fs::read(p).unwrap()) else {
        panic!("{} is a current file", p.display())
    };
    assert!(lost.is_empty(), "{lost:?}");
    sections.settings()
}

/// The one damaged copy beside `p`, holding `bytes`.
fn the_damaged_copy(dir: &Path, bytes: &[u8]) -> PathBuf {
    let copies: Vec<_> = names(dir)
        .into_iter()
        .filter(|n| n.starts_with("rig.json.damaged-"))
        .collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
    let to = dir.join(&copies[0]);
    assert_eq!(std::fs::read(&to).unwrap(), bytes);
    to
}

/// What a start leaves: `s` in force and in the file, the damaged original kept and
/// reported as where it is; a second start reads the same and adds nothing.
fn opens_and_replaces(dir: &Path, damaged: &[u8], want: &RigSettings) {
    let p = dir.join("rig.json");
    let prev = std::fs::read(dir.join("rig.json.prev")).ok();
    let (mut store, s) = RigStore::open(&p);
    // The previous copy is the good one read, never replaced by the damaged text.
    assert_eq!(std::fs::read(dir.join("rig.json.prev")).ok(), prev);
    assert_eq!(&s, want);
    let d = store.take_damage().unwrap();
    let to = the_damaged_copy(dir, damaged);
    assert_eq!(d.set_aside_as, Some(to));
    assert_eq!(&on_disk(&p), want);
    let before = names(dir);

    let (mut again, s2) = RigStore::open(&p);
    assert!(again.take_damage().is_none());
    assert_eq!(&s2, want);
    assert_eq!(names(dir), before);
}

/// The level in a previous copy was in force once, and a person may have lowered it since:
/// it comes back held to the quiet start, set by nobody.
#[test]
fn a_previous_copy_never_starts_above_the_quiet_start() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rig.json"), TORN).unwrap();
    let mut loud = settings(-20.0);
    loud.max_level_by = Some("CLI on pupu".into());
    std::fs::write(
        dir.path().join("rig.json.prev"),
        file::write(&loud).unwrap(),
    )
    .unwrap();
    let (_, s) = RigStore::open(&dir.path().join("rig.json"));
    assert_eq!(s, settings(-50.0));
}

/// A damaged file whose level is lost still names who set it: that name is not the previous
/// copy's level's, even where the level passes for it whole.
#[test]
fn a_previous_copys_level_is_not_credited_to_the_damaged_files_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = settings(-30.0);
    held.max_level_by = Some("CLI on pupu".into());
    let mut v: Value = serde_json::from_slice(&file::write(&held).unwrap()).unwrap();
    v["max_level_dbfs"] = json!("garbage");
    let damaged = serde_json::to_vec_pretty(&v).unwrap();
    std::fs::write(dir.path().join("rig.json"), &damaged).unwrap();
    std::fs::write(
        dir.path().join("rig.json.prev"),
        file::write(&settings(-60.0)).unwrap(),
    )
    .unwrap();
    opens_and_replaces(dir.path(), &damaged, &settings(-60.0));
}

/// A torn file is kept as damaged and replaced by its previous copy, never moved away
/// first: a cut at any point leaves either the torn file (read the same way again) or
/// the replacement, and every start comes up at the copy's level.
#[test]
fn a_torn_file_is_replaced_by_its_previous_copy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rig.json"), TORN).unwrap();
    std::fs::write(
        dir.path().join("rig.json.prev"),
        file::write(&settings(-60.0)).unwrap(),
    )
    .unwrap();
    opens_and_replaces(dir.path(), TORN, &settings(-60.0));
}

/// A current file with a section lost is kept as damaged and replaced by what was read,
/// the section from the previous copy.
#[test]
fn a_file_with_a_lost_section_is_replaced_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = settings(-30.0);
    held.outputs[0].label = Some("Sub".into());
    let damaged = lost_outputs(&held);
    std::fs::write(dir.path().join("rig.json"), &damaged).unwrap();
    std::fs::write(
        dir.path().join("rig.json.prev"),
        file::write(&settings(-60.0)).unwrap(),
    )
    .unwrap();
    // The level its own; the outputs from the previous copy.
    let want = RigSettings {
        max_level_dbfs: Some(-30.0),
        ..settings(-60.0)
    };
    opens_and_replaces(dir.path(), &damaged, &want);
}

#[cfg(unix)]
fn read_only(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root writes regardless of the mode: then nothing here can be tested.
    std::fs::write(dir.join("probe"), b"").is_err()
}

#[cfg(unix)]
fn writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A start cut after the damaged copy was made, then the replacement failing: the copy
/// already there is used (nothing written for it) and the write of the file fails. The
/// damaged file stays where it is, what was recovered is in force, and the next start is
/// the same; once writes work, it is replaced and no second copy is added.
#[cfg(unix)]
fn a_failed_replacement_leaves_the_damaged_file(
    damaged: &[u8],
    prev: &RigSettings,
    want: &RigSettings,
) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, damaged).unwrap();
    std::fs::write(dir.path().join("rig.json.prev"), file::write(prev).unwrap()).unwrap();
    std::fs::write(dir.path().join("rig.json.damaged-1"), damaged).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    for _ in 0..2 {
        let (mut store, s) = RigStore::open(&p);
        assert_eq!(&s, want);
        let d = store.take_damage().unwrap();
        assert!(
            d.reason.contains("may not have been replaced"),
            "{}",
            d.reason
        );
        assert_eq!(d.set_aside_as, Some(dir.path().join("rig.json.damaged-1")));
        assert_eq!(std::fs::read(&p).unwrap(), damaged);
    }
    writable(dir.path());
    opens_and_replaces(dir.path(), damaged, want);
}

#[cfg(unix)]
#[test]
fn a_torn_file_whose_replacement_fails_stays() {
    a_failed_replacement_leaves_the_damaged_file(TORN, &settings(-60.0), &settings(-60.0));
}

#[cfg(unix)]
#[test]
fn a_file_with_a_lost_section_whose_replacement_fails_stays() {
    let mut held = settings(-30.0);
    held.outputs[0].label = Some("Sub".into());
    let want = RigSettings {
        max_level_dbfs: Some(-30.0),
        ..settings(-60.0)
    };
    a_failed_replacement_leaves_the_damaged_file(&lost_outputs(&held), &settings(-60.0), &want);
}

/// No copy can be made at all: the file stays, what was recovered is in force, the store
/// is read-only with words that say so, and the app is told.
#[cfg(unix)]
#[test]
fn a_damaged_file_that_cannot_be_kept_stays_and_nothing_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, TORN).unwrap();
    std::fs::write(
        dir.path().join("rig.json.prev"),
        file::write(&settings(-60.0)).unwrap(),
    )
    .unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    let (mut store, s) = RigStore::open(&p);
    let e = store.persist(&settings(-70.0)).unwrap_err();
    writable(dir.path());
    assert_eq!(s, settings(-60.0));
    assert!(e.msg.contains("in force but cannot be stored"), "{}", e.msg);
    let d = store.take_damage().unwrap();
    assert_eq!(d.set_aside_as, None);
    assert_eq!(std::fs::read(&p).unwrap(), TORN);
    assert_eq!(names(dir.path()), ["rig.json.prev"]);
}

/// A failed replacement leaves the damaged file in place: a later write while the store
/// is open still never keeps it as the previous copy, which stays the good one.
#[cfg(unix)]
#[test]
fn a_later_write_never_keeps_the_damaged_file_as_the_previous_copy() {
    let mut held = settings(-30.0);
    held.outputs[0].label = Some("Sub".into());
    for damaged in [lost_outputs(&held), TORN.to_vec()] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let prev = dir.path().join("rig.json.prev");
        let good = file::write(&settings(-60.0)).unwrap();
        std::fs::write(&p, &damaged).unwrap();
        std::fs::write(&prev, &good).unwrap();
        std::fs::write(dir.path().join("rig.json.damaged-1"), &damaged).unwrap();
        if !read_only(dir.path()) {
            writable(dir.path());
            return;
        }
        let (store, s) = RigStore::open(&p);
        writable(dir.path());
        assert_eq!(std::fs::read(&p).unwrap(), damaged);
        store.persist(&s).unwrap();
        assert_eq!(std::fs::read(&prev).unwrap(), good);
        assert_eq!(on_disk(&p), s);
        // Once written, writes keep the previous copy as usual (a higher level here, so
        // the copy is the file it replaces).
        store.persist(&settings(-20.0)).unwrap();
        assert_eq!(on_disk(&prev), s);
    }
}

/// Both read-only states take a lowering of the max level without writing, and refuse
/// anything else.
#[cfg(unix)]
#[test]
fn a_read_only_store_takes_a_lowering_without_writing() {
    // Unreadable: the path is a directory.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::create_dir(&p).unwrap();
    let (store, _) = RigStore::open(&p);
    store.store_level(&settings(-60.0), -50.0).unwrap();
    assert!(store.store_level(&settings(-60.0), -70.0).is_err());
    assert!(store.persist(&settings(-60.0)).is_err());
    assert!(p.is_dir());
    assert!(names(dir.path()).is_empty());

    // Not stored: a torn file whose damaged copy cannot be made.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, TORN).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    let (store, _) = RigStore::open(&p);
    store.store_level(&settings(-60.0), -50.0).unwrap();
    assert!(store.store_level(&settings(-60.0), -70.0).is_err());
    writable(dir.path());
    assert!(store.store_level(&settings(-60.0), -70.0).is_err());
    assert_eq!(std::fs::read(&p).unwrap(), TORN);
    assert!(names(dir.path()).is_empty());
}

/// A stream as a client opens it: two inputs, two outputs.
fn open_stream() -> ac2_proto::model::StreamConfig {
    ac2_proto::model::StreamConfig {
        backend: None,
        input_device: ac2_proto::model::DeviceSelector::Default,
        output_device: ac2_proto::model::DeviceSelector::Default,
        input_channels: vec![0, 1],
        spare_inputs: 0,
        output_channels: 2,
        sample_rate_hz: Some(48_000),
        buffer_frames: None,
        loopback: None,
        remote_inputs: Vec::new(),
        link_offset: None,
        stimulus_outputs: Vec::new(),
    }
}

/// Resume stream at start is the current file's word only: a previous copy is older than
/// the last write, which may have been a client's close or the setting turned off, so
/// neither a torn file read from its copy nor a damaged section taken from it ever turns
/// the setting on or reopens a stream; a lost section reads as off.
#[test]
fn a_previous_copy_never_gives_the_stream_to_resume() {
    let resuming = RigSettings {
        resume_at_start: true,
        resume_stream: Some(open_stream()),
        ..settings(-30.0)
    };
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    store.persist(&resuming).unwrap();
    // Turned off: written as a new copy, so that the one still resuming is the previous.
    store
        .persist(&RigSettings {
            resume_at_start: false,
            resume_stream: None,
            ..resuming.clone()
        })
        .unwrap();
    std::fs::write(&p, TORN).unwrap();
    let (mut store, s) = RigStore::open(&p);
    assert!(store.take_damage().is_some());
    assert!(!s.resume_at_start && s.resume_stream.is_none(), "{s:?}");
    assert_eq!(s.max_level_dbfs, Some(-50.0), "the copy's, held quiet");

    // The setting's own section lost: off, though the copy has it on.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    store.persist(&resuming).unwrap();
    store.persist(&resuming).unwrap();
    let mut v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    v["resume_at_start"] = json!("garbage");
    std::fs::write(&p, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    let (mut store, s) = RigStore::open(&p);
    assert!(store.take_damage().is_some());
    assert!(!s.resume_at_start, "{s:?}");

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    store.persist(&resuming).unwrap();
    store.persist(&resuming).unwrap();
    let mut v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    v["resume_stream"] = json!("garbage");
    std::fs::write(&p, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    let (mut store, s) = RigStore::open(&p);
    let d = store.take_damage().unwrap();
    assert!(
        d.reason.contains("started without resume_stream"),
        "{}",
        d.reason
    );
    assert!(s.resume_at_start && s.resume_stream.is_none(), "{s:?}");
    assert_eq!(on_disk(&p), s);

    // Read whole from the current file, it is in force.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    store.persist(&resuming).unwrap();
    assert_eq!(RigStore::open(&p).1, resuming);
}
