//! The rig meters' log folder where it cannot be set aside (its parent or itself read-only):
//! never written over, the entry says so, and the rig meters meter without a log for the
//! run.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::rig_meas::rig_meter;
use crate::set_aside::{RIG_METER, entry, meters_then, set_version, shown};
use crate::set_aside_disk::{
    AFTER_A_FAILURE, PAST_AN_AUTOSAVE, RIG_LOGS_HELD, Seeded, Which, entry_within, read_only,
};
use ac2_traces::rig_logs;
use ac2_traces::session::VERSION as SESSION_VERSION;

use ac2_proto::Command;
use ac2_proto::model::*;

/// The rig meters' log folder of another rig logs format version that cannot be renamed
/// aside: never written over. The rig meter comes from the rig settings
/// and meters, without a log on disk for the run, and the entry says so.
#[test]
fn rig_logs_of_another_version_that_cannot_be_set_aside() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs");
    let found = rig_logs::VERSION + 1;
    set_version(&s.manifests().0, found);
    let Some(st) = s.held_run("held-rig-logs", true) else {
        return;
    };
    let d = entry(&st, StateFile::RigLogs, found, rig_logs::VERSION);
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
    let found = rig_logs::VERSION + 1;
    set_version(&s.manifests().0, found);
    s.only_previous();
    let Some(st) = s.held_run("held-rig-logs-prev", true) else {
        return;
    };
    let d = entry(&st, StateFile::RigLogs, found, rig_logs::VERSION);
    assert_eq!(d.reason, RIG_LOGS_HELD);
    assert!(st.autosave.rig_logs_held);
}

/// Damaged rig logs that cannot be set aside: held the same way.
#[test]
fn damaged_rig_logs_that_cannot_be_set_aside_are_held() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs-damaged");
    std::fs::write(s.manifests().0, b"{").unwrap();
    let _ = std::fs::remove_file(s.manifests().1);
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

/// Rig logs of the session format (`session.json`, no `logs.json`) that cannot be
/// renamed aside: held as one of another version, never written into.
#[test]
fn session_shaped_rig_logs_that_cannot_be_set_aside_are_held() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs-session-shaped");
    let (cur, prev) = s.manifests();
    std::fs::remove_file(cur).unwrap();
    let _ = std::fs::remove_file(prev);
    let head = format!(r#"{{"format":"ac2-session","version":{SESSION_VERSION}}}"#);
    std::fs::write(s.folder.join("session.json"), head).unwrap();
    let Some(st) = s.held_run("held-rig-logs-session-shaped", true) else {
        return;
    };
    let d = entry(&st, StateFile::RigLogs, 0, rig_logs::VERSION);
    assert_eq!(d.set_aside_as, None);
    assert!(
        d.reason.ends_with(&format!("; {RIG_LOGS_HELD}")),
        "{}",
        d.reason
    );
    assert!(st.autosave.rig_logs_held);
}

/// A damaged `logs.json` beside a readable `logs.prev.json`, in a folder that refuses
/// changes: the previous one is restored, the damaged one stays and says so, and a write a
/// new rig meter asks for waits, never renaming the damaged one over the previous one; once
/// the folder accepts changes mid-run, a retry sets it aside (never deleting it) and its
/// entry says so.
#[test]
fn slow_a_damaged_rig_logs_manifest_beside_a_restored_previous_is_kept() {
    let s = Seeded::new(Which::RigLogs, "held-rig-logs-damaged-current");
    let (cur, prev) = s.manifests();
    std::fs::copy(&cur, &prev).unwrap();
    let good = std::fs::read(&prev).unwrap();
    std::fs::write(&cur, b"{").unwrap();
    let Some(ro) = read_only(&s.folder) else {
        return;
    };
    let (h, backend) = s.start("held-rig-logs-damaged-current", true);
    let mut late = None;
    let st = meters_then(h, &backend, &s.also(), |c| {
        let d = entry_within(c, AFTER_A_FAILURE, |_| true);
        assert_eq!(
            (d.kind, d.cause, d.set_aside_as.clone()),
            (StateFile::RigLogs, SetAsideCause::Damaged, None)
        );
        assert!(
            d.reason.ends_with(
                "; restored from the previous copy; the damaged logs.json stays in place; \
                 the manifest is not written until it can be renamed"
            ),
            "{}",
            d.reason
        );
        c.ok(Command::MeasCreate {
            config: rig_meter("Two"),
        });
        std::thread::sleep(PAST_AN_AUTOSAVE);
        assert_eq!(
            std::fs::read(&prev).unwrap(),
            good,
            "the previous one as it was"
        );
        assert_eq!(
            std::fs::read(&cur).unwrap(),
            b"{",
            "the damaged one in place"
        );
        drop(ro);
        late = Some(entry_within(c, AFTER_A_FAILURE, |d| {
            d.set_aside_as.is_some()
        }));
    });
    let kept: Vec<_> = std::fs::read_dir(&s.folder)
        .unwrap()
        .flatten()
        .filter(|e| std::fs::read(e.path()).is_ok_and(|b| b == b"{"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let [kept] = kept.as_slice() else {
        panic!("{kept:?}")
    };
    assert!(kept.starts_with("logs.json.damaged-"), "{kept}");
    let late = late.unwrap();
    assert!(
        late.set_aside_as
            .as_deref()
            .is_some_and(|a| a.ends_with(kept.as_str())),
        "{late:?}"
    );
    assert!(
        late.reason.ends_with(
            "; restored from the previous copy; the damaged logs.json was set aside later \
             in the run"
        ),
        "{}",
        late.reason
    );
    // Written since, naming the rig meter's log carried on.
    let m = rig_logs::read_manifest(&s.folder).unwrap();
    assert!(m.logs.iter().any(|l| l.meas == RIG_METER), "{m:?}");
    assert!(st.measurements.iter().any(|m| m.config.name == "Two"));
}
