//! The manifest a write thread keeps naming its log files.
//!
//! A log file appears without any change of the state the manifest is written from: a
//! band log's file with its first band row, which may come long after the write that
//! started the meter (or never before a shutdown, then at the shutdown's last append).
//! Unnamed in the manifest, the next start sets it aside and the meter begins a new one:
//! one more file per start, and the history never carried on. So each write thread keeps
//! the manifest it last put on disk and, after every job and tick and at shutdown, writes it
//! again when the files it names are not the logs' files any more. That rewrite is the manifest
//! alone
//! ([`session::rewrite_autosave`]): no trace is exported again, nothing else is written.

use std::path::Path;
use std::time::Instant;

use ac2_proto::units::WallNs;
use ac2_traces::session::{self, Manifest, SavedMeasurement, Session as SessionData};

use super::RETRY;
use super::spl_files::SplFiles;

/// What the manifest on disk is to hold.
enum Want {
    /// A write's data, not yet written whole (its write failed).
    Data(SessionData),
    /// The manifest on disk.
    Manifest(Manifest),
}

impl Want {
    fn measurements(&self) -> &[SavedMeasurement] {
        match self {
            Self::Data(d) => &d.measurements,
            Self::Manifest(m) => &m.measurements,
        }
    }
}

/// A write thread's manifest, from the last write asked.
pub(super) struct Kept {
    want: Want,
    /// Whether the manifest on disk is `want` (`false` while its write is failing).
    written: bool,
    /// Whether this thread tries a failed write of a job's data again itself. The rig
    /// logs' thread does, as nobody else writes its manifest; the autosave's control thread
    /// asks again with the state as it is then. A failed rewrite of the manifest alone is
    /// this thread's own and always tried again: nobody else knows of it.
    retries: bool,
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
    /// The manifest on disk, read at start: what the session restored is what it holds.
    pub(super) fn on_disk(m: Manifest, retries: bool, now: Instant) -> Self {
        Self {
            want: Want::Manifest(m),
            written: true,
            retries,
            retry_at: now + RETRY,
        }
    }

    /// The write of `data` asked (`written`: the manifest written, or why it failed), after
    /// `before`.
    pub(super) fn after(
        before: Option<&Self>,
        data: SessionData,
        written: Result<Manifest, String>,
        dir: &Path,
        retries: bool,
        now: Instant,
    ) -> (Self, Option<Said>) {
        let said = say(before.is_some_and(|k| !k.written), &written, dir);
        let (want, written) = match written {
            Ok(m) => (Want::Manifest(m), true),
            Err(_) => (Want::Data(data), false),
        };
        let k = Self {
            want,
            written,
            retries,
            retry_at: now + RETRY,
        };
        (k, said)
    }

    /// When [`follow`](Self::follow) is due without a job: a failed write's retry.
    pub(super) fn due(&self) -> Option<Instant> {
        (!self.written && self.retried()).then_some(self.retry_at)
    }

    fn retried(&self) -> bool {
        self.retries || matches!(self.want, Want::Manifest(_))
    }

    /// Writes the manifest again when the log files differ from those it names (a file
    /// started since), or a failed write is due again. Returns what it said.
    pub(super) fn follow(&mut self, dir: &Path, files: &SplFiles, now: Instant) -> Option<Said> {
        let linked = files.linked(self.want.measurements());
        let stale = match (&self.want, self.written) {
            (Want::Manifest(m), true) => m.spl_logs != linked,
            _ => self.retried() && now >= self.retry_at,
        };
        if !stale {
            return None;
        }
        let at = WallNs(crate::util::wall_ns());
        let written = match &mut self.want {
            Want::Data(d) => {
                d.saved_at = at;
                super::write(dir, d, &linked)
            }
            Want::Manifest(m) => {
                m.saved_at = at;
                m.spl_logs = linked;
                super::unmoved::keep(dir)
                    .and_then(|keep| session::rewrite_autosave(dir, m, &keep))
                    .map(|()| m.clone())
            }
        }
        .map_err(|e| e.to_string());
        let said = say(!self.written, &written, dir);
        self.written = written.is_ok();
        if let Ok(m) = written {
            self.want = Want::Manifest(m);
        }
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
