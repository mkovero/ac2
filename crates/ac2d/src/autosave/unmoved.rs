//! The files of a session folder that could be neither moved out nor renamed aside where
//! they lie (the folder refused changes). Nothing names them, so a write's sweep would
//! delete them once the folder accepts changes: each write first tries the rename again,
//! and keeps whatever still fails. Kept per folder for the run: the start (which reads the
//! folder) and the write thread (which ends logs) both find such files, and one daemon
//! owns a folder at a time.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ac2_traces::session::SessionError;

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

/// Whether [`Lists::late`] may hold anything: the control loop asks on every pass.
static ANY_LATE: AtomicBool = AtomicBool::new(false);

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
        // Only a file not there at all is gone; one that cannot be looked at now stays.
        match super::present(&p) {
            Ok(false) => {
                done.push(((rel.clone(), tag.clone()), None));
                continue;
            }
            Ok(true) => {}
            Err(_) => continue,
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
            if let Some(m) = moved {
                l.late.push(m);
                ANY_LATE.store(true, Ordering::Release);
            }
        }
        list.iter().map(|(r, _)| r.clone()).collect()
    })
}

/// Before a write of `dir`, whose manifests are `manifest` and `prev`: sets aside in place
/// what can be now, and returns the files the write must keep. Either manifest still in
/// place is an error, as the write renames the one over the other: a damaged current one
/// over the previous one, which a restore read; or over a previous one of another version
/// whose original is not kept yet.
pub(crate) fn keep(
    dir: &Path,
    (manifest, prev): (&str, &str),
) -> Result<Vec<String>, SessionError> {
    let left = retry(dir);
    if left.contains(manifest) {
        return Err(SessionError::Io {
            path: dir.join(manifest),
            msg: "the damaged manifest cannot be set aside yet; not written over".into(),
        });
    }
    if left.contains(prev) {
        return Err(SessionError::Io {
            path: dir.join(prev),
            msg: "the previous manifest, of another version, cannot be kept beside it yet; \
                  not written over"
                .into(),
        });
    }
    Ok(left.into_iter().collect())
}

/// Whether `rel` of `dir` is still in place after another try to set it aside: nothing
/// may be written under its name.
pub(crate) fn in_place(dir: &Path, rel: &str) -> bool {
    retry(dir).contains(rel)
}

/// Whether a retry may have set anything aside since [`take_late`] was last asked.
pub(crate) fn any_late() -> bool {
    ANY_LATE.load(Ordering::Acquire)
}

/// The files of the folders `dirs` set aside by a retry since last asked, and where each
/// went.
pub(crate) fn take_late(dirs: &[&Path]) -> Vec<(PathBuf, PathBuf)> {
    with(|l| {
        ANY_LATE.store(false, Ordering::Release);
        let (mine, rest) = std::mem::take(&mut l.late)
            .into_iter()
            .partition(|(p, _)| dirs.iter().any(|d| p.starts_with(d)));
        l.late = rest;
        if !l.late.is_empty() {
            ANY_LATE.store(true, Ordering::Release);
        }
        mine
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A noted file whose folder cannot be searched for a moment is not taken for gone:
    /// it stays on the list, kept from the write's sweep.
    #[test]
    fn a_file_that_cannot_be_looked_at_stays_noted() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("autosave");
        let sub = dir.join("spl");
        std::fs::create_dir_all(&sub).expect("dir");
        std::fs::write(sub.join("a.csv"), b"x").expect("file");
        note(&dir, "spl/a.csv", "v1");
        let locked = Locked::new(&sub);
        if std::fs::metadata(sub.join("a.csv")).is_ok() {
            drop(locked);
            assert!(
                std::env::var_os("CI").is_none(),
                "mode 000 had no effect under CI"
            );
            return;
        }
        let kept = keep(&dir, ("session.json", "session.prev.json"));
        drop(locked);
        assert_eq!(kept.expect("keep"), ["spl/a.csv"]);
        // Searchable again: set aside, and off the list.
        assert_eq!(
            keep(&dir, ("session.json", "session.prev.json")).expect("keep"),
            Vec::<String>::new()
        );
        assert!(!sub.join("a.csv").exists());
        let late = take_late(&[&dir]);
        assert_eq!(late.len(), 1, "{late:?}");
        assert_eq!(std::fs::read(&late[0].1).expect("set aside"), b"x");
    }

    /// `dir` at mode 000 while held; searchable again when dropped, a failed assertion
    /// included.
    struct Locked<'a>(&'a Path);

    impl<'a> Locked<'a> {
        fn new(dir: &'a Path) -> Self {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).expect("mode");
            Self(dir)
        }
    }

    impl Drop for Locked<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    /// A noted file deleted meanwhile leaves the list.
    #[test]
    fn a_file_not_there_leaves_the_list() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("autosave");
        std::fs::create_dir_all(&dir).expect("dir");
        note(&dir, "working.json", "damaged");
        assert!(!in_place(&dir, "working.json"));
        assert!(take_late(&[&dir]).is_empty());
    }
}
