//! The control thread's side of the autosave (`crate::autosave`): restore at start, a
//! debounced write after changes to the measurements or traces, the status on the wire.

use std::sync::mpsc::Receiver;
use std::time::Instant;

use ac2_proto::event::Change;
use ac2_proto::model::{Autosave, AutosaveState, LogWriteFailure, MeasScope, MeterLog, StateFile};
use ac2_proto::units::{MeasId, WallNs};

use super::{Control, ControlMsg};
use crate::autosave::{self, Fingerprint};

impl Control {
    fn fingerprint(&self) -> Fingerprint {
        (
            self.saved_measurements(),
            self.store.state().traces.clone(),
            self.spl_log_ids(MeasScope::Session),
            (
                self.store.state().walks.clone(),
                self.store.state().walk_plans.clone(),
            ),
            self.remote_table(),
        )
    }

    /// Commits the autosave status if it changed.
    fn set_autosave(&mut self, state: AutosaveState, saved_at: Option<WallNs>) {
        let a = Autosave {
            state,
            saved_at,
            ..self.store.state().autosave.clone()
        };
        if self.store.state().autosave != a {
            self.commit(Change::Autosave(a));
        }
    }

    /// The write thread failed to write an SPL meter's log, or wrote it again: clients see
    /// which stretch of the Leq history is missing from the disk.
    pub(super) fn log_write(
        &mut self,
        meas: MeasId,
        log: MeterLog,
        failure: Option<LogWriteFailure>,
    ) {
        let mut a = self.store.state().autosave.clone();
        a.log_failures.retain(|f| (f.meas, f.log) != (meas, log));
        a.log_failures.extend(failure);
        a.log_failures.sort_by_key(|f| (f.meas, f.log));
        if self.store.state().autosave != a {
            self.commit(Change::Autosave(a));
        }
    }

    /// The rig meters' log folder is held for the run: clients say which meters keep no log.
    pub(super) fn rig_logs_held(&mut self) {
        let mut a = self.store.state().autosave.clone();
        if !a.rig_logs_held {
            a.rig_logs_held = true;
            self.commit(Change::Autosave(a));
        }
    }

    /// Files left in place at start that a write's retry set aside since: their entries
    /// say where they went.
    pub(super) fn note_late_set_asides(&mut self) {
        if !autosave::unmoved::any_late() {
            return;
        }
        let dirs: Vec<std::path::PathBuf> = [
            self.autosave.as_ref().map(|a| a.dir.clone()),
            self.rig_logs_dir(),
            self.autosave
                .as_ref()
                .map(|a| super::working::replaced_dir(&a.dir)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let refs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
        let late = autosave::unmoved::take_late(&refs);
        if late.is_empty() {
            return;
        }
        self.commit_rig(|r| {
            for (from, to) in &late {
                let from = from.display().to_string();
                for d in r
                    .damaged_files
                    .iter_mut()
                    .filter(|d| d.path == from && d.set_aside_as.is_none())
                {
                    d.set_aside_as = Some(to.display().to_string());
                    d.reason = autosave::set_aside_later(&d.reason);
                }
            }
        });
    }

    /// No autosave this run: its folder is not out of the way and is not this run's to
    /// write. Drops the autosaver, whose writer has written nothing yet.
    fn hold_autosave(&mut self, reason: &str) {
        self.autosave = None;
        self.set_autosave(
            AutosaveState::OffThisRun {
                reason: reason.to_owned(),
            },
            None,
        );
    }

    /// Loads the autosave (disarmed, as `file.load`; the audio device is not opened), or
    /// with `--no-restore` moves it aside. `Err`: the daemon is to end, the stored session
    /// as it was.
    pub(super) fn start_autosave(&mut self, rx: &Receiver<ControlMsg>) -> Result<(), crate::Ended> {
        self.restore_autosave(rx)?;
        // Nothing restored; the rig meters may have left a write waiting.
        if self.restoring() {
            let waiting = self
                .autosave
                .as_ref()
                .is_some_and(autosave::Autosaver::busy);
            self.set_autosave(
                if waiting {
                    AutosaveState::Pending
                } else {
                    AutosaveState::Saved
                },
                None,
            );
        }
        Ok(())
    }

    fn restore_autosave(&mut self, rx: &Receiver<ControlMsg>) -> Result<(), crate::Ended> {
        let Some(dir) = self.autosave.as_ref().map(|a| a.dir.clone()) else {
            self.clear_staging();
            self.start_working(false);
            return Ok(());
        };
        self.clear_staging();
        if !self.restore {
            if let Err(why) = autosave::skip_restore(&dir) {
                self.hold_autosave(&why);
            }
            self.start_working(false);
            return Ok(());
        }
        let autosave::Read {
            restored,
            damage,
            held,
        } = self.read_autosave(&dir, rx)?;
        // A restore that left anything out (a file set aside) names on disk what the
        // session no longer holds: the meter's new log goes unnamed until it is written.
        let whole = damage.is_empty();
        for d in damage {
            self.note_damage(d);
        }
        if let Some(h) = held {
            self.hold_autosave(&h.autosave_reason());
            self.start_working(false);
            return Ok(());
        }
        let Some(autosave::Restored {
            mut data,
            from,
            logs,
        }) = restored
        else {
            // Logs of a first write that never completed: its sweep would delete them.
            autosave::set_aside_not_carried(&dir, &[]);
            tracing::info!("autosave: nothing to restore in {}", dir.display());
            self.start_working(false);
            return Ok(());
        };
        // What this build refuses costs only itself: a check added since the write.
        let aside = super::load_check::salvage(&mut data);
        let salvaged = !aside.reasons.is_empty();
        if salvaged {
            let to = autosave::keep_set_aside(&dir, &aside.data);
            for r in aside.reasons {
                let d = crate::damage::Damage {
                    kind: StateFile::Autosave,
                    cause: crate::damage::Cause::Damaged,
                    unread: Vec::new(),
                    start_max_level: None,
                    path: from.clone(),
                    set_aside_as: to.clone(),
                    reason: format!("{r}; set aside, the rest of the session restored"),
                };
                d.log();
                self.note_damage(d);
            }
        }
        let (n_meas, n_traces, at) = (data.measurements.len(), data.traces.len(), data.saved_at);
        // The restore's own commits are not changes to write back.
        let saver = self.autosave.take();
        let replaced = self.replace_session(None, data);
        self.autosave = saver;
        match replaced {
            Ok(epoch) => {
                tracing::info!(
                    "autosave restored from {}: {n_meas} measurements, {n_traces} traces \
                     (epoch {}, disarmed, no audio I/O opened)",
                    from.display(),
                    epoch.0
                );
                // Read from the previous manifest (the current one gone), what is on disk is
                // not what a restart reads first.
                let as_read = whole && !salvaged && from == dir.join(ac2_traces::session::MANIFEST);
                let fp = self.fingerprint();
                let specs = self.spl_log_specs(MeasScope::Session, &logs);
                // What no meter carries on (a log named only by an unreadable manifest, or
                // of an item set aside) the next write's sweep would delete.
                let moved = autosave::set_aside_not_carried(&dir, &specs);
                self.name_unread(&dir, &moved);
                if let Some(a) = self.autosave.as_mut() {
                    a.restored(as_read.then_some(fp), specs);
                }
                self.start_working(true);
                // Last: until then a state says it is restoring, never a part as the whole.
                self.set_autosave(AutosaveState::Saved, Some(at));
                if !as_read {
                    self.autosave_changed();
                }
            }
            Err(e) => {
                // A folder not restored and still in place is not this run's to write.
                let to = ac2_paths::set_aside_damaged(&dir).ok();
                let held = to.is_none();
                let d = crate::damage::Damage {
                    kind: StateFile::Autosave,
                    cause: crate::damage::Cause::Damaged,
                    unread: Vec::new(),
                    start_max_level: None,
                    path: from,
                    reason: if held {
                        format!(
                            "{}; started with an empty session; never written over; the session \
                             is not autosaved until the folder is moved away and ac2d restarted",
                            e.msg
                        )
                    } else {
                        format!("{}; started with an empty session", e.msg)
                    },
                    set_aside_as: to,
                };
                d.log();
                self.note_damage(d);
                if held {
                    self.hold_autosave("autosave not usable; move it away, restart ac2d");
                }
                self.start_working(false);
            }
        }
        Ok(())
    }

    /// The measurements or traces changed.
    pub(super) fn autosave_changed(&mut self) {
        self.rig_logs_changed();
        if self.autosave.is_none() {
            return;
        }
        let fp = self.fingerprint();
        let Some(a) = self.autosave.as_mut() else {
            return;
        };
        let pending = a.changed(&fp, Instant::now());
        let cur = self.store.state().autosave.clone();
        match (&cur.state, pending) {
            (AutosaveState::Saved, true) => self.set_autosave(AutosaveState::Pending, cur.saved_at),
            (AutosaveState::Pending, false) => {
                self.set_autosave(AutosaveState::Saved, cur.saved_at);
            }
            // A failure stays shown until a write succeeds.
            _ => {}
        }
    }

    /// The debounce ran out: hands the current state to the write thread.
    pub(super) fn autosave_write(&mut self) {
        let data = match self.session_data(false) {
            Ok(d) => d,
            Err(e) => {
                let saved_at = self.store.state().autosave.saved_at;
                if let Some(a) = self.autosave.as_mut() {
                    a.finished(false, Instant::now());
                }
                self.set_autosave(AutosaveState::Failed { reason: e.msg }, saved_at);
                return;
            }
        };
        let fp = self.fingerprint();
        let specs = self.spl_log_specs(MeasScope::Session, &[]);
        let Some(a) = self.autosave.as_mut() else {
            return;
        };
        if !a.write(data, fp, specs) {
            let cur = self.store.state().autosave.clone();
            if cur.state == AutosaveState::Pending {
                self.set_autosave(AutosaveState::Saved, cur.saved_at);
            }
        }
    }

    /// The write thread reported back.
    pub(super) fn autosaved(&mut self, result: Result<WallNs, String>) {
        let Some(a) = self.autosave.as_mut() else {
            return;
        };
        let more = a.finished(result.is_ok(), Instant::now());
        let prev = self.store.state().autosave.saved_at;
        match result {
            Ok(at) => self.set_autosave(
                if more {
                    AutosaveState::Pending
                } else {
                    AutosaveState::Saved
                },
                Some(at),
            ),
            Err(reason) => self.set_autosave(AutosaveState::Failed { reason }, prev),
        }
    }

    /// Shutdown: whatever is not on disk yet is written before the daemon exits.
    pub(super) fn flush_autosave(&mut self) {
        let Some(mut a) = self.autosave.take() else {
            return;
        };
        // Stopped while restoring: what is held is not the session, which stays as stored.
        let data = if self.restoring() {
            None
        } else if a.busy() || self.store.state().autosave.state != AutosaveState::Saved {
            self.session_data(false).ok().map(|d| {
                (
                    d,
                    self.fingerprint(),
                    self.spl_log_specs(MeasScope::Session, &[]),
                )
            })
        } else {
            None
        };
        a.flush(data);
    }
}
