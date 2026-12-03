//! The files of a session folder that could be neither moved out nor renamed aside where
//! they lie (the folder refused changes). Nothing names them, so a write's sweep would
//! delete them once the folder accepts changes: each write first tries the rename again,
//! and keeps whatever still fails. Kept per folder for the run: the start (which reads the
//! folder) and the write thread (which ends logs) both find such files, and one daemon
//! owns a folder at a time.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ac2_traces::session::{MANIFEST, SessionError};

struct Lists {
    /// Per folder: each file (relative) and the tag its set-aside name takes.
    pending: BTreeMap<PathBuf, BTreeSet<(String, String)>>,
    /// Files set aside by a retry, and where they went, for their entries to say so.
    late: Vec<(PathBuf, PathBuf)>,
}

static LISTS: Mutex<Lists> = Mutex::new(Lists {
    pending: BTreeMap::new(),
    late: Vec::new(),
});

fn with<T>(f: impl FnOnce(&mut Lists) -> T) -> T {
    f(&mut LISTS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A run starts on `dir`: nothing found there yet.
pub(crate) fn clear(dir: &Path) {
    with(|l| l.pending.remove(dir));
}

/// `rel` of `dir` could not be set aside as `<rel>.<tag>-<time>`.
pub(crate) fn note(dir: &Path, rel: &str, tag: &str) {
    with(|l| {
        l.pending
            .entry(dir.to_owned())
            .or_default()
            .insert((rel.to_owned(), tag.to_owned()))
    });
}

/// Sets aside in place what of `dir` can be now; returns the files still in place. The
/// renames run outside the lock; only what was set aside (or is gone) leaves the list, so
/// a file noted meanwhile stays on it.
fn retry(dir: &Path) -> BTreeSet<String> {
    let pending = with(|l| l.pending.get(dir).cloned().unwrap_or_default());
    let mut done = Vec::new();
    for (rel, tag) in &pending {
        let p = dir.join(rel);
        if !p.exists() {
            done.push(((rel.clone(), tag.clone()), None));
            continue;
        }
        if let Ok(to) = ac2_paths::set_aside_as(&p, tag) {
            tracing::warn!("{} set aside as {} at last", p.display(), to.display());
            done.push(((rel.clone(), tag.clone()), Some((p, to))));
        }
    }
    with(|l| {
        let list = l.pending.entry(dir.to_owned()).or_default();
        for (k, moved) in done {
            list.remove(&k);
            l.late.extend(moved);
        }
        list.iter().map(|(r, _)| r.clone()).collect()
    })
}

/// Before a write of `dir`: sets aside in place what can be now, and returns the files
/// the write must keep. A damaged manifest still in place is an error: the write would
/// rename it over the previous one, which a restore read.
pub(crate) fn keep(dir: &Path) -> Result<Vec<String>, SessionError> {
    let left = retry(dir);
    if left.contains(MANIFEST) {
        return Err(SessionError::Io {
            path: dir.join(MANIFEST),
            msg: "the damaged manifest cannot be set aside yet; not written over".into(),
        });
    }
    Ok(left.into_iter().collect())
}

/// Whether `rel` of `dir` is still in place after another try to set it aside: nothing
/// may be written under its name.
pub(crate) fn in_place(dir: &Path, rel: &str) -> bool {
    retry(dir).contains(rel)
}

/// The files of the folders `dirs` set aside by a retry since last asked, and where each
/// went.
pub(crate) fn take_late(dirs: &[&Path]) -> Vec<(PathBuf, PathBuf)> {
    with(|l| {
        let (mine, rest) = std::mem::take(&mut l.late)
            .into_iter()
            .partition(|(p, _)| dirs.iter().any(|d| p.starts_with(d)));
        l.late = rest;
        mine
    })
}
