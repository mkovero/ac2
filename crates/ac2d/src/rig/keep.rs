//! Keeping a rig settings file that cannot be read as it is, and replacing it.
//!
//! A damaged file or an old format's original is kept by copying it beside the file, and
//! only then is the file replaced, atomically, by what is in force. Renaming it away first
//! would leave a moment with no file at all: a power cut then, and the next start finds
//! nothing and starts without the max level the previous copy or the old file held. A
//! failed copy or write leaves the file where it was, to be read the same way next time.

use std::io;
use std::path::{Path, PathBuf};

use ac2_proto::model::StateFile;

use super::{ReadOnly, RigSettings, RigStore, read_whole};
use crate::damage::Damage;

/// `<p>.<tag>`, else [`timed_name`]: the first name no file holds.
pub(super) fn free_name(p: &Path, tag: &str, now_s: u64) -> Option<PathBuf> {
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

/// Renames `p` to [`free_name`]. Returns where it went.
pub(super) fn set_aside(p: &Path, tag: &str, now_s: u64) -> io::Result<PathBuf> {
    let to = free_name(p, tag, now_s)
        .ok_or_else(|| io::Error::other("no file name to set it aside under"))?;
    std::fs::rename(p, &to)?;
    // Moved either way; an unsynced rename undone by a power cut is set aside again.
    if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = ac2_paths::sync_dir(dir);
    }
    Ok(to)
}

/// Copies `text`, the file at `path`, beside it as `<path>.<tag>` (`timed`: always with the
/// time, as a damaged file is named). A copy already there with the same bytes (from a
/// start cut short before the file was replaced) is kept as it is and named instead; no
/// existing file is ever replaced. `Err` may leave a copy behind (a failed sync after it
/// was written).
fn keep_copy(path: &Path, tag: &str, text: &[u8], now_s: u64, timed: bool) -> io::Result<PathBuf> {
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

/// Keeps `text`, the file at `path` of format `from`, as `<path>.v<from>` ([`keep_copy`]).
pub(super) fn keep_original(
    path: &Path,
    from: u32,
    text: &[u8],
    now_s: u64,
) -> io::Result<PathBuf> {
    keep_copy(path, &format!("v{from}"), text, now_s, false)
}

fn now_s() -> u64 {
    crate::util::wall_ns() / 1_000_000_000
}

impl RigStore {
    /// `text`, the file at `path`, is not a rig settings file at all (`reason`): its
    /// previous copy is read instead, where it reads ([`read_whole`]), and the file is kept
    /// as damaged and replaced by that.
    pub(super) fn recover_torn(&mut self, path: &Path, text: &[u8], reason: &str) -> RigSettings {
        let prev = crate::damage::prev_path(path);
        let (s, what) = match std::fs::read(&prev)
            .map_err(|e| e.to_string())
            .and_then(|b| read_whole(&b, self.upgrade))
        {
            Ok(s) => (s, format!("read the previous copy {}", prev.display())),
            Err(_) => (RigSettings::default(), "started without it".to_owned()),
        };
        self.replace_damaged(path, text, &s, format!("{reason}; {what}"));
        s
    }

    /// Keeps `text`, the damaged file at `path`, as `<path>.damaged-<time>`, then replaces
    /// the file with `s`, what was read of it (`reason`: what was not, and from where the
    /// rest came), and reports it. A copy that cannot be made leaves the file as it is and
    /// the store read-only: `s` is in force but cannot be stored.
    pub(super) fn replace_damaged(
        &mut self,
        path: &Path,
        text: &[u8],
        s: &RigSettings,
        mut reason: String,
    ) {
        match keep_copy(path, "damaged", text, now_s(), true) {
            Ok(to) => {
                self.damaged_in_place.set(true);
                if let Err(e) = self.write(s, true) {
                    reason += &format!(
                        "; it may not have been replaced ({}): if not, the damaged file stays \
                         where it is and is read the same way at the next start",
                        e.msg
                    );
                }
                self.report(path, Some(to), reason);
            }
            Err(e) => {
                let why = format!(
                    "{reason}, and it may not have been kept aside ({e}); what was read is in \
                     force but not stored, the file left as it is"
                );
                self.report(path, None, why.clone());
                self.read_only = Some(ReadOnly::NotStored(why));
            }
        }
    }

    /// Reports the file at `path` as damaged, `kept`: where its original is.
    pub(super) fn report(&mut self, path: &Path, kept: Option<PathBuf>, reason: String) {
        let d = Damage {
            kind: StateFile::RigSettings,
            path: path.to_owned(),
            set_aside_as: kept,
            reason,
        };
        d.log();
        self.damage = Some(d);
    }
}

#[cfg(test)]
#[path = "keep_tests.rs"]
mod tests;
