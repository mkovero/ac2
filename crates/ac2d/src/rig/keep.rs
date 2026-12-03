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
use crate::damage::{Damage, free_name, keep_copy};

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
            // By name only: the reason reaches every client, the network's among them.
            Ok(s) => (s, format!("read the previous copy {}", name_of(&prev))),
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
                        e.why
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
            cause: crate::damage::Cause::Damaged,
            unread: Vec::new(),
            start_max_level: None,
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

/// A file's name, without the directories above it.
pub(super) fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
