//! The rig SPL meters' logs on disk: a session directory of their own, kept by a second
//! write thread exactly as the autosave keeps the session's meters' logs ([`SplFiles`]
//! appends, the manifest names the files).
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
//! ([`Kept`]), retrying a failed write and writing again when a log file appears that it
//! does not name, as a band log's file does with its first band row. A meter that may log
//! unattended for months has no later change to name either.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ac2_proto::model::StateFile;
use ac2_proto::units::WallNs;
use ac2_traces::session::{SPL_DIR, SavedSplLogFile, Session as SessionData};

use super::spl_files::SplFiles;
use super::{Fingerprint, Job, LogSpec, RETRY, Restored, Writer};
use crate::damage::Damage;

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
    pub(crate) fn read(&self) -> (Option<Restored>, Vec<Damage>) {
        let (r, mut damage) = super::restore(&self.dir);
        for d in &mut damage {
            if d.kind == StateFile::Autosave {
                d.kind = StateFile::RigLogs;
            }
        }
        (r, damage)
    }

    /// Sets aside the files in the directory's `spl/` that `keep` (paths relative to the
    /// directory) does not name, and none set aside already. Returns where they went.
    pub(crate) fn set_aside_unnamed(&self, keep: &[String]) -> Vec<PathBuf> {
        let rels: Vec<String> = std::fs::read_dir(self.dir.join(SPL_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !ac2_paths::is_set_aside(n))
            .map(|n| format!("{SPL_DIR}/{n}"))
            .filter(|r| !keep.contains(r))
            .collect();
        super::set_unnamed_aside(&self.dir, &rels)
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

/// The rig manifest as its write thread keeps it, from the last write asked.
pub(super) struct Kept {
    data: SessionData,
    /// The log files the manifest on disk names; `None` while its write is failing.
    named: Option<Vec<SavedSplLogFile>>,
    /// When a failed write is tried again.
    retry_at: Instant,
}

impl Kept {
    /// The write of `data` asked, naming `named` when it succeeded.
    pub(super) fn new(
        data: SessionData,
        named: Option<Vec<SavedSplLogFile>>,
        now: Instant,
    ) -> Self {
        Self {
            data,
            named,
            retry_at: now + RETRY,
        }
    }

    /// When [`follow`](Self::follow) is due without a job: a failed write's retry.
    pub(super) fn due(&self) -> Option<Instant> {
        self.named.is_none().then_some(self.retry_at)
    }

    /// Writes the manifest again when the log files differ from those it names (a file
    /// started since), or a failed write is due again.
    pub(super) fn follow(&mut self, dir: &Path, files: &SplFiles, now: Instant) {
        let linked = files.linked(&self.data.measurements);
        let stale = match &self.named {
            Some(n) => *n != linked,
            None => now >= self.retry_at,
        };
        if !stale {
            return;
        }
        self.data.saved_at = WallNs(crate::util::wall_ns());
        match super::write(dir, &self.data, &linked) {
            Ok(()) => self.named = Some(linked),
            Err(e) => {
                tracing::warn!("{} failed: {e}; tried again in {RETRY:?}", dir.display());
                self.named = None;
                self.retry_at = now + RETRY;
            }
        }
    }
}
