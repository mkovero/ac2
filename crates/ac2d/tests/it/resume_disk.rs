//! Resume stream at start when the rig settings cannot be written (a read-only directory):
//! a close, an open or the setting turned off that cannot be written stays in force for the
//! run, the reply warns, the state says what the file still holds, and the daemon writes it
//! once it can; a start that cannot write the file resumes nothing.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::resume::{daemon, full, on_disk, open_now, opened, resume, start, start_on, until};

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use ac2_proto::model::*;
use ac2_proto::{Command, Request, Warning};
use ac2d::Daemon;
use common::*;

/// `dir` read-only while held; writable again when dropped, a failed assertion included,
/// so the temporary directory can be removed.
struct ReadOnly<'a>(&'a Path);

impl ReadOnly<'_> {
    /// Writable again now.
    fn lift(self) {}
}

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

/// `cmd`'s warnings; it must succeed.
fn warned(c: &mut Client, cmd: Command) -> Vec<Warning> {
    let id = c.next_id();
    let r = c.call_req(Request::new(id, cmd));
    assert!(r.result.is_ok(), "{:?}", r.result);
    r.warnings
}

fn not_stored(w: &[Warning]) -> bool {
    matches!(w, [Warning::ResumeNotStored { .. }])
}

/// A close that cannot be written closes anyway and warns; the state keeps saying the file
/// still holds the stream until the daemon has written the close, which it does once it
/// can; the next start then opens nothing.
#[test]
fn a_close_not_written_is_written_once_it_can_be() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-close-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert!(not_stored(&warned(&mut c, Command::StreamClose)));
    // Every reply that touches it warns while it is not stored.
    assert!(not_stored(&warned(&mut c, Command::StreamClose)));
    let st = c.state();
    assert!(st.stream.open.is_none(), "closed anyway");
    assert_eq!(
        st.rig.resume_stream,
        Some(stored.clone()),
        "what the file holds"
    );
    // Every client reads it: the reason names no path on this host.
    assert_eq!(
        st.rig.resume_not_stored.as_deref(),
        Some("cannot write rig settings: Permission denied (os error 13)")
    );
    assert_eq!(on_disk(dir.path()), Some(stored));
    // Writable again: the close is written within a second or so.
    ro.lift();
    until(&mut c, "the close written", |st| {
        st.rig.resume_not_stored.is_none() && st.rig.resume_stream.is_none()
    });
    assert_eq!(on_disk(dir.path()), None);
    drop(c);
    h.shutdown();

    let (h, _backend) = start("resume-disk-close-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(c.state().stream.open.is_none());
    drop(c);
    h.shutdown();
}

/// A close never written (the daemon stopped while the file could not be written) leaves
/// the file holding the stream, as the state said all along: the next start reopens it.
#[test]
fn a_close_never_written_is_reopened_as_the_state_said() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-never-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert!(not_stored(&warned(&mut c, Command::StreamClose)));
    assert_eq!(c.state().rig.resume_stream, Some(stored.clone()));
    drop(c);
    h.shutdown();
    ro.lift();

    let (h, _backend) = start("resume-disk-never-2", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(opened(&mut c, "the stream the file held").config, stored);
    drop(c);
    h.shutdown();
}

/// An open that cannot be written opens and warns; the state does not claim it is stored.
#[test]
fn an_open_not_written_is_not_claimed_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-open", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert!(not_stored(&warned(
        &mut c,
        Command::StreamOpen { config: full() }
    )));
    let st = c.state();
    assert!(st.stream.open.is_some());
    assert_eq!(
        st.rig.resume_stream, None,
        "the file holds nothing to resume"
    );
    assert!(st.rig.resume_not_stored.is_some());
    ro.lift();
    let stored = open_now(&mut c);
    until(&mut c, "the open written", |st| {
        st.rig.resume_stream.as_ref() == Some(&stored)
    });
    drop(c);
    h.shutdown();
}

/// Turned off while the stored stream waits for its device, and the file cannot be
/// written: the attempts end at once all the same, the reply warns, and the state says
/// the file still holds the stream until the daemon writes the change.
#[test]
fn turned_off_unwritten_still_ends_the_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-off-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    drop(c);
    h.shutdown();

    let backend = manual_rig();
    backend.vanish(None);
    let h = start_on("resume-disk-off-2", dir.path(), backend.clone());
    let (mut c, _sub) = connect(&h, &[]);
    until(&mut c, "waiting", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::Waiting { .. })
    });
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    let base = c.state().rig.rev;
    assert!(not_stored(&warned(
        &mut c,
        Command::RigResumeStreamAtStart { base, on: false }
    )));
    let base = c.state().rig.rev;
    assert!(not_stored(&warned(
        &mut c,
        Command::RigResumeStreamAtStart { base, on: false }
    )));
    let st = c.state();
    assert!(!st.rig.resume_stream_at_start);
    assert_eq!(st.rig.resume_progress, ResumeProgress::Idle);
    assert_eq!(
        st.rig.resume_stream,
        Some(stored),
        "the file still holds it"
    );
    backend.restore();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(c.state().stream.open.is_none(), "no attempt after off");
    ro.lift();
    until(&mut c, "the off written", |st| {
        st.rig.resume_not_stored.is_none() && st.rig.resume_stream.is_none()
    });
    assert_eq!(rig_json_at(dir.path())["resume_at_start"], false);
    drop(c);
    h.shutdown();
}

/// A start that cannot write the rig settings resumes nothing: a close it took would not
/// be kept. It says why.
#[test]
fn a_start_that_cannot_write_resumes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-start-1", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    drop(c);
    h.shutdown();
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    let h = Daemon::start(daemon(
        "resume-disk-start-2",
        dir.path(),
        manual_rig(),
        false,
    ));
    let h = h.unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let st = until(&mut c, "not resumed", |st| {
        matches!(st.rig.resume_progress, ResumeProgress::NotResumed { .. })
    });
    let ResumeProgress::NotResumed { error, .. } = &st.rig.resume_progress else {
        unreachable!()
    };
    assert!(error.contains("cannot be written"), "{error}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(c.state().stream.open.is_none());
    drop(c);
    h.shutdown();
    ro.lift();
}

fn rig_json_at(dir: &Path) -> serde_json::Value {
    crate::rig_meas::rig_json(dir)
}

/// A close not written, then the same stream opened again before anything was written:
/// the file holds it already, so nothing is missing and nothing warns.
#[test]
fn the_same_stream_opened_again_needs_no_write() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-same", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let stored = open_now(&mut c);
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert!(not_stored(&warned(&mut c, Command::StreamClose)));
    assert!(warned(&mut c, Command::StreamOpen { config: full() }).is_empty());
    let st = c.state();
    assert_eq!(st.rig.resume_not_stored, None);
    assert_eq!(st.rig.resume_stream, Some(stored));
    ro.lift();
    drop(c);
    h.shutdown();
}

/// A rig meter's change written while a close waits to be written writes the close too
/// (within the commit of the meter's change, which commits nothing more): the state says
/// so right after.
#[test]
fn a_rig_meter_write_heals_a_close_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("resume-disk-meter", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen { config: full() });
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert!(not_stored(&warned(&mut c, Command::StreamClose)));
    ro.lift();
    c.ok(Command::MeasCreate {
        config: crate::rig_meas::rig_meter("Stage"),
    });
    assert_eq!(on_disk(dir.path()), None, "written with the meter");
    until(&mut c, "the state follows", |st| {
        st.rig.resume_not_stored.is_none() && st.rig.resume_stream.is_none()
    });
    drop(c);
    h.shutdown();
}

const DENIED: &str = "cannot write rig settings: Permission denied (os error 13)";

/// A rig meter made while the file cannot be written meters all the same; the state says a
/// restart would not have it until the daemon has written it, by itself.
#[test]
fn a_rig_meter_not_written_says_so_until_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("monitor-disk-meter", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    assert_eq!(c.state().rig.monitor_not_stored, None);
    c.ok(Command::MeasCreate {
        config: crate::rig_meas::rig_meter("Stage"),
    });
    let st = until(&mut c, "said not stored", |st| {
        st.rig.monitor_not_stored.is_some()
    });
    assert_eq!(st.rig.monitor_not_stored.as_deref(), Some(DENIED));
    assert_eq!(st.measurements.len(), 1, "it meters");
    ro.lift();
    until(&mut c, "the meter written", |st| {
        st.rig.monitor_not_stored.is_none()
    });
    let meters = rig_json_at(dir.path())["meters"].clone();
    assert_eq!(meters.as_array().map(Vec::len), Some(1), "{meters}");
    drop(c);
    h.shutdown();
}

/// The audio configuration the monitor at start would reopen, opened while the file cannot
/// be written: said, and written once it can be.
#[test]
fn a_monitor_stream_not_written_says_so_until_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("monitor-disk-stream", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: crate::rig_meas::rig_meter("Stage"),
    });
    let base = c.state().rig.rev;
    c.ok(Command::RigMonitorAtStart { base, on: true });
    let Some(ro) = read_only(dir.path()) else {
        return;
    };
    c.ok(Command::StreamOpen { config: full() });
    let st = c.state();
    assert_eq!(st.rig.monitor_not_stored.as_deref(), Some(DENIED));
    assert!(rig_json_at(dir.path())["monitor_stream"].is_null());
    ro.lift();
    until(&mut c, "the stream written", |st| {
        st.rig.monitor_not_stored.is_none()
    });
    assert!(!rig_json_at(dir.path())["monitor_stream"].is_null());
    drop(c);
    h.shutdown();
}
