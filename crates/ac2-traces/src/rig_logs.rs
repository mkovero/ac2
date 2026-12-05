//! The rig meters' log folder: which file is which rig meter's log.
//!
//! ```text
//! <dir>/logs.json                    manifest (format, version, one entry per meter's log)
//! <dir>/logs.prev.json               the manifest before it
//! <dir>/spl/<name>.csv               a rig SPL meter's per-second log ([`ac2_proto::spl_log`])
//! <dir>/spl/<name>.bands.csv         its band meter's per-second log ([`crate::band_log`])
//! <dir>/spl/<name>.csv.mark          the SPL log's high-water mark ([`crate::log_mark`])
//! ```
//!
//! The manifest names files and nothing else. The meters, their settings and layouts are
//! the rig settings', and what a log's columns mean is the log file's own (its header and
//! format version), so neither a session format change nor a log format change touches
//! this one: its version changes only when its own shape does (another per-meter file
//! kind, another naming of the files, another identity of a meter).
//!
//! A write puts the manifest in place exactly as the autosave's ([`crate::session`]): the
//! current one becomes the previous one, the new one is renamed into place, and only then
//! are the files neither names removed. A cut at any point leaves a manifest that names
//! every log, and a damaged current one falls back to the previous one.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use ac2_proto::units::MeasId;

use crate::log_files::{self, Replaced};
use crate::session::{Dropped, SPL_DIR, SavedSplLog, SavedSplLogFile, SessionError, SplLogOnDisk};

/// `format` of the manifest.
pub const FORMAT: &str = "ac2-rig-logs";
/// The one manifest version this build reads and writes.
pub const VERSION: u32 = 1;
/// Manifest file name.
pub const MANIFEST: &str = "logs.json";
/// The previous manifest, beside [`MANIFEST`].
pub const PREV_MANIFEST: &str = "logs.prev.json";

/// The manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Always [`FORMAT`].
    pub format: String,
    /// Always [`VERSION`].
    pub version: u32,
    /// Each rig meter's log files, by the meter's id.
    pub logs: Vec<LogFiles>,
}

/// One rig meter's log files. A type of its own, not the session manifest's entry: a field
/// added to that one for sessions would otherwise change this file's shape under the same
/// [`VERSION`], and a host reading it would set every rig meter's log aside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogFiles {
    /// The rig SPL meter.
    pub meas: MeasId,
    /// Its SPL log, relative to the folder.
    pub file: String,
    /// Its band log beside it, if one is kept.
    pub bands: Option<String>,
}

impl From<&SavedSplLogFile> for LogFiles {
    fn from(l: &SavedSplLogFile) -> Self {
        Self {
            meas: l.meas,
            file: l.file.clone(),
            bands: l.bands.clone(),
        }
    }
}

impl From<&LogFiles> for SavedSplLogFile {
    fn from(l: &LogFiles) -> Self {
        Self {
            meas: l.meas,
            file: l.file.clone(),
            bands: l.bands.clone(),
        }
    }
}

impl Manifest {
    /// A manifest of this version naming `logs`.
    #[must_use]
    pub fn new(logs: Vec<LogFiles>) -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            logs,
        }
    }

    /// A manifest of this version naming the log files `logs` (as the daemon keeps them).
    #[must_use]
    pub fn naming(logs: &[SavedSplLogFile]) -> Self {
        Self::new(logs.iter().map(LogFiles::from).collect())
    }

    /// The log files it names, as the daemon keeps them.
    #[must_use]
    pub fn files(&self) -> Vec<SavedSplLogFile> {
        self.logs.iter().map(SavedSplLogFile::from).collect()
    }
}

/// Rig log folder failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RigLogsError {
    /// No manifest of that name.
    #[error("{0}: no rig logs manifest")]
    NotFound(PathBuf),
    /// The manifest is of another format.
    #[error("{0} is not an ac2 rig logs manifest")]
    NotRigLogs(PathBuf),
    /// Another version of this format.
    #[error("{path}: rig logs format version {found}; this build reads version {VERSION} only")]
    Version {
        /// The manifest.
        path: PathBuf,
        /// Version in the manifest; one beyond `u32` reads as `u32::MAX`.
        found: u32,
    },
    /// Present but unreadable.
    #[error("{path}: damaged rig logs manifest: {msg}")]
    Corrupt {
        /// Path.
        path: PathBuf,
        /// What is wrong.
        msg: String,
    },
    /// File system error.
    #[error("{path}: {msg}")]
    Io {
        /// Path.
        path: PathBuf,
        /// Error.
        msg: String,
    },
}

/// What the shared log reading and putting in place ([`crate::log_files`]) report, in the rig
/// logs' terms. A log of another version or a session name never reaches here (the logs are
/// read leniently, and the folder has no name to check); they read as the damage they
/// would be.
impl From<SessionError> for RigLogsError {
    fn from(e: SessionError) -> Self {
        let msg = e.to_string();
        match e {
            SessionError::NotFound(path) => Self::NotFound(path),
            SessionError::NotASession(path) => Self::NotRigLogs(path),
            SessionError::Io { path, msg } => Self::Io { path, msg },
            SessionError::Corrupt { path, msg } => Self::Corrupt { path, msg },
            SessionError::Version { path, .. }
            | SessionError::LogVersion { path, .. }
            | SessionError::Unkept { path, .. } => Self::Corrupt { path, msg },
            SessionError::BadName(name) => Self::Corrupt {
                path: PathBuf::from(name),
                msg,
            },
        }
    }
}

/// Reads the manifest `name` ([`MANIFEST`] or [`PREV_MANIFEST`]) of `dir`, checking format
/// and version first, and the entries: every file inside the folder, one log per meter.
pub fn read_manifest_named(dir: &Path, name: &str) -> Result<Manifest, RigLogsError> {
    let p = dir.join(name);
    let bytes = match fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(RigLogsError::NotFound(p));
        }
        Err(e) => {
            return Err(RigLogsError::Io {
                path: p,
                msg: e.to_string(),
            });
        }
    };
    let corrupt = |msg: String| RigLogsError::Corrupt {
        path: p.clone(),
        msg,
    };
    // Format and version are read loosely first, so another version gets "version N"
    // rather than a field-by-field decode error.
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    if v.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
        return Err(RigLogsError::NotRigLogs(p));
    }
    let found = v
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| corrupt("no version".into()))?;
    if found != u64::from(VERSION) {
        return Err(RigLogsError::Version {
            path: p,
            found: u32::try_from(found).unwrap_or(u32::MAX),
        });
    }
    let m: Manifest = serde_json::from_value(v).map_err(|e| corrupt(e.to_string()))?;
    log_files::check_named(&p, "rig logs folder", &m.files())?;
    Ok(m)
}

/// Reads the current manifest of `dir`.
pub fn read_manifest(dir: &Path) -> Result<Manifest, RigLogsError> {
    read_manifest_named(dir, MANIFEST)
}

/// What [`load_lenient`] read: the logs, where each was read from, and those that did not
/// read.
pub type Loaded = (Vec<SavedSplLog>, Vec<SplLogOnDisk>, Vec<Dropped>);

/// The logs the manifest `name` of `dir` names, read, with where each was read from. One
/// that cannot be read costs only itself (left out, in the returned [`Dropped`]); the
/// manifest itself must read. Each log's info is its file header's: the meter's name and
/// input are the rig settings' to set.
pub fn load_lenient(dir: &Path, name: &str) -> Result<Loaded, RigLogsError> {
    let m = read_manifest_named(dir, name)?;
    let mut dropped = Vec::new();
    let mut logs = Vec::with_capacity(m.logs.len());
    let mut on_disk = Vec::with_capacity(m.logs.len());
    for l in &m.files() {
        if let Some((log, at)) = log_files::read_log(dir, l, &mut Some(&mut dropped))? {
            logs.push(log);
            on_disk.push(at);
        }
    }
    Ok((logs, on_disk, dropped))
}

/// Writes `m` as the manifest of `dir` (made if missing), every log file it names being in
/// place already (the caller appends to them): the current manifest becomes the previous
/// one, and the files in `spl/` that neither names are removed, but those `keep` names and
/// those set aside in place.
pub fn write(dir: &Path, m: &Manifest, keep: &[String]) -> Result<(), RigLogsError> {
    let spl = dir.join(SPL_DIR);
    fs::create_dir_all(&spl).map_err(|e| RigLogsError::Io {
        path: spl.clone(),
        msg: e.to_string(),
    })?;
    let json = serde_json::to_vec_pretty(m).map_err(|e| RigLogsError::Corrupt {
        path: dir.join(MANIFEST),
        msg: e.to_string(),
    })?;
    let mut named: Vec<String> = log_files::files_of(&m.files()).collect();
    named.extend(keep.iter().cloned());
    // A previous manifest that does not read leaves its files in doubt: none is removed.
    let prev_files = |dir: &Path| {
        if !dir.join(PREV_MANIFEST).exists() {
            return Some(Vec::new());
        }
        read_manifest_named(dir, PREV_MANIFEST)
            .ok()
            .map(|pm| log_files::files_of(&pm.files()).collect())
    };
    let replaced = Replaced::Kept {
        name: PREV_MANIFEST,
        files_of: &prev_files,
    };
    log_files::put_in_place(dir, MANIFEST, &json, named, &replaced, &[SPL_DIR])?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
