//! What the monitor at start opens and meters (the rig meters, the audio configuration),
//! changed and not written to the rig settings file: in force for the run, said in the
//! state, and written again until the file holds it.

use std::time::Instant;

use super::resume::write_again;
use super::*;

/// The newest change of it is not in the file.
pub(super) struct Unstored {
    /// Why the last write failed.
    why: String,
    /// Writes failed in a row.
    failures: u32,
    /// When to write again.
    at: Instant,
}

impl Control {
    /// A write of it failed: `why`, in words that name no path on this host (every client
    /// reads them). The state says so once [`Self::publish_resume`] runs.
    fn monitor_write_failed(&mut self, why: String) {
        let failures = self.rig.meas.unstored.as_ref().map_or(0, |u| u.failures) + 1;
        if failures == 1 {
            tracing::error!("rig SPL meters or their stream not stored: {why}");
        }
        self.rig.meas.unstored = Some(Unstored {
            why,
            failures,
            at: Instant::now() + write_again(failures),
        });
    }

    /// Why what is in force of it is not in the file, if it is not.
    pub(super) fn monitor_not_stored(&self) -> Option<String> {
        self.rig.meas.unstored.as_ref().map(|u| u.why.clone())
    }

    /// The rig settings were written: every write holds all that is in force.
    pub(super) fn monitor_written(&mut self) {
        if self.rig.meas.unstored.take().is_some() {
            tracing::info!("rig SPL meters and their stream stored again");
        }
    }

    /// When the control loop must wake to write it again.
    pub(super) fn monitor_write_due(&self) -> Option<Instant> {
        self.rig.meas.unstored.as_ref().map(|u| u.at)
    }

    /// Writes it again when due.
    pub(super) fn monitor_write_tick(&mut self, now: Instant) {
        if self.monitor_write_due().is_none_or(|at| now < at) {
            return;
        }
        self.store_monitor();
    }

    /// Writes what is in force of it; not written, it stays in force and the state says so.
    pub(super) fn store_monitor(&mut self) {
        let s = self.rig_settings_now();
        match self.rig.settings.persist_saying(&s) {
            Ok(()) => self.rig_written(&s),
            Err(n) => {
                self.monitor_write_failed(n.why);
                self.publish_resume();
            }
        }
    }

    /// [`Self::store_monitor`] from within a commit, which must not commit again: the state
    /// follows on the next tick.
    pub(super) fn store_monitor_in_commit(&mut self) {
        let s = self.rig_settings_now();
        match self.rig.settings.persist_saying(&s) {
            Ok(()) => self.note_written(&s),
            Err(n) => self.monitor_write_failed(n.why),
        }
        self.rig.resume.publish_due = true;
    }
}
