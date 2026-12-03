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

/// Per folder: each file (relative) and the tag its set-aside name takes.
static UNMOVED: Mutex<BTreeMap<PathBuf, BTreeSet<(String, String)>>> = Mutex::new(BTreeMap::new());

fn with<T>(f: impl FnOnce(&mut BTreeMap<PathBuf, BTreeSet<(String, String)>>) -> T) -> T {
    f(&mut UNMOVED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A run starts on `dir`: nothing found there yet.
pub(crate) fn clear(dir: &Path) {
    with(|m| m.remove(dir));
}

/// `rel` of `dir` could not be set aside as `<rel>.<tag>-<time>`.
pub(crate) fn note(dir: &Path, rel: &str, tag: &str) {
    with(|m| {
        m.entry(dir.to_owned())
            .or_default()
            .insert((rel.to_owned(), tag.to_owned()))
    });
}

/// Before a write of `dir`: sets aside in place what can be now, and returns the files
/// the write must keep. A damaged manifest still in place is an error: the write would
/// rename it over the previous one, which a restore read.
pub(crate) fn keep(dir: &Path) -> Result<Vec<String>, SessionError> {
    let pending = with(|m| m.get(dir).cloned().unwrap_or_default());
    let mut left = BTreeSet::new();
    for (rel, tag) in pending {
        let p = dir.join(&rel);
        if !p.exists() {
            continue;
        }
        match ac2_paths::set_aside_as(&p, &tag) {
            Ok(to) => tracing::warn!("{} set aside as {} at last", p.display(), to.display()),
            Err(_) => {
                left.insert((rel, tag));
            }
        }
    }
    let manifest = left.iter().any(|(r, _)| r == MANIFEST);
    let keep = left.iter().map(|(r, _)| r.clone()).collect();
    with(|m| m.insert(dir.to_owned(), left));
    if manifest {
        return Err(SessionError::Io {
            path: dir.join(MANIFEST),
            msg: "the damaged manifest cannot be set aside yet; not written over".into(),
        });
    }
    Ok(keep)
}
