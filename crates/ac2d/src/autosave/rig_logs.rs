//! The rig SPL meters' logs on disk: a session directory of their own, kept by a second
//! write thread exactly as the autosave keeps the session's meters' logs
//! ([`SplFiles`](super::spl_files::SplFiles) appends, the manifest names the files).
//!
//! It lives apart from the autosave because the autosave belongs to the working session:
//! a load replaces it, `--no-restore` and a damaged manifest move the whole directory
//! aside. A meter that watches a noise limit for the rig must keep its log through all of
//! that, and a restarted daemon must carry on from it, so its Leq windows (computed from
//! the log) come back where they were.
//!
//! Its manifest holds the rig meters only to name their log files; their configuration is
//! the rig settings' (`rig.json`). Every start writes it, and a change of the meters or
//! their logs. Writes are not reported back: the write thread keeps the manifest itself
//! ([`kept`](super::kept)), retrying a failed write and writing again when a log file
//! appears that it does not name, as a band log's file does with its first band row. A
//! meter that may log unattended for months has no later change to name either.

use std::path::{Path, PathBuf};

use ac2_proto::model::StateFile;
use ac2_traces::session::{self, Session as SessionData};

use super::{Fingerprint, Job, LogSpec, Writer};

/// What a start does without the directory's logs.
const STARTED: &str = "the rig meters' logs and Leq windows start anew";

/// What a run does with the directory left in place and not written.
const HELD: &str = "the rig meters meter without a log, their Leq windows not kept across a \
                    restart, until the folder is moved away and ac2d restarted";

/// The rig meters' log directory and its write thread.
pub(crate) struct RigLogs {
    dir: PathBuf,
    writer: Writer,
    /// What the last write asked held.
    asked: Option<Fingerprint>,
}

impl RigLogs {
    /// Starts the write thread for `dir`.
    pub(crate) fn spawn(dir: PathBuf) -> std::io::Result<Self> {
        let writer = Writer::spawn_named(dir.clone(), None, "ac2d-rig-logs")?;
        Ok(Self {
            dir,
            writer,
            asked: None,
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the directory holds, read at start (a damaged one is set aside, never
    /// deleted, as is a damaged log file), and what was damaged.
    pub(crate) fn read(&self) -> super::Read {
        // The meters come from the rig settings: a directory of another version costs only
        // their history.
        super::restore_as(&self.dir, StateFile::RigLogs, STARTED, HELD)
    }

    /// Whether the directory holds a manifest this build would not read as its own (of
    /// another format version, or unreadable): a start without rig meters reads nothing
    /// there, but a meter made later would write over it. The previous manifest speaks
    /// when the current one is gone, as it does for a read.
    pub(crate) fn not_this_builds(&self) -> bool {
        let readable = |name| {
            session::peek_named(&self.dir, name).is_some_and(|p| p.version == session::VERSION)
        };
        if self.dir.join(session::MANIFEST).exists() {
            !readable(session::MANIFEST)
        } else if self.dir.join(session::PREV_MANIFEST).exists() {
            !readable(session::PREV_MANIFEST)
        } else {
            false
        }
    }

    /// At the start, before [`restored`](Self::restored): sets aside the files in `spl/`
    /// that none of `specs` carries on. Returns each one and where it went.
    pub(crate) fn set_aside_not_carried(&self, specs: &[LogSpec]) -> Vec<(String, PathBuf)> {
        super::set_aside_not_carried(&self.dir, specs)
    }

    /// The logs `logs` carry on in their files. Claims nothing about the manifest: what was
    /// read may name fewer meters, other settings or no file at all, so the first
    /// [`changed`](Self::changed) after it writes the manifest of the meters now logging.
    pub(crate) fn restored(&mut self, logs: Vec<LogSpec>) {
        self.writer.send(Job::Logs(logs));
    }

    /// Writes the manifest when what it names changed since the last write asked.
    pub(crate) fn changed(&mut self, data: SessionData, fp: Fingerprint, logs: Vec<LogSpec>) {
        // A rig that never had a meter gets no directory.
        if self.asked.as_ref() == Some(&fp) || (self.asked.is_none() && fp.0.is_empty()) {
            return;
        }
        if self.writer.send(Job::Save { data, logs }) {
            self.asked = Some(fp);
        }
    }

    /// Shutdown: the queued writes and the logs' last rows reach the disk.
    pub(crate) fn finish(&mut self) {
        self.writer.finish();
    }
}
