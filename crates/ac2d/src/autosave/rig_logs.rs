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
use ac2_traces::session::{SavedSplLogFile, Session as SessionData};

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

/// The rig manifest as its write thread keeps it, from the last write asked.
pub(super) struct Kept {
    data: SessionData,
    /// The log files the manifest on disk names; `None` while its write is failing.
    named: Option<Vec<SavedSplLogFile>>,
    /// When a failed write is tried again.
    retry_at: Instant,
}

/// What a write of the kept manifest said: a failure once, until a write succeeds again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Said {
    Failing,
    WrittenAgain,
}

impl Kept {
    /// The write of `data` asked (`written`: the files it named, or why it failed), after
    /// `before`.
    pub(super) fn after(
        before: Option<&Self>,
        data: SessionData,
        written: Result<Vec<SavedSplLogFile>, String>,
        dir: &Path,
        now: Instant,
    ) -> (Self, Option<Said>) {
        let said = say(before.is_some_and(|k| k.named.is_none()), &written, dir);
        let k = Self {
            data,
            named: written.ok(),
            retry_at: now + RETRY,
        };
        (k, said)
    }

    /// When [`follow`](Self::follow) is due without a job: a failed write's retry.
    pub(super) fn due(&self) -> Option<Instant> {
        self.named.is_none().then_some(self.retry_at)
    }

    /// Writes the manifest again when the log files differ from those it names (a file
    /// started since), or a failed write is due again. Returns what it said.
    pub(super) fn follow(&mut self, dir: &Path, files: &SplFiles, now: Instant) -> Option<Said> {
        let linked = files.linked(&self.data.measurements);
        let stale = match &self.named {
            Some(n) => *n != linked,
            None => now >= self.retry_at,
        };
        if !stale {
            return None;
        }
        self.data.saved_at = WallNs(crate::util::wall_ns());
        let written = super::write(dir, &self.data, &linked)
            .map(|()| linked)
            .map_err(|e| e.to_string());
        let said = say(self.named.is_none(), &written, dir);
        self.named = written.ok();
        self.retry_at = now + RETRY;
        said
    }
}

/// A failure is said when the manifest was being written, a success when it was failing:
/// a full disk that lasts a week is two lines in the journal, not one per retry.
fn say<T>(was_failing: bool, written: &Result<T, String>, dir: &Path) -> Option<Said> {
    match written {
        Ok(_) if was_failing => {
            tracing::info!("{} is written again", dir.display());
            Some(Said::WrittenAgain)
        }
        Err(e) if !was_failing => {
            tracing::warn!("{} failed: {e}; tried again every {RETRY:?}", dir.display());
            Some(Said::Failing)
        }
        _ => None,
    }
}
