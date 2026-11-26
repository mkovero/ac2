//! The RTC's vouch kept for a daemon started again on the same boot.
//!
//! The vouch's moment is what lets a later reading part from the clock by the drift since:
//! a daemon started again late in a boot (a crash, a restart of its unit, a deploy) that
//! compared afresh would hold two healthy crystals to 2 s, which 40 ppm exceeds after 14 h,
//! and lose the trust for the rest of the boot. So the vouch is kept in a file: the boot's
//! id, the wall clock minus the boot clock at the vouch, and the boot clock's moment of it.
//! A daemon started on the same boot takes it over if the wall clock has not moved against
//! the boot clock since by more than [`STEP_MS`]: a step while no daemon ran is seen as one
//! seen while it runs. The file lives in the runtime directory, which a reboot clears (a
//! tmpfs on Linux); the boot's id keeps one that survived a reboot from counting, since
//! the boot clock starts again at every boot.
//!
//! A file that is missing, unreadable, malformed, of another version or of another boot
//! leaves nothing to take over: the RTC is compared afresh, as at boot. It never stops the
//! daemon: the vouch only ever widens what an RTC reading may be, so losing it costs at
//! most the trust a fresh comparison gives.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use super::{HostClock, STEP_MS};

/// The file's name in the runtime directory.
pub const FILE: &str = "rtc-vouch.json";

/// The file's version; any change of its shape bumps it.
const VERSION: u32 = 1;

/// Most bytes read of the file: it holds a few short fields.
const MAX_BYTES: u64 = 4096;

/// What the file holds.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    version: u32,
    /// The boot the vouch was made on.
    boot_id: String,
    /// The wall clock minus the boot clock at the vouch, ms.
    offset_ms: i64,
    /// The boot clock at the vouch, ms.
    vouched_ms: u64,
}

/// The file's vouch, if it is one of this version on `boot_id`.
fn read(path: &Path, boot_id: &str) -> Option<Kept> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let kept: Kept = serde_json::from_slice(&bytes).ok()?;
    (kept.version == VERSION && kept.boot_id == boot_id).then_some(kept)
}

impl HostClock {
    /// The clocks keeping the RTC's vouch in `path` (`None`: in memory only).
    pub(crate) fn keeping_vouch(mut self, path: Option<PathBuf>) -> Self {
        self.vouch_file = path;
        self
    }

    /// Takes over the vouch kept by an earlier daemon on this boot, the clocks read at
    /// `at` ([`Self::sample`]): when the wall clock has not moved against the boot clock
    /// since by more than [`STEP_MS`]. Whether it took one over.
    pub(crate) fn inherit(&self, at: (u64, u64)) -> bool {
        let Some(path) = &self.vouch_file else {
            return false;
        };
        let Some(kept) = read(path, &self.boot_id) else {
            return false;
        };
        let Ok(vouched_ms) = i64::try_from(kept.vouched_ms) else {
            return false;
        };
        if kept.vouched_ms > at.1 {
            return false;
        }
        let moved = Self::offset_of(at).saturating_sub(kept.offset_ms);
        if moved.unsigned_abs() > STEP_MS.unsigned_abs() {
            tracing::warn!(
                "the system clock was stepped by {:+.1} s since the RTC vouched for it on this \
                 boot: the RTC is compared afresh",
                moved as f64 / 1000.0
            );
            // The vouch ended with the step: a daemon started after this one must not take
            // it over either, which it could once the clock is set back near the old time.
            self.drop_kept_vouch();
            return false;
        }
        self.offset_ms.store(kept.offset_ms, Ordering::SeqCst);
        self.vouched_ms.store(vouched_ms, Ordering::SeqCst);
        self.stepped.store(false, Ordering::SeqCst);
        self.kept.store(true, Ordering::SeqCst);
        true
    }

    /// Keeps the vouch made now for a daemon started again on this boot.
    pub(super) fn keep_vouch(&self) {
        let Some(path) = &self.vouch_file else {
            return;
        };
        let vouched_ms = self.vouched_ms.load(Ordering::SeqCst);
        let Ok(vouched_ms) = u64::try_from(vouched_ms) else {
            return;
        };
        let kept = Kept {
            version: VERSION,
            boot_id: self.boot_id.clone(),
            offset_ms: self.offset_ms.load(Ordering::SeqCst),
            vouched_ms,
        };
        let written = serde_json::to_vec(&kept)
            .map_err(std::io::Error::other)
            .and_then(|b| ac2_paths::write_private_atomic(path, &b));
        // Set even when the write failed: an earlier vouch's file may still be there.
        self.kept.store(true, Ordering::SeqCst);
        if let Err(e) = written {
            tracing::warn!(
                "{}: cannot keep the RTC's vouch ({e}); a daemon started again on this boot \
                 compares the RTC afresh",
                path.display()
            );
        }
    }

    /// Removes the kept vouch once a step ended it, on the control thread: the step may
    /// be seen on a meter's thread ([`Self::vouched`]), but the file is written and removed
    /// only here, in order, so a removal never lands after a fresh vouch's file was written.
    /// A step judged on a meter's thread against the vouch just replaced latches the fresh
    /// one as stepped too; the control thread then reads the RTC at once and vouches again.
    pub(crate) fn drop_vouch_if_stepped(&self) {
        if self.stepped.load(Ordering::SeqCst) && self.kept.load(Ordering::SeqCst) {
            self.drop_kept_vouch();
        }
    }

    /// The vouch ended: a daemon started again does not take it over.
    pub(super) fn drop_kept_vouch(&self) {
        let Some(path) = &self.vouch_file else {
            return;
        };
        self.kept.store(false, Ordering::SeqCst);
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(
                "{}: cannot remove the RTC's ended vouch ({e}); a daemon started again on \
                 this boot may take it over",
                path.display()
            ),
        }
    }

    /// Whether the clocks hold a vouch now (no step seen since).
    #[cfg(test)]
    pub(super) fn holds_vouch(&self) -> bool {
        self.vouched_ms.load(Ordering::SeqCst) != super::NO_VOUCH
            && !self.stepped.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
#[path = "vouch_tests.rs"]
mod tests;
