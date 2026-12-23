//! The rig SPL meters' logs on disk: a folder of their own, kept by a second write thread
//! exactly as the autosave keeps the session's meters' logs
//! ([`SplFiles`](super::spl_files::SplFiles) appends, the manifest names the files).
//!
//! It lives apart from the autosave because the autosave belongs to the working session:
//! a load replaces it, `--no-restore` and a damaged manifest move the whole directory
//! aside. A meter that watches a noise limit for the rig must keep its log through all of
//! that, and a restarted daemon must carry on from it, so its Leq windows (computed from
//! the log) come back where they were.
//!
//! Its manifest ([`ac2_traces::rig_logs`]) names each rig meter's log files and nothing
//! else: the meters' configuration is the rig settings' (`rig.json`), and a log's columns
//! are its file's own. So a session format change never costs the rig logs. Every start
//! writes it, and a change of the meters or their logs. Writes are not reported back: the
//! write thread keeps the manifest itself ([`kept`](super::kept)), retrying a failed write
//! and writing again when a log file appears that it does not name, as a band log's file
//! does with its first band row. A meter that may log unattended for months has no later
//! change to name either.

use std::path::{Path, PathBuf};

use ac2_proto::model::StateFile;
use ac2_proto::units::MeasId;
use ac2_traces::rig_logs::{self, RigLogsError};
use ac2_traces::session::{self, SavedSplLog, SavedSplLogFile};

use super::{Folder, Foreign, Job, Load, LogSpec, Saving, Unread, Writer};

/// What a start does without the directory's logs.
const STARTED: &str = "the rig meters' logs and Leq windows start anew";

/// What a run does with the directory left in place and not written.
const HELD: &str = "the rig meters meter without a log, their Leq windows not kept across a \
                    restart, until the folder is moved away and ac2d restarted";

/// What a write of the rig logs' manifest holds: the rig meters, and their logs (each by
/// its id, which a new log of a meter changes).
pub(crate) type Fingerprint = (Vec<MeasId>, Vec<(MeasId, u64)>);

/// The rig logs' folder as [`super::restore_as`] reads it.
const FOLDER: Folder<Load<Vec<SavedSplLog>>> = Folder {
    kind: StateFile::RigLogs,
    instead: STARTED,
    held: HELD,
    manifest: rig_logs::MANIFEST,
    prev: rig_logs::PREV_MANIFEST,
    reads: rig_logs::VERSION,
    load: |dir, name| {
        rig_logs::load_lenient(dir, name).map_err(|e| match e {
            RigLogsError::Version { found, .. } => Unread::Version(found),
            e => Unread::Damaged(e.to_string()),
        })
    },
    foreign: session_shaped,
};

/// A rig logs folder of the session format: its manifest a whole session (`session.json`)
/// and no `logs.json`. Not read: it is set aside whole, once, as `<dir>.session-v<N>`, N its
/// session format version. Its `found` is 0, below every version of this format: a session
/// format version is no version of this one, so N is said in the name and the entry's words
/// only. One whose session manifest does not read is unreadable, set aside as damaged.
fn session_shaped(dir: &Path) -> std::io::Result<Option<Foreign>> {
    let names = [session::MANIFEST, session::PREV_MANIFEST];
    let mut there = false;
    for name in names {
        there |= super::present(&dir.join(name))?;
    }
    if !there {
        return Ok(None);
    }
    let Some(v) = names
        .into_iter()
        .find_map(|n| session::peek_named(dir, n))
        .map(|p| p.version)
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "it holds a {} that does not read and no {}",
                session::MANIFEST,
                rig_logs::MANIFEST
            ),
        ));
    };
    Ok(Some(Foreign {
        tag: format!("session-v{v}"),
        found: 0,
        what: format!(
            "a rig logs folder in session format {v}, from before the rig logs had a format \
             of their own"
        ),
    }))
}

/// Writes the rig logs' manifest into `dir`, naming the `linked` log files. Returns the
/// manifest written.
pub(super) fn write(
    dir: &Path,
    linked: &[SavedSplLogFile],
) -> Result<rig_logs::Manifest, RigLogsError> {
    let keep = super::unmoved::keep(dir, (rig_logs::MANIFEST, rig_logs::PREV_MANIFEST))?;
    let m = rig_logs::Manifest::naming(linked);
    rig_logs::write(dir, &m, &keep)?;
    #[cfg(unix)]
    if let Some(parent) = dir.parent() {
        // Persists a newly created directory.
        let _ = ac2_paths::sync_dir(parent);
    }
    Ok(m)
}

/// The rig meters' log directory and its write thread.
pub(crate) struct RigLogs {
    dir: PathBuf,
    writer: Writer,
    /// What the last write asked held.
    asked: Option<Fingerprint>,
    /// Logs found at a start without rig meters, left as they are: set aside only before
    /// the first write, whose sweep would reach them.
    found: bool,
}

impl RigLogs {
    /// Starts the write thread for `dir`.
    pub(crate) fn spawn(dir: PathBuf) -> std::io::Result<Self> {
        let writer = Writer::spawn_named(
            dir.clone(),
            None,
            "ac2d-rig-logs",
            &ac2_traces::session::upgrade::THIS_VERSION,
        )?;
        Ok(Self {
            dir,
            writer,
            asked: None,
            found: false,
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the directory holds, read at start (a damaged one is set aside, never
    /// deleted, as is a damaged log file), and what was damaged.
    pub(crate) fn read(&self) -> super::Read<Vec<SavedSplLog>> {
        // The meters come from the rig settings: a directory of another version costs only
        // their history.
        super::restore_as(&self.dir, &FOLDER)
    }

    /// Whether anything is at the directory's path (a path that cannot be looked at
    /// counts): a start without rig meters still looks at it, since a meter made later
    /// would write over what this build does not read as its own.
    pub(crate) fn anything_there(&self) -> bool {
        !matches!(super::present(&self.dir), Ok(false))
    }

    /// At the start, before [`restored`](Self::restored): sets aside the files in `spl/`
    /// that none of `specs` carries on. Returns each one and where it went.
    pub(crate) fn set_aside_not_carried(&self, specs: &[LogSpec]) -> Vec<(String, PathBuf)> {
        super::set_aside_not_carried(&self.dir, specs)
    }

    /// A start without rig meters found logs here and leaves them as they are: rig meters
    /// put back in the rig settings carry them on at the next start. Only a write of this
    /// run (a meter made) would sweep them, so the first one sets them aside before it.
    pub(crate) fn leave_found(&mut self) {
        self.found = true;
    }

    /// The logs `logs` carry on in their files. Claims nothing about the manifest: what was
    /// read may name fewer meters, other settings or no file at all, so the first
    /// [`changed`](Self::changed) after it writes the manifest of the meters now logging.
    pub(crate) fn restored(&mut self, logs: Vec<LogSpec>) {
        self.writer.send(Job::Logs(logs));
    }

    /// Writes the manifest when what it names changed since the last write asked.
    pub(crate) fn changed(&mut self, fp: Fingerprint, logs: Vec<LogSpec>) {
        // A rig that never had a meter gets no directory.
        if self.asked.as_ref() == Some(&fp) || (self.asked.is_none() && fp.0.is_empty()) {
            return;
        }
        // The journal line of the set-aside is the only word of it: nothing is damaged.
        if std::mem::take(&mut self.found) {
            self.set_aside_not_carried(&[]);
        }
        let data = Saving::RigLogs(fp.0.clone());
        if self.writer.send(Job::Save { data, logs }) {
            self.asked = Some(fp);
        }
    }

    /// A rig meter's log ended ([`Job::Ended`]).
    pub(crate) fn log_ended(&self, log: LogSpec, next: Option<LogSpec>) {
        self.writer.log_ended(log, next);
    }

    /// Shutdown: the queued writes and the logs' last rows reach the disk.
    pub(crate) fn finish(&mut self) {
        self.writer.finish();
    }
}
