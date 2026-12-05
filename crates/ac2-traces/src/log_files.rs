//! What a session's manifest and the rig logs' manifest ([`crate::rig_logs`]) share: the SPL
//! logs they name are read the same way, and either manifest is put in place over the
//! files it names the same way.

use std::fs;
use std::path::{Component, Path};

use ac2_proto::spl_log::{self, SplLogInfo};

use crate::band_log;
use crate::session::{
    BandLogOnDisk, Dropped, DroppedKind, SavedSplLog, SavedSplLogFile, SessionError, SplLogOnDisk,
    sync_dir, write_atomic,
};

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> SessionError + '_ {
    move |e| SessionError::Io {
        path: path.to_owned(),
        msg: e.to_string(),
    }
}

/// `Err` passes up, or (lenient) is recorded under `file` and gives `None`.
pub(crate) fn keep<T>(
    r: Result<T, SessionError>,
    kind: DroppedKind,
    file: &str,
    dropped: &mut Option<&mut Vec<Dropped>>,
) -> Result<Option<T>, SessionError> {
    match (r, dropped) {
        (Ok(v), _) => Ok(Some(v)),
        (Err(e), Some(d)) => {
            d.push(Dropped {
                kind,
                file: file.to_owned(),
                reason: e.to_string(),
                cause: match e {
                    SessionError::LogVersion { found, reads, .. } => {
                        ac2_proto::model::SetAsideCause::OtherVersion { found, reads }
                    }
                    _ => ac2_proto::model::SetAsideCause::Damaged,
                },
                unread: Vec::new(),
            });
            Ok(None)
        }
        (Err(e), None) => Err(e),
    }
}

/// A log that did not read: of another version, or damaged.
fn log_error(path: &Path, what: &'static str, e: spl_log::SplLogError) -> SessionError {
    match e {
        spl_log::SplLogError::Version { found, reads } => SessionError::LogVersion {
            path: path.to_owned(),
            what,
            found,
            reads,
        },
        e => SessionError::Corrupt {
            path: path.to_owned(),
            msg: e.to_string(),
        },
    }
}

/// Whether `rel` stays inside the folder it is relative to. A path with a root and no drive
/// (`/x` on Windows) is not absolute there, yet joined to a folder it replaces the folder's
/// path, so every component has to be a plain name.
pub(crate) fn inside(rel: &str) -> bool {
    !rel.contains("..")
        && !rel.starts_with(['/', '\\'])
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Checks the log entries of the manifest `manifest` (of a folder called `folder` in the
/// error): every file inside the folder, one log per meter. A manifest failing this is
/// damaged as a whole, as it may name any file.
pub(crate) fn check_named(
    manifest: &Path,
    folder: &str,
    logs: &[SavedSplLogFile],
) -> Result<(), SessionError> {
    let corrupt = |msg: String| SessionError::Corrupt {
        path: manifest.to_owned(),
        msg,
    };
    for l in logs {
        if !inside(&l.file) {
            return Err(corrupt(format!(
                "SPL log file {:?} is outside the {folder}",
                l.file
            )));
        }
        if let Some(bf) = l.bands.as_deref().filter(|b| !inside(b)) {
            return Err(corrupt(format!(
                "band log file {bf:?} is outside the {folder}"
            )));
        }
        if logs.iter().filter(|o| o.meas == l.meas).count() > 1 {
            return Err(corrupt(format!("measurement {} has two SPL logs", l.meas)));
        }
    }
    Ok(())
}

/// Reads the SPL log `l` of `dir` (checked by [`check_named`]), with its band log and
/// high-water mark. The info is the file header's; the meter's name and input are the
/// caller's to set from the meter. `None` (lenient) when the log did not read: recorded in
/// `dropped` with the files that belong with it.
pub(crate) fn read_log(
    dir: &Path,
    l: &SavedSplLogFile,
    dropped: &mut Option<&mut Vec<Dropped>>,
) -> Result<Option<(SavedSplLog, SplLogOnDisk)>, SessionError> {
    let f = &l.file;
    let p = dir.join(f);
    let read = fs::read(&p)
        .map_err(io(&p))
        .and_then(|bytes| spl_log::import_csv(&bytes).map_err(|e| log_error(&p, "SPL log", e)));
    // A meter whose log is lost keeps running with an empty one, which the daemon
    // writes to a new file.
    let Some(read) = keep(read, DroppedKind::SplLog, f, dropped)? else {
        if let Some(d) = dropped.as_deref_mut().and_then(|d| d.last_mut()) {
            d.unread = l
                .bands
                .iter()
                .cloned()
                .chain([crate::log_mark::rel_of(f)])
                .filter(|r| dir.join(r).is_file())
                .collect();
        }
        return Ok(None);
    };
    let (bands, bands_on_disk) = match &l.bands {
        None => (Vec::new(), None),
        Some(bf) => {
            let bp = dir.join(bf);
            let read = fs::read(&bp).map_err(io(&bp)).and_then(|bytes| {
                band_log::import_csv(&bytes).map_err(|e| log_error(&bp, "band log", e))
            });
            match keep(read, DroppedKind::BandLog, bf, dropped)? {
                Some(read) => {
                    let on = BandLogOnDisk {
                        file: bf.clone(),
                        rows: read.rows.len() as u64,
                        complete_len: read.complete_len as u64,
                    };
                    (read.rows, Some(on))
                }
                None => (Vec::new(), None),
            }
        }
    };
    let (mark, mark_fault) = match crate::log_mark::read(&crate::log_mark::path_of(&p)) {
        crate::log_mark::MarkRead::Read(m) => (Some(m), None),
        crate::log_mark::MarkRead::Missing => (None, Some("no high-water mark".to_owned())),
        crate::log_mark::MarkRead::Unreadable(e) => {
            (None, Some(format!("high-water mark unreadable: {e}")))
        }
    };
    let on_disk = SplLogOnDisk {
        meas: l.meas,
        file: f.clone(),
        rows: read.rows.len() as u64,
        complete_len: read.complete_len as u64,
        bands: bands_on_disk,
        mark_fault,
    };
    let log = SavedSplLog {
        info: SplLogInfo {
            meas: l.meas,
            mic: None,
            ..read.info
        },
        rows: read.rows,
        bands,
        mark,
    };
    Ok(Some((log, on_disk)))
}

/// The files the log entries `logs` name: each log, its high-water mark, its band log.
pub(crate) fn files_of(logs: &[SavedSplLogFile]) -> impl Iterator<Item = String> + '_ {
    logs.iter().flat_map(|l| {
        [
            Some(l.file.clone()),
            Some(crate::log_mark::rel_of(&l.file)),
            l.bands.clone(),
        ]
        .into_iter()
        .flatten()
    })
}

/// The manifest a [`put_in_place`] replaces.
pub(crate) enum Replaced<'a> {
    /// It goes, and its files with it.
    Gone,
    /// It becomes the previous manifest `name`, whose files (`files_of` it) stay; `None`
    /// when it does not read, and then no file is removed.
    Kept {
        name: &'a str,
        files_of: &'a dyn Fn(&Path) -> Option<Vec<String>>,
    },
}

/// Puts the manifest `json` in place as `name` in `dir`, then removes from the `subs`
/// folders the files neither `keep` nor a kept previous manifest names (none when the kept
/// previous manifest does not read: what it names is not known). A file set aside in
/// place (one that could not be moved out) is the operator's, as everything set aside is,
/// and stays.
pub(crate) fn put_in_place(
    dir: &Path,
    name: &str,
    json: &[u8],
    mut keep: Vec<String>,
    replaced: &Replaced<'_>,
    subs: &[&str],
) -> Result<(), SessionError> {
    let cur = dir.join(name);
    let mut sweep = true;
    if let Replaced::Kept {
        name: prev_name,
        files_of,
    } = replaced
    {
        let prev = dir.join(prev_name);
        // A rename, not a copy: the previous manifest is not written again. Should the
        // write below not complete, the previous one is what a restore finds.
        if cur.is_file() {
            fs::rename(&cur, &prev).map_err(io(&prev))?;
        }
        match files_of(dir) {
            Some(f) => keep.extend(f),
            None => sweep = false,
        }
    }
    write_atomic(&cur, json)?;
    for sub in subs.iter().filter(|_| sweep) {
        let d = dir.join(sub);
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = format!("{sub}/{name}");
                if !keep.contains(&rel) && !ac2_paths::is_set_aside(&name) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    // Persists the manifest rename on Unix; directories cannot be opened on Windows.
    let _ = sync_dir(dir);
    Ok(())
}
