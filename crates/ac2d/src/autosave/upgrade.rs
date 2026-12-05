//! A session manifest of an earlier format version, kept beside itself as it is read.
//!
//! The manifest is read upgraded ([`session::upgrade`]), and the next write replaces it: the
//! autosave's next write within seconds of a change, a save to a loaded folder whenever the
//! operator saves. So the bytes the read upgrades are copied beside it first, as
//! `<manifest>.v<N>`, and never replaced: a start cut short and started again finds the copy
//! there with the same bytes and keeps it as it is; a copy of other bytes there stays, and
//! this one takes another name. A manifest whose original cannot be kept is not read.

use std::fs;
use std::path::Path;

use ac2_proto::model::StateFile;

use ac2_traces::session::{
    self, PREV_MANIFEST,
    upgrade::{Reader, Steps},
};

use crate::damage::Damage;

/// Reads with `steps`, each manifest upgraded kept first ([`keep`]).
pub(crate) const fn keeping(steps: &Steps) -> Reader<'_> {
    Reader::keeping(steps, keep)
}

/// Copies `bytes`, the manifest at `path` of version `found` as read, beside it as
/// `<path>.v<found>`.
pub(crate) fn keep(path: &Path, found: u32, bytes: &[u8]) -> std::io::Result<()> {
    let now_s = crate::util::wall_ns() / 1_000_000_000;
    match crate::damage::keep_copy(path, &format!("v{found}"), bytes, now_s, false) {
        Ok(to) => {
            tracing::info!(
                "{}: session format version {found}, read upgraded to {}; the original is \
                 kept as {}",
                path.display(),
                session::VERSION,
                to.display()
            );
            Ok(())
        }
        Err(e) => {
            tracing::warn!(
                "{}: session format version {found} not read: its original cannot be kept \
                 beside it ({e})",
                path.display()
            );
            Err(e)
        }
    }
}

/// The first write renames the current manifest over the previous one: a previous manifest
/// of another version (upgraded or not; this build reads it or not) is kept now, its bytes
/// beside it as `session.prev.json.v<N>`, never replaced. One whose copy cannot be made is
/// noted unmoved: no write goes on until it is set aside where it lies (as
/// `session.prev.json.v<N>-<time>`), and the session restored from the current manifest
/// runs meanwhile. Returns the entry that says so.
pub(crate) fn keep_prev(dir: &Path) -> Option<Damage> {
    let p = dir.join(PREV_MANIFEST);
    let bytes = fs::read(&p).ok()?;
    let found = session::peek_bytes(&bytes)?.version;
    if found == session::VERSION {
        return None;
    }
    let now_s = crate::util::wall_ns() / 1_000_000_000;
    let e = match crate::damage::keep_copy(&p, &format!("v{found}"), &bytes, now_s, false) {
        Ok(to) => {
            tracing::info!(
                "{}: session format version {found}, kept as {} before a write replaces it",
                p.display(),
                to.display()
            );
            return None;
        }
        Err(e) => e,
    };
    super::unmoved::note(dir, PREV_MANIFEST, &format!("v{found}"));
    let d = Damage::other_version(
        StateFile::Autosave,
        p,
        None,
        (found, session::VERSION),
        format!(
            "the previous manifest, of version {found}, cannot be kept beside it ({e}); \
             restored from the current manifest; {}",
            super::PREV_STAYS
        ),
    );
    d.log();
    Some(d)
}
