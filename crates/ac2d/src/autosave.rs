//! Autosave of the measurements and traces, in the session file format
//! (`ac2_traces::session`), so that a daemon restart (a new `--max-level`, a crash, a reboot)
//! does not lose them.
//!
//! ```text
//! <dir>/session.json        the current autosave's manifest
//! <dir>/session.prev.json   the one before it, kept as a backup
//! <dir>/traces/, <dir>/spl/ the files either names
//! <dir>.v<N>                an autosave of session format N that this build cannot read, set aside
//! <dir>.damaged-<time>      an unreadable autosave, set aside
//! <dir>.damaged-files/      trace and log files an autosave named but could not read
//! <dir>.unnamed-files/      log files no meter carries on, `<file>.unnamed-<time>` (left
//!                           by a run whose manifest never named them, named only by an
//!                           unreadable manifest, refused, or not appendable), and logs
//!                           ended while the daemon ran, `<file>.ended-<time>`
//! <dir>.set-aside-<time>    the items of a readable autosave this build refuses, a session
//! <dir>.unrestored          the autosave a `--no-restore` start did not load
//! ```
//!
//! The directory is updated in place ([`session::save_autosave`]): a write adds the trace
//! files that are not there yet (named by their content, so an unchanged trace is never
//! written again), then the current manifest becomes the previous one and the new manifest
//! is renamed into place. A failed or interrupted write therefore leaves the last good
//! manifest, and a damaged current manifest falls back to the previous one.
//!
//! Each SPL meter's log is a file the write thread appends to ([`spl_files`]); the
//! manifest names it and a log's growth is not a change to write. What a running meter
//! costs the disk is its new rows. A file that appears between writes (a band log's, with
//! its first band row) is named by the write thread itself ([`kept`]).
//!
//! Writes run on their own thread: a session with long sweeps holds megabytes of impulse
//! response, and the control thread must keep answering while that reaches the disk.
//! The working state's small files (`working.json`, the recovery copy put in place) are
//! written on the same thread ([`Autosaver::run`]), in the order the control thread asks.

mod kept;
mod rig_logs;
mod spl_files;
pub(crate) mod unmoved;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ac2_proto::model::{PlanSpec, SetAsideCause, StateFile, TraceMeta, WalkState};
use ac2_proto::units::MeasId;
use ac2_traces::session::{
    self, MANIFEST, Manifest, PREV_MANIFEST, SavedMeasurement, SavedSplLogFile,
    Session as SessionData, SessionError, SplLogOnDisk,
};
use ac2_traces::session::{Dropped, DroppedKind};

use self::kept::Kept;
pub(crate) use self::rig_logs::RigLogs;
use self::spl_files::SplFiles;
pub(crate) use self::spl_files::{LogSpec, Resume};
use crate::control::ControlMsg;
use crate::damage::{Cause, Damage};
use crate::leq_log::runs::Waker;

/// Quiet time after the last change before a write: a burst of edits (a slot moved, a
/// rename, a delay typed) becomes one write.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(1500);
/// Longest a change waits while changes keep coming (delay tracking).
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(10);
/// Wait before writing again after a failed write.
pub(crate) const RETRY: Duration = Duration::from_secs(10);

/// What a write would put in the manifest: trace data never changes without its metadata
/// being committed again, and an SPL log's file only grows until another log (another id)
/// replaces it, so equal fingerprints mean equal autosaves.
/// What a write holds: the measurements, the traces, the SPL logs' lengths, and the walks
/// with their plans.
pub(crate) type Fingerprint = (
    Vec<SavedMeasurement>,
    Vec<TraceMeta>,
    Vec<(MeasId, u64)>,
    (Vec<WalkState>, Vec<PlanSpec>),
);

/// `<dir><suffix>` beside `dir`.
fn sibling(dir: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let name = dir
        .file_name()
        .map_or_else(|| "autosave".into(), |n| n.to_string_lossy().into_owned());
    dir.with_file_name(format!("{prefix}{name}{suffix}"))
}

/// Writes `data` as the current autosave in `dir`, naming the `linked` SPL log files; the
/// current manifest becomes the previous one. Returns the manifest written.
pub(crate) fn write(
    dir: &Path,
    data: &SessionData,
    linked: &[SavedSplLogFile],
) -> Result<Manifest, SessionError> {
    let keep = unmoved::keep(dir)?;
    let m = session::save_autosave(dir, data, linked, &keep)?;
    #[cfg(unix)]
    if let Some(parent) = dir.parent()
        && let Ok(d) = fs::File::open(parent)
    {
        // Persists a newly created directory.
        let _ = d.sync_all();
    }
    Ok(m)
}

/// Renames `p` to `<p>.<tag>` (with the time, then a count, appended while that is taken), keeping it for the
/// operator to inspect or load by path. Returns where it went.
pub(crate) fn set_aside(p: &Path, tag: &str) -> Option<PathBuf> {
    let mut to = sibling(p, "", &format!(".{tag}"));
    let t = crate::util::wall_ns() / 1_000_000_000;
    let mut n = 1;
    // A name that cannot be looked at (its directory hidden, or not a directory) is never
    // free; nor is any other there, so the search ends.
    loop {
        match present(&to) {
            Ok(false) => break,
            Ok(true) if n <= FREE_NAME_TRIES => {}
            Ok(true) => {
                tracing::warn!("cannot set {} aside: no free name", p.display());
                return None;
            }
            Err(e) => {
                tracing::warn!("cannot set {} aside: {e}", p.display());
                return None;
            }
        }
        to = match n {
            1 => sibling(p, "", &format!(".{tag}-{t}")),
            _ => sibling(p, "", &format!(".{tag}-{t}-{n}")),
        };
        n += 1;
    }
    match fs::rename(p, &to) {
        Ok(()) => Some(to),
        Err(e) => {
            tracing::warn!("cannot set {} aside: {e}", p.display());
            None
        }
    }
}

/// Names [`set_aside`] tries past the first before it gives up.
const FREE_NAME_TRIES: u32 = 1000;

/// Moves the autosave out of the way for a `--no-restore` start: to `<dir>.unrestored`
/// (`.unrestored-<time>` when that is taken: an older one is kept), so that the work is
/// still on disk (`session load <path>`). `Err` when `dir` is not out of the way and so not
/// this run's to write: why, for autosave off this run. A dangling link stays as it is.
pub(crate) fn skip_restore(dir: &Path) -> Result<(), String> {
    unmoved::clear(dir);
    match at(dir) {
        At::Nothing => return Ok(()),
        At::Something => {}
        At::Held(h, _) => return Err(h.autosave_reason()),
    }
    match set_aside(dir, "unrestored") {
        Some(to) => {
            tracing::info!(
                "autosave not restored (--no-restore); it is kept in {}",
                to.display()
            );
            Ok(())
        }
        None => {
            tracing::warn!(
                "autosave not restored (--no-restore) and left in place; not written this run"
            );
            Err("autosave folder not moved (--no-restore); move it, restart ac2d".into())
        }
    }
}

/// What is at a session folder's path before it is read.
enum At {
    Nothing,
    Something,
    /// Left as it is, unread: a link to nothing (a disk not mounted yet would be cut off
    /// for good were the link moved), or a path that cannot be looked at. Why, for its
    /// entry.
    Held(Held, String),
}

fn at(dir: &Path) -> At {
    let cannot = |e: io::Error| {
        let why = format!("cannot be looked at ({e})");
        At::Held(Held::CannotLook(e.kind()), why)
    };
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => At::Nothing,
        Err(e) => cannot(e),
        Ok(m) if m.is_symlink() => match fs::metadata(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                At::Held(Held::Dangling, "a link to nothing, left as it is".into())
            }
            Err(e) => cannot(e),
            Ok(_) => At::Something,
        },
        Ok(_) => At::Something,
    }
}

/// An autosave read back.
pub(crate) struct Restored {
    pub(crate) data: SessionData,
    /// The manifest it came from.
    pub(crate) from: PathBuf,
    /// Where its SPL logs were read from, to append to them.
    pub(crate) logs: Vec<SplLogOnDisk>,
}

/// Damage found by [`restore`] for an unreadable whole (`path`, `to`).
fn whole(
    kind: StateFile,
    e: &SessionError,
    path: &Path,
    to: Option<PathBuf>,
    what: &str,
) -> Damage {
    let d = Damage {
        kind,
        cause: crate::damage::Cause::Damaged,
        unread: Vec::new(),
        start_max_level: None,
        path: path.to_owned(),
        set_aside_as: to,
        reason: format!("{e}; {what}"),
    };
    d.log();
    d
}

/// Moves file `rel` of `dir` into directory `into` as `<rel flattened>.<tag>-<time>`, out of
/// reach of the sweep that deletes the files a manifest no longer names; set aside under
/// that name where it lies (which the sweep also leaves) when it cannot be moved there.
fn move_aside(dir: &Path, rel: &str, into: &Path, tag: &str) -> std::io::Result<PathBuf> {
    let from = dir.join(rel);
    let flat = rel.replace(['/', '\\'], "_");
    fs::create_dir_all(into)
        .and_then(|()| {
            // The directory may be new and holds the only copy of what is moved into it:
            // its own entry must survive a cut, which syncing it alone does not promise.
            if let Some(parent) = into.parent() {
                let _ = ac2_paths::sync_dir(parent);
            }
            ac2_paths::set_aside_into(&from, into, &flat, tag)
        })
        .or_else(|e| {
            tracing::warn!(
                "cannot move {} to {}: {e}; set aside where it is",
                from.display(),
                into.display()
            );
            ac2_paths::set_aside_as(&from, tag)
        })
        .inspect_err(|_| {
            if from.exists() {
                unmoved::note(dir, rel, tag);
            }
        })
}

/// The directory [`set_logs_aside`] moves files into.
pub(crate) fn unnamed_dir(dir: &Path) -> PathBuf {
    sibling(dir, "", ".unnamed-files")
}

/// Why a log file is set aside, the tag of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aside {
    /// No meter carries it on: left by a run whose manifest never named it, named only by a
    /// manifest that could not be read, refused, or a log that could not be appended to.
    Unnamed,
    /// Its log ended while the daemon ran (`spl.log_new`, its meter gone or replaced).
    Ended,
}

impl Aside {
    fn tag(self) -> &'static str {
        match self {
            Self::Unnamed => "unnamed",
            Self::Ended => "ended",
        }
    }
}

/// Sets aside the log files `rels` of `dir` (those that exist), so that no write's sweep
/// deletes a log: the daemon never deletes one. Into [`unnamed_dir`], tagged by `why`.
/// Returns each one set aside and where it went.
pub(crate) fn set_logs_aside(dir: &Path, rels: &[String], why: Aside) -> Vec<(String, PathBuf)> {
    let into = unnamed_dir(dir);
    rels.iter()
        .filter(|r| dir.join(r).is_file())
        .filter_map(|r| match move_aside(dir, r, &into, why.tag()) {
            Ok(to) => Some((r.clone(), to)),
            Err(e) => {
                tracing::warn!("cannot set {} aside: {e}", dir.join(r).display());
                None
            }
        })
        .collect()
}

/// Whether `name` is the temporary file of a whole-file write a cut interrupted
/// (`.<name>.tmp-<pid>[-<n>]`): never a log, removed by the next write's sweep.
fn is_temporary(name: &str) -> bool {
    name.starts_with('.') && name.contains(".tmp-")
}

/// At a start, before the write thread keeps `specs`: sets aside every file in `dir`'s
/// `spl/` that none of them carries on (their files, marks and band files) and none set
/// aside already, since the first write's sweep would delete it. Returns what was set aside.
pub(crate) fn set_aside_not_carried(dir: &Path, specs: &[LogSpec]) -> Vec<(String, PathBuf)> {
    let keep: Vec<String> = specs
        .iter()
        .flat_map(|s| {
            let spl = s.resume.as_ref().map(|r| r.file.clone());
            let mark = spl.as_deref().map(ac2_traces::log_mark::rel_of);
            let bands = s.resume_bands.as_ref().map(|r| r.file.clone());
            [spl, mark, bands].into_iter().flatten()
        })
        .collect();
    let spl = dir.join(session::SPL_DIR);
    let rels: Vec<String> = fs::read_dir(&spl)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !ac2_paths::is_set_aside(n) && !is_temporary(n))
        .map(|n| format!("{}/{n}", session::SPL_DIR))
        .filter(|r| !keep.contains(r))
        .collect();
    let aside = set_logs_aside(dir, &rels, Aside::Unnamed);
    if !aside.is_empty() {
        // Named, so the journal of the start says on its own what went where.
        const SHOWN: usize = 8;
        let mut names: Vec<&str> = aside.iter().take(SHOWN).map(|(r, _)| r.as_str()).collect();
        let more = format!("and {} more", aside.len().saturating_sub(SHOWN));
        if aside.len() > SHOWN {
            names.push(&more);
        }
        tracing::warn!(
            "{} file(s) in {} that no SPL meter carries on are set aside in {}: {}",
            aside.len(),
            spl.display(),
            unnamed_dir(dir).display(),
            names.join(", ")
        );
    }
    aside
}

/// Moves the files a lenient read left out (`dropped`, relative to `dir`) out of the
/// autosave, where the next write would delete them as unnamed: into `<dir>.damaged-files/`,
/// each named `<file>.damaged-<time>`; a log of another format version, which is not
/// damaged, into `<dir>.old-version-files/` as `<file>.v<version>-<time>`, plain CSV of
/// its own version. None replaces a file set aside before. One that cannot be moved there
/// is set aside under that name where it lies, which the write's sweep leaves alone.
pub(crate) fn set_dropped_aside(dir: &Path, dropped: Vec<Dropped>) -> Vec<Damage> {
    let damaged = sibling(dir, "", ".damaged-files");
    let old = sibling(dir, "", ".old-version-files");
    dropped
        .into_iter()
        .map(|d| {
            let version = match d.cause {
                SetAsideCause::OtherVersion { found, reads } => Some((found, reads)),
                SetAsideCause::Damaged => None,
            };
            let into = if version.is_some() { &old } else { &damaged };
            let tag = version.map_or_else(|| "damaged".into(), |(v, _)| format!("v{v}"));
            let from = dir.join(&d.file);
            let moved = move_aside(dir, &d.file, into, &tag);
            let (set_aside_as, what) = match moved {
                Ok(to) => (Some(to), "left out".to_owned()),
                Err(_) if !from.exists() => (None, "left out".to_owned()),
                // Renaming it where it lies failed: its folder refuses changes, and so the
                // sweep's removal of a file no manifest names. The meter starts a new file.
                Err(e) => {
                    tracing::warn!("cannot set {} aside: {e}", from.display());
                    (None, "left out; ".to_owned() + STAYS)
                }
            };
            let what = match d.kind {
                DroppedKind::Trace => format!("{what}; the trace is not restored"),
                DroppedKind::SplLog if version.is_some() => {
                    format!("{what} as plain CSV of its own version; the meter starts a new log")
                }
                DroppedKind::SplLog => format!("{what}; the meter starts a new log"),
                DroppedKind::BandLog => format!("{what}; the meter starts without band history"),
            };
            let kind = match d.kind {
                DroppedKind::Trace => StateFile::Trace,
                DroppedKind::SplLog => StateFile::SplLog,
                DroppedKind::BandLog => StateFile::BandLog,
            };
            let mut damage = match version {
                // The versions are the cause's, so the reason is only what was done.
                Some(v) => Damage::other_version(kind, from, set_aside_as, v, what),
                None => Damage {
                    kind,
                    cause: Cause::Damaged,
                    path: from,
                    set_aside_as,
                    reason: format!("{}; {what}", d.reason),
                    unread: Vec::new(),
                    start_max_level: None,
                },
            };
            damage.unread = d.unread.iter().map(|r| dir.join(r)).collect();
            damage.log();
            damage
        })
        .collect()
}

/// Logs the logs a power cut left a partial tail on (a torn row, zeros). Not damage: every
/// whole row was read, and the tail is cut off before the next append.
fn note_torn_tails(dir: &Path, logs: &[SplLogOnDisk]) {
    let files = logs.iter().flat_map(|l| {
        std::iter::once((l.file.as_str(), l.complete_len))
            .chain(l.bands.iter().map(|b| (b.file.as_str(), b.complete_len)))
    });
    for (file, complete) in files {
        let p = dir.join(file);
        if let Ok(m) = fs::metadata(&p)
            && m.len() > complete
        {
            tracing::warn!(
                "{}: a partial tail of {} bytes after the last whole row (a cut write) is left \
                 out and cut off before the next append",
                p.display(),
                m.len() - complete
            );
        }
    }
}

/// The autosave in `dir`: its current manifest, else the previous one. An autosave of
/// another session format version is set aside, as is an unreadable one; neither is
/// deleted. A trace or log file that cannot be read costs only itself (moved out by
/// [`set_dropped_aside`]). What was damaged comes back beside the autosave. An item that
/// reads but that a load refuses is the control thread's to take out (its `salvage`, then
/// [`keep_set_aside`]).
pub(crate) fn restore(dir: &Path) -> Read {
    restore_as(
        dir,
        StateFile::Autosave,
        "started with an empty session",
        "the session is not autosaved until the folder is moved away and ac2d restarted",
    )
}

/// A session folder that is not out of the way and was not read: nothing may write into
/// it for the run, as a write keeps only the files its own manifest or the previous one
/// names, and neither names what this build could not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    /// Its manifest is of another format version.
    OtherVersion,
    /// No manifest of it could be read.
    Damaged,
    /// The path cannot be looked at (a parent hidden, or not a directory).
    CannotLook(io::ErrorKind),
    /// A link to nothing.
    Dangling,
}

impl Held {
    /// Why the autosave is off for the run, short enough for its one line.
    pub(crate) fn autosave_reason(self) -> String {
        match self {
            Self::OtherVersion => {
                "autosave folder of another format; move it away, restart ac2d".into()
            }
            Self::Damaged => "autosave folder unreadable; move it away, restart ac2d".into(),
            Self::CannotLook(k) => format!("autosave path unusable ({k}); fix it, restart ac2d"),
            Self::Dangling => "autosave path is a link to nothing; fix it, restart ac2d".into(),
        }
    }
}

/// The working state's file, beside an autosave's (or a recovery copy's) manifest.
pub(crate) const WORKING_FILE: &str = "working.json";

/// What an entry of a file left in place says once a later try set it aside after all.
pub(crate) fn set_aside_later(reason: &str) -> String {
    let mut r = reason.replace(STAYS, "it was set aside where it lies later in the run");
    for (name, what) in [(MANIFEST, "the manifest"), (WORKING_FILE, "it")] {
        r = r.replace(
            &stays_in_place(name, what),
            &format!("the damaged {name} was set aside later in the run"),
        );
    }
    r.replace(REPLACED_STAYS, "not read, set aside later in the run")
}

/// A file that could be neither moved nor renamed, in its entry.
const STAYS: &str =
    "it could not be moved or renamed and stays where it is while its folder refuses changes";

/// A damaged file `name` that could not be renamed, in its entry; `what` names it again.
pub(crate) fn stays_in_place(name: &str, what: &str) -> String {
    format!("the damaged {name} stays in place; {what} is not written until it can be renamed")
}

/// The recovery copy of a replaced session that does not read and could not be renamed,
/// in its entry.
pub(crate) const REPLACED_STAYS: &str = "not read and left in place, never replaced or removed: a \
     New or Open this run keeps its copy of unsaved changes in memory only";

/// What a start read from a session folder ([`restore_as`]).
pub(crate) struct Read {
    pub(crate) restored: Option<Restored>,
    pub(crate) damage: Vec<Damage>,
    /// The whole folder left in place unread: the run must not write there.
    pub(crate) held: Option<Held>,
}

/// [`restore`], a directory set aside whole (damaged, or of another version) reported as
/// `kind`, with `instead`: what the start does without it. A directory that cannot be
/// renamed aside is left as it is and [`Read::held`] says so; `held` is what the run does
/// without writing there, for its entry.
pub(crate) fn restore_as(dir: &Path, kind: StateFile, instead: &str, held: &str) -> Read {
    unmoved::clear(dir);
    if let At::Held(h, why) = at(dir) {
        let d = Damage {
            kind,
            cause: crate::damage::Cause::Damaged,
            unread: Vec::new(),
            start_max_level: None,
            path: dir.to_owned(),
            set_aside_as: None,
            reason: format!("{why}; {instead}; nothing is written there this run"),
        };
        d.log();
        return Read {
            restored: None,
            damage: vec![d],
            held: Some(h),
        };
    }
    let (cur, prev) = (dir.join(MANIFEST), dir.join(PREV_MANIFEST));
    let unreadable = |e: &SessionError| match ac2_paths::set_aside_damaged(dir) {
        Ok(to) => Read {
            restored: None,
            damage: vec![whole(kind, e, dir, Some(to), instead)],
            held: None,
        },
        Err(_) => Read {
            restored: None,
            damage: vec![whole(
                kind,
                e,
                dir,
                None,
                &format!("{instead}; never written over; {held}"),
            )],
            held: Some(Held::Damaged),
        },
    };
    match manifests_there(dir) {
        // Nothing, or the SPL logs of a first write that never completed.
        Ok(false) => {
            return Read {
                restored: None,
                damage: Vec::new(),
                held: None,
            };
        }
        Ok(true) => {}
        Err(e) => {
            return unreadable(&SessionError::Io {
                path: dir.to_owned(),
                msg: format!("cannot read it: {e}"),
            });
        }
    }
    let restored = |data, from, logs: Vec<SplLogOnDisk>, dropped| {
        note_torn_tails(dir, &logs);
        Read {
            damage: set_dropped_aside(dir, dropped),
            restored: Some(Restored { data, from, logs }),
            held: None,
        }
    };
    // Not damage: another build's session, kept for it whichever manifest says so (the
    // previous one alone after a cut between a write's rename and its new manifest).
    let other = |found: u32| {
        let (d, h) = match set_aside(dir, &format!("v{found}")) {
            Some(to) => (
                Damage::other_version(
                    kind,
                    dir.to_owned(),
                    Some(to),
                    (found, session::VERSION),
                    instead.to_owned(),
                ),
                None,
            ),
            None => (
                Damage::other_version(
                    kind,
                    dir.to_owned(),
                    None,
                    (found, session::VERSION),
                    format!("{instead}; never written over; {held}"),
                ),
                Some(Held::OtherVersion),
            ),
        };
        d.log();
        Read {
            restored: None,
            damage: vec![d],
            held: h,
        }
    };
    let e = match session::load_lenient(dir, MANIFEST) {
        Ok((data, logs, dropped)) => return restored(data, cur, logs, dropped),
        Err(SessionError::Version { found, .. }) => return other(found),
        Err(e) => e,
    };
    match session::load_lenient(dir, PREV_MANIFEST) {
        Ok((data, logs, dropped)) => {
            let mut damage = Vec::new();
            if cur.exists() {
                // Kept for inspection; a manifest of that name is not read. One that cannot
                // be renamed stays, and no write goes on until it is (a write would rename
                // it over the previous one, the session just restored).
                let d = match ac2_paths::set_aside_damaged(&cur) {
                    Ok(to) => whole(kind, &e, &cur, Some(to), "restored the previous manifest"),
                    Err(_) => {
                        unmoved::note(dir, MANIFEST, "damaged");
                        whole(
                            kind,
                            &e,
                            &cur,
                            None,
                            &format!(
                                "restored from the previous copy; {}",
                                stays_in_place(MANIFEST, "the manifest")
                            ),
                        )
                    }
                };
                damage.push(d);
            }
            let mut r = restored(data, prev, logs, dropped);
            damage.append(&mut r.damage);
            r.damage = damage;
            r
        }
        Err(SessionError::Version { found, .. }) => other(found),
        Err(_) => unreadable(&e),
    }
}

/// Whether anything is at `p`: only a path that is not there at all is nothing. A
/// dangling link, or a path its directory refuses to show, is something not read.
pub(crate) fn present(p: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether `dir` holds a manifest of either name; an error when something is at `dir`
/// that cannot be looked into as a directory.
fn manifests_there(dir: &Path) -> io::Result<bool> {
    if !present(dir)? {
        return Ok(false);
    }
    if !fs::metadata(dir)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "not a directory",
        ));
    }
    Ok(present(&dir.join(MANIFEST))? || present(&dir.join(PREV_MANIFEST))?)
}

/// Writes the items a restore took out of the autosave in `dir` (`aside`) as a session of
/// their own beside it, `<dir>.set-aside-<time>`: the next write leaves them out of the
/// autosave, and there they stay to inspect or load by path. Returns where.
pub(crate) fn keep_set_aside(dir: &Path, aside: &SessionData) -> Option<PathBuf> {
    let t = crate::util::wall_ns() / 1_000_000_000;
    let mut to = sibling(dir, "", &format!(".set-aside-{t}"));
    let mut n = 2;
    while to.exists() {
        to = sibling(dir, "", &format!(".set-aside-{t}-{n}"));
        n += 1;
    }
    match session::save(&to, aside) {
        Ok(_) => Some(to),
        Err(e) => {
            tracing::warn!("autosave: cannot keep the items set aside: {e}");
            None
        }
    }
}

/// What the write thread is asked to do.
enum Job {
    /// Keep these SPL logs on disk (a restore's, with where their files stand).
    Logs(Vec<LogSpec>),
    /// The manifest on disk holds what was restored: kept from now on, so a log file that
    /// appears before the next write is named.
    Keep,
    /// Write `data`, its SPL logs being these.
    Save {
        data: SessionData,
        logs: Vec<LogSpec>,
    },
    /// Small disk work beside the autosave (the working state's `working.json`, the
    /// recovery copy put in place or removed): in the order asked, after the writes asked
    /// before it, and finished before shutdown like a write.
    Run(Box<dyn FnOnce() + Send>),
    /// A meter's job asked for its log's high-water mark.
    Marks,
}

/// The write thread: one write at a time, each result reported to the control thread, the
/// SPL logs appended in between.
pub(crate) struct Writer {
    tx: Option<Sender<Job>>,
    /// The logs' wakers send through this; emptied before shutdown, so a log that outlives
    /// the thread holds no sender keeping its channel open.
    wake: Arc<Mutex<Option<Sender<Job>>>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    /// The autosave's writer, reporting each write to `done`.
    pub(crate) fn spawn(dir: PathBuf, done: Sender<ControlMsg>) -> std::io::Result<Self> {
        Self::spawn_named(dir, Some(done), "ac2d-autosave")
    }

    /// A writer whose writes are reported to `done` when given (else only logged).
    fn spawn_named(
        dir: PathBuf,
        done: Option<Sender<ControlMsg>>,
        name: &str,
    ) -> std::io::Result<Self> {
        // What a start finds in place comes after this.
        unmoved::clear(&dir);
        let (tx, rx) = mpsc::channel::<Job>();
        let wake = Arc::new(Mutex::new(Some(tx.clone())));
        let w = Arc::clone(&wake);
        let waker = Waker(Arc::new(move || {
            if let Some(tx) = w.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
                let _ = tx.send(Job::Marks);
            }
        }));
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut files = SplFiles::new(dir.clone(), Instant::now())
                    .reporting(done.clone())
                    .waking(waker);
                // With nobody to report to (the rig logs) the thread tries a failed write
                // again itself; the autosave's control thread asks again.
                let retries = done.is_none();
                let mut kept: Option<Kept> = None;
                loop {
                    let due = files
                        .due()
                        .into_iter()
                        .chain(kept.as_ref().and_then(Kept::due))
                        .min();
                    let job = match due {
                        Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    match job {
                        Ok(Job::Logs(logs)) => files.apply(logs),
                        Ok(Job::Keep) => match session::read_manifest(&dir) {
                            Ok(m) => kept = Some(Kept::on_disk(m, retries, Instant::now())),
                            // Not kept: the next write asked names the files.
                            Err(e) => tracing::warn!(
                                "{}: manifest not read again ({e}); the next write names \
                                 the log files",
                                dir.display()
                            ),
                        },
                        Ok(Job::Save { data, logs }) => {
                            files.apply(logs);
                            files.append_all();
                            let at = data.saved_at;
                            let linked = files.linked(&data.measurements);
                            let written = write(&dir, &data, &linked).map_err(|e| e.to_string());
                            let result = written.as_ref().map(|_| at).map_err(Clone::clone);
                            let now = Instant::now();
                            let k = Kept::after(kept.as_ref(), data, written, &dir, retries, now);
                            kept = Some(k.0);
                            if result.is_ok() {
                                tracing::debug!("saved to {}", dir.display());
                            }
                            if let Some(done) = &done {
                                let _ = done.send(ControlMsg::Autosaved {
                                    result: Box::new(result),
                                });
                            }
                        }
                        Ok(Job::Run(work)) => work(),
                        Ok(Job::Marks) => files.marks(),
                        Err(RecvTimeoutError::Timeout) => files.tick(Instant::now()),
                        Err(RecvTimeoutError::Disconnected) => {
                            // The last rows may start a file (a band log's first): named
                            // before the thread ends.
                            files.append_all();
                            if let Some(k) = kept.as_mut() {
                                k.follow(&dir, &files, Instant::now());
                            }
                            break;
                        }
                    }
                    if let Some(k) = kept.as_mut() {
                        k.follow(&dir, &files, Instant::now());
                    }
                }
                files.close_all();
            })?;
        Ok(Self {
            tx: Some(tx),
            wake,
            thread: Some(thread),
        })
    }

    fn send(&self, job: Job) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(job).is_ok())
    }

    /// Finishes the queued writes, appends and syncs the SPL logs, and ends the thread.
    fn finish(&mut self) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The control thread's side: what is on disk, what is being written, when to write next.
pub(crate) struct Autosaver {
    pub(crate) dir: PathBuf,
    writer: Writer,
    /// What the last successful write held.
    on_disk: Option<Fingerprint>,
    /// What the write in progress holds.
    in_flight: Option<Fingerprint>,
    /// First and last change not yet written.
    dirty: Option<(Instant, Instant)>,
    /// No write before this, after a failure.
    retry_at: Option<Instant>,
}

impl Autosaver {
    pub(crate) fn new(dir: PathBuf, writer: Writer) -> Self {
        Self {
            dir,
            writer,
            on_disk: None,
            in_flight: None,
            dirty: None,
            retry_at: None,
        }
    }

    /// A restore: `fp` is on disk (`None`: what was restored is not what is on disk, items
    /// having been set aside, and is written next), its SPL logs `logs`.
    pub(crate) fn restored(&mut self, fp: Option<Fingerprint>, logs: Vec<LogSpec>) {
        let as_read = fp.is_some();
        self.on_disk = fp;
        self.dirty = None;
        self.writer.send(Job::Logs(logs));
        if as_read {
            // No write follows a restore of what is on disk, perhaps for months: the write
            // thread keeps that manifest, so a band log's file started by its first row is
            // named when it appears.
            self.writer.send(Job::Keep);
        }
    }

    /// A change to the state, whose fingerprint is now `fp`. Returns whether anything is
    /// left to write.
    pub(crate) fn changed(&mut self, fp: &Fingerprint, now: Instant) -> bool {
        if self.in_flight.is_none() && self.on_disk.as_ref() == Some(fp) {
            self.dirty = None;
            return false;
        }
        self.dirty = Some((self.dirty.map_or(now, |(first, _)| first), now));
        true
    }

    /// When the next write is due.
    pub(crate) fn due(&self) -> Option<Instant> {
        if self.in_flight.is_some() {
            return None;
        }
        let (first, last) = self.dirty?;
        let at = (last + DEBOUNCE).min(first + MAX_WAIT);
        Some(self.retry_at.map_or(at, |r| at.max(r)))
    }

    /// Starts writing `data` with its SPL logs `logs` unless its fingerprint `fp` is
    /// already on disk. Returns whether a write started.
    pub(crate) fn write(&mut self, data: SessionData, fp: Fingerprint, logs: Vec<LogSpec>) -> bool {
        self.dirty = None;
        if self.on_disk.as_ref() == Some(&fp) {
            return false;
        }
        if self.writer.send(Job::Save { data, logs }) {
            self.in_flight = Some(fp);
            true
        } else {
            false
        }
    }

    /// The write in progress finished. Returns whether changes are still waiting.
    pub(crate) fn finished(&mut self, ok: bool, now: Instant) -> bool {
        let fp = self.in_flight.take();
        if ok {
            self.on_disk = fp;
            self.retry_at = None;
        } else {
            self.retry_at = Some(now + RETRY);
            if self.dirty.is_none() {
                self.dirty = Some((now, now));
            }
        }
        self.dirty.is_some()
    }

    /// Runs `work` on the write thread, after everything asked of it before. Returns
    /// whether it was queued (`false`: the thread is gone).
    pub(crate) fn run(&self, work: Box<dyn FnOnce() + Send>) -> bool {
        self.writer.send(Job::Run(work))
    }

    /// Whether anything is unwritten or being written.
    pub(crate) fn busy(&self) -> bool {
        self.dirty.is_some() || self.in_flight.is_some()
    }

    /// Shutdown: writes `data` if it is not on disk yet, and waits for the writes and the
    /// SPL logs' last rows.
    pub(crate) fn flush(&mut self, data: Option<(SessionData, Fingerprint, Vec<LogSpec>)>) {
        if let Some((data, fp, logs)) = data
            && self.on_disk.as_ref() != Some(&fp)
            && self.in_flight.as_ref() != Some(&fp)
        {
            let _ = self.writer.send(Job::Save { data, logs });
        }
        self.writer.finish();
    }
}

#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod tests;
