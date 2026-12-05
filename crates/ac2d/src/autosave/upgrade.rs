//! A session manifest of an earlier format version, kept beside itself before it is read.
//!
//! The manifest is read upgraded ([`session::upgrade`]), and the next write replaces it: the
//! autosave's next write within seconds of a change, a save to a loaded folder whenever the
//! operator saves. So its original is copied beside it first, as `<manifest>.v<N>`, and
//! never replaced: a start cut short and started again finds the copy there with the same
//! bytes and keeps it as it is. A manifest whose original cannot be kept is not read.

use std::path::Path;

use ac2_traces::session::{self, upgrade::Steps};

/// What [`keep_original`] did.
#[derive(Debug)]
pub(crate) enum Kept {
    /// Not a manifest `steps` upgrades (this version, another, or none at all): nothing to
    /// keep.
    Unneeded,
    /// Kept (its path logged).
    Copied,
    /// Of version `found`, not kept (`why`).
    Failed { found: u32, why: String },
}

/// Copies the manifest `name` of `dir` beside it as `<name>.v<N>` when it is of a version
/// N that `steps` upgrades.
pub(crate) fn keep_original(dir: &Path, name: &str, steps: &Steps) -> Kept {
    let Some(found) = session::peek_named(dir, name)
        .map(|p| p.version)
        .filter(|&v| steps.upgrades(v))
    else {
        return Kept::Unneeded;
    };
    let path = dir.join(name);
    let now_s = crate::util::wall_ns() / 1_000_000_000;
    let kept = std::fs::read(&path).and_then(|bytes| {
        crate::damage::keep_copy(&path, &format!("v{found}"), &bytes, now_s, false)
    });
    match kept {
        Ok(to) => {
            tracing::info!(
                "{}: session format version {found}, read upgraded to {}; the original is \
                 kept as {}",
                path.display(),
                session::VERSION,
                to.display()
            );
            Kept::Copied
        }
        Err(e) => {
            tracing::warn!(
                "{}: session format version {found} not read: its original cannot be kept \
                 beside it ({e})",
                path.display()
            );
            Kept::Failed {
                found,
                why: e.to_string(),
            }
        }
    }
}
