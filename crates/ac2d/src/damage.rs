//! State files found damaged at start. A standalone meter is power-cut every night: any file
//! may come back torn, zero-length or garbage, and the daemon must start and meter anyway.
//! A damaged file is kept (never deleted) and its backup copy read instead where one is
//! kept, logged as an error and listed in the rig entity (`Rig::damaged_files`) for clients.
//! The rig settings and the calibration store keep it by copy ([`keep_copy`],
//! `<name>.damaged-<time>`) and only then replace the file atomically with what was
//! recovered: renaming it away first would leave a moment with no file at all, and a power
//! cut then starts the next run without what the backup copy holds. Other files are set
//! aside by renaming.

use std::io;
use std::path::{Path, PathBuf};

use ac2_proto::model::{DamagedFile, StateFile};
use ac2_proto::units::WallNs;

/// One damaged file and what was done about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Damage {
    pub(crate) kind: StateFile,
    pub(crate) path: PathBuf,
    pub(crate) set_aside_as: Option<PathBuf>,
    /// What was wrong, and what the daemon did instead.
    pub(crate) reason: String,
}

impl Damage {
    /// Logs it (an error: something the operator should know about the morning after).
    pub(crate) fn log(&self) {
        match &self.set_aside_as {
            Some(to) => tracing::error!(
                "damaged {}: {} ({}); set aside as {}",
                kind_name(self.kind),
                self.path.display(),
                self.reason,
                to.display()
            ),
            None => tracing::error!(
                "damaged {}: {} ({})",
                kind_name(self.kind),
                self.path.display(),
                self.reason
            ),
        }
    }

    pub(crate) fn wire(&self, at: WallNs) -> DamagedFile {
        DamagedFile {
            kind: self.kind,
            path: self.path.display().to_string(),
            set_aside_as: self.set_aside_as.as_ref().map(|p| p.display().to_string()),
            reason: self.reason.clone(),
            at,
        }
    }
}

fn kind_name(k: StateFile) -> &'static str {
    match k {
        StateFile::Autosave => "autosave",
        StateFile::Trace => "trace file",
        StateFile::SplLog => "SPL log",
        StateFile::BandLog => "band log",
        StateFile::Working => "working state",
        StateFile::RigSettings => "rig settings",
        StateFile::RigLogs => "rig logs",
        StateFile::Calibrations => "calibration store",
        StateFile::ServerKey => "server key",
        StateFile::AuthorizedClients => "authorized clients",
        StateFile::RigId => "rig id",
        StateFile::NetworkSettings => "network setting",
        StateFile::Plan => "plan file",
    }
}

/// The backup copy kept beside a small store (`rig.json` → `rig.json.prev`): the version
/// before the last write, read when the file itself is damaged.
pub(crate) fn prev_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".prev");
    PathBuf::from(s)
}

/// Writes `bytes` to `path` atomically, the file it replaces kept as [`prev_path`] first.
pub(crate) fn write_with_prev(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Ok(old) = std::fs::read(path)
        && old != bytes
    {
        ac2_paths::write_private_atomic(&prev_path(path), &old)?;
    }
    ac2_paths::write_private_atomic(path, bytes)
}

/// `<p>.<tag>`, else [`timed_name`]: the first name no file holds.
pub(crate) fn free_name(p: &Path, tag: &str, now_s: u64) -> Option<PathBuf> {
    let name = p.file_name()?.to_string_lossy().into_owned();
    let to = p.with_file_name(format!("{name}.{tag}"));
    if to.exists() {
        timed_name(p, tag, now_s)
    } else {
        Some(to)
    }
}

/// `<p>.<tag>-<now_s>`, else that with `-2`, `-3`, …: the first name no file holds, so
/// nothing set aside or kept is ever replaced.
fn timed_name(p: &Path, tag: &str, now_s: u64) -> Option<PathBuf> {
    let name = p.file_name()?.to_string_lossy().into_owned();
    std::iter::once(format!("{name}.{tag}-{now_s}"))
        .chain((2..).map(|n| format!("{name}.{tag}-{now_s}-{n}")))
        .map(|n| p.with_file_name(n))
        .find(|to| !to.exists())
}

/// Copies `text`, the file at `path`, beside it as `<path>.<tag>` (`timed`: always with the
/// time, as a damaged file is named). A copy already there with the same bytes (from a
/// start cut short before the file was replaced) is kept as it is and named instead; no
/// existing file is ever replaced. `Err` may leave a copy behind (a failed sync after it
/// was written).
pub(crate) fn keep_copy(
    path: &Path,
    tag: &str,
    text: &[u8],
    now_s: u64,
    timed: bool,
) -> io::Result<PathBuf> {
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
        let stem = format!("{}.{tag}", name.to_string_lossy());
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        for e in std::fs::read_dir(dir)?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let ours = n == stem || n.strip_prefix(&stem).is_some_and(|r| r.starts_with('-'));
            if ours && std::fs::read(e.path()).is_ok_and(|b| b == text) {
                return Ok(e.path());
            }
        }
    }
    let to = if timed {
        timed_name(path, tag, now_s)
    } else {
        free_name(path, tag, now_s)
    }
    .ok_or_else(|| io::Error::other("no file name to keep it under"))?;
    ac2_paths::write_private_atomic(&to, text)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_keeps_the_file_it_replaces_as_the_previous_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("store.json");
        write_with_prev(&p, b"1").expect("first");
        write_with_prev(&p, b"2").expect("second");
        assert_eq!(std::fs::read(prev_path(&p)).expect("prev"), b"1");
        assert_eq!(std::fs::read(&p).expect("file"), b"2");
    }
}
