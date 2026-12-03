//! What is at a session folder's path, and setting a path aside beside itself: a path
//! that cannot be looked at is never taken for nothing there.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ac2_traces::session::{MANIFEST, PREV_MANIFEST};

use super::{sibling, unmoved};

/// Renames `p` to `<p>.<tag>` (with the time, then a count, appended while that is
/// taken), keeping it for the operator to inspect or load by path. Returns where it went.
///
/// A link to a folder stays: the operator put the folder elsewhere (another disk), so the
/// folder it points at is set aside beside itself there and made again, empty, for the
/// link to lead to.
pub(crate) fn set_aside(p: &Path, tag: &str) -> Option<PathBuf> {
    let linked = fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())
        && fs::metadata(p).is_ok_and(|m| m.is_dir());
    if linked {
        return set_target_aside(p, tag);
    }
    let to = free_name(p, tag)?;
    match fs::rename(p, &to) {
        Ok(()) => Some(to),
        Err(e) => {
            tracing::warn!("cannot set {} aside: {e}", p.display());
            None
        }
    }
}

/// [`set_aside`] of the folder the link `link` points at.
fn set_target_aside(link: &Path, tag: &str) -> Option<PathBuf> {
    let target = match fs::canonicalize(link) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("cannot set {} aside: {e}", link.display());
            return None;
        }
    };
    let to = free_name(&target, tag)?;
    if let Err(e) = fs::rename(&target, &to) {
        tracing::warn!(
            "cannot set {} (linked from {}) aside: {e}",
            target.display(),
            link.display()
        );
        return None;
    }
    if let Err(e) = fs::create_dir(&target) {
        // The link would lead nowhere: put the folder back and hold it, as any folder
        // that cannot be set aside.
        tracing::warn!(
            "cannot make {} again for {}: {e}",
            target.display(),
            link.display()
        );
        if let Err(e) = fs::rename(&to, &target) {
            tracing::error!("{} is left at {}: {e}", target.display(), to.display());
            return Some(to);
        }
        return None;
    }
    Some(to)
}

/// The first free name of `<p>.<tag>`, `<p>.<tag>-<time>`, `<p>.<tag>-<time>-<n>`.
fn free_name(p: &Path, tag: &str) -> Option<PathBuf> {
    let mut to = sibling(p, "", &format!(".{tag}"));
    let t = crate::util::wall_ns() / 1_000_000_000;
    let mut n = 1;
    // A name that cannot be looked at (its directory hidden, or not a directory) is never
    // free; nor is any other there, so the search ends.
    loop {
        match present(&to) {
            Ok(false) => return Some(to),
            Ok(true) if n <= FREE_NAME_TRIES => {}
            Ok(true) => {
                tracing::warn!("cannot set {} aside: no free name", p.display());
                return None;
            }
            Err(e) => {
                tracing::warn!("cannot set {} aside: {e}", p.display());
                return None;
            }
        }
        to = match n {
            1 => sibling(p, "", &format!(".{tag}-{t}")),
            _ => sibling(p, "", &format!(".{tag}-{t}-{n}")),
        };
        n += 1;
    }
}

/// Whether `p` is a link to nothing.
pub(crate) fn dangling(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())
        && fs::metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// Names [`set_aside`] tries past the first before it gives up.
const FREE_NAME_TRIES: u32 = 1000;

/// Moves the autosave out of the way for a `--no-restore` start: to `<dir>.unrestored`
/// (`.unrestored-<time>` when that is taken: an older one is kept), so that the work is
/// still on disk (`session load <path>`). `Err` when `dir` is not out of the way and so not
/// this run's to write: why, for autosave off this run. A dangling link stays as it is.
pub(crate) fn skip_restore(dir: &Path) -> Result<(), String> {
    unmoved::clear(dir);
    match at(dir) {
        At::Nothing => return Ok(()),
        At::Something => {}
        At::Held(h, _) => return Err(h.autosave_reason()),
    }
    match set_aside(dir, "unrestored") {
        Some(to) => {
            tracing::info!(
                "autosave not restored (--no-restore); it is kept in {}",
                to.display()
            );
            Ok(())
        }
        None => {
            tracing::warn!(
                "autosave not restored (--no-restore) and left in place; not written this run"
            );
            Err("autosave folder not moved (--no-restore); move it, restart ac2d".into())
        }
    }
}

/// What is at a session folder's path before it is read.
pub(super) enum At {
    Nothing,
    Something,
    /// Left as it is, unread: a link to nothing (a disk not mounted yet would be cut off
    /// for good were the link moved), or a path that cannot be looked at. Why, for its
    /// entry.
    Held(Held, String),
}

pub(super) fn at(dir: &Path) -> At {
    let cannot = |e: io::Error| {
        let why = format!("cannot be looked at ({e})");
        At::Held(Held::CannotLook(e.kind()), why)
    };
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => At::Nothing,
        Err(e) => cannot(e),
        Ok(m) if m.is_symlink() => match fs::metadata(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                At::Held(Held::Dangling, "a link to nothing, left as it is".into())
            }
            Err(e) => cannot(e),
            Ok(_) => At::Something,
        },
        Ok(_) => At::Something,
    }
}

/// A session folder that is not out of the way and was not read: nothing may write into
/// it for the run, as a write keeps only the files its own manifest or the previous one
/// names, and neither names what this build could not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    /// Its manifest is of another format version.
    OtherVersion,
    /// No manifest of it could be read.
    Damaged,
    /// The path cannot be looked at (a parent hidden, or not a directory).
    CannotLook(io::ErrorKind),
    /// A link to nothing.
    Dangling,
}

impl Held {
    /// Why the autosave is off for the run, short enough for its one line.
    pub(crate) fn autosave_reason(self) -> String {
        match self {
            Self::OtherVersion => {
                "autosave folder of another format; move it away, restart ac2d".into()
            }
            Self::Damaged => "autosave folder unreadable; move it away, restart ac2d".into(),
            Self::CannotLook(k) => format!("autosave path unusable ({k}); fix it, restart ac2d"),
            Self::Dangling => "autosave path is a link to nothing; fix it, restart ac2d".into(),
        }
    }
}

/// Whether anything is at `p`: only a path that is not there at all is nothing. A
/// dangling link, or a path its directory refuses to show, is something not read.
pub(crate) fn present(p: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether `dir` holds a manifest of either name; an error when something is at `dir`
/// that cannot be looked into as a directory.
pub(super) fn manifests_there(dir: &Path) -> io::Result<bool> {
    if !present(dir)? {
        return Ok(false);
    }
    if !fs::metadata(dir)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "not a directory",
        ));
    }
    Ok(present(&dir.join(MANIFEST))? || present(&dir.join(PREV_MANIFEST))?)
}
