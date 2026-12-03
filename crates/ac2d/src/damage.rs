//! State files found damaged at start. A standalone meter is power-cut every night: any file
//! may come back torn, zero-length or garbage, and the daemon must start and meter anyway.
//! A damaged file is kept (never deleted) and its backup copy read instead where one is
//! kept, logged as an error and listed in the rig entity (`Rig::damaged_files`) for clients.
//! The rig settings and the calibration store keep it by copy ([`keep_copy`],
//! `<name>.damaged-<time>`) and only then replace the file atomically with what was
//! recovered: renaming it away first would leave a moment with no file at all, and a power
//! cut then starts the next run without what the backup copy holds. Other files are set
//! aside by renaming.
//!
//! A file of another format version is not damaged, but it is not read either: it is set
//! aside whole and listed the same way, as [`Cause::OtherVersion`], because a deploy that
//! starts without the measurements, the calibrations or the max level it had must be seen,
//! not found in a journal.

use std::io;
use std::path::{Path, PathBuf};

use ac2_proto::model::{DamagedFile, StateFile};
use ac2_proto::units::{Dbfs, WallNs};

/// Why a file was not read: the wire's own type, which the daemon has nothing to add to.
pub(crate) use ac2_proto::model::SetAsideCause as Cause;

/// One file not read at start and what was done about it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Damage {
    pub(crate) kind: StateFile,
    pub(crate) cause: Cause,
    pub(crate) path: PathBuf,
    pub(crate) set_aside_as: Option<PathBuf>,
    /// What was wrong (when damaged), and what the daemon did instead.
    pub(crate) reason: String,
    /// Files that belong with it and were not read because it was not (an SPL log's band
    /// log and high-water mark). A start's sweep sets them aside later
    /// ([`Damage::name_unread`]), and this entry names where.
    pub(crate) unread: Vec<PathBuf>,
    /// Rig settings from which no max level was read: the level this start began at, dBFS.
    pub(crate) start_max_level: Option<f64>,
}

impl Damage {
    /// A file of format version `found` set aside whole (`to`), `reason` saying what the
    /// daemon did instead.
    pub(crate) fn other_version(
        kind: StateFile,
        path: PathBuf,
        set_aside_as: Option<PathBuf>,
        (found, reads): (u32, u32),
        reason: String,
    ) -> Self {
        Self {
            kind,
            cause: Cause::OtherVersion { found, reads },
            path,
            set_aside_as,
            reason,
            unread: Vec::new(),
            start_max_level: None,
        }
    }

    /// Another version's file left where it was, which the run must not write over.
    pub(crate) fn holds_in_place(&self) -> bool {
        matches!(self.cause, Cause::OtherVersion { .. }) && self.set_aside_as.is_none()
    }

    /// Logs it: damage as an error (something the operator should know about the morning
    /// after), another version as a warning in its own words, as nothing is wrong with it.
    pub(crate) fn log(&self) {
        let aside = self
            .set_aside_as
            .as_ref()
            .map_or_else(String::new, |to| format!("; set aside as {}", to.display()));
        match &self.cause {
            Cause::Damaged => tracing::error!(
                "damaged {}: {} ({}){aside}",
                kind_name(self.kind),
                self.path.display(),
                self.reason,
            ),
            Cause::OtherVersion { found, reads } => tracing::warn!(
                "{} {}: written by format version {found}, this build reads {reads} ({}){aside}",
                kind_name(self.kind),
                self.path.display(),
                self.reason,
            ),
        }
    }

    /// `moved`: files a start's sweep set aside (the file, where it went). Those of them
    /// this entry did not read are named in its reason, so that the one entry says where
    /// everything that belonged with the file went.
    pub(crate) fn name_unread(&mut self, moved: &[(PathBuf, PathBuf)]) {
        let named: Vec<String> = moved
            .iter()
            .filter(|(from, _)| self.unread.contains(from))
            .map(|(from, to)| format!("{} as {}", file_name(from), shown(to)))
            .collect();
        self.unread.clear();
        if named.is_empty() {
            return;
        }
        self.reason = format!(
            "{}; not read with it, set aside: {}",
            self.reason,
            named.join(", ")
        );
        tracing::warn!(
            "{} {}: not read with it, set aside: {}",
            kind_name(self.kind),
            self.path.display(),
            named.join(", ")
        );
    }

    pub(crate) fn wire(&self, at: WallNs) -> DamagedFile {
        DamagedFile {
            kind: self.kind,
            cause: self.cause,
            path: self.path.display().to_string(),
            set_aside_as: self.set_aside_as.as_ref().map(|p| p.display().to_string()),
            reason: self.reason.clone(),
            start_max_level: self.start_max_level.map(Dbfs),
            at,
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// `<directory>/<file>`: where a file went, short enough for one line of a notice.
fn shown(p: &Path) -> String {
    match p.parent().and_then(Path::file_name) {
        Some(d) => format!("{}/{}", d.to_string_lossy(), file_name(p)),
        None => file_name(p),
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
