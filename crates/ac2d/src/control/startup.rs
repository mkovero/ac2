//! The control thread as it starts: the calibration, rig and autosave stores opened, the
//! max level settled from the saved one, and the state store seeded
//! from what was saved.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use ac2_proto::model::{Autosave, AutosaveState, MaxLevelBy};
use ac2_proto::units::Dbfs;

use super::{
    Control, Keepalive, Output, Pending, RigState, Setup, SplLogs, artnet, clocks, file_jobs,
    gen_slots, ids, kept, osc, remote, rig_meas, sim, traces, transfer, walks, working,
};
use crate::autosave::Autosaver;
use crate::calstore::{self, CalStore};
use crate::dedup::Dedup;
use crate::jobs::{Probes, Seqs};
use crate::state::Store;

impl Control {
    pub(crate) fn new(s: Setup) -> Self {
        let (mut cal, contents) = match &s.cal_store {
            Some(p) => CalStore::open(p),
            None => (CalStore::memory(), calstore::Contents::default()),
        };
        let restore = s.autosave.as_ref().is_some_and(|c| c.restore);
        let (autosave, status) = match &s.autosave {
            None => (None, AutosaveState::Off),
            Some(c) => match crate::autosave::Writer::spawn(
                c.dir.clone(),
                s.to_self.clone(),
                s.session_upgrade,
            ) {
                Ok(w) => (
                    Some(Autosaver::new(c.dir.clone(), w)),
                    if restore {
                        AutosaveState::Restoring
                    } else {
                        AutosaveState::Saved
                    },
                ),
                Err(e) => {
                    tracing::error!("autosave disabled: cannot start its thread: {e}");
                    (
                        None,
                        AutosaveState::Failed {
                            reason: format!("cannot start the autosave thread: {e}"),
                        },
                    )
                }
            },
        };
        let (mut rig, saved) = match &s.rig_settings {
            Some(p) => crate::rig::RigStore::open(p),
            None => (
                crate::rig::RigStore::memory(),
                crate::rig::RigSettings::default(),
            ),
        };
        let mut s = s;
        let mut damaged = std::mem::take(&mut s.damaged);
        damaged.extend(cal.take_damage());
        let mut rig_damage = rig.take_damage();
        let (plans, plan_damage) = s
            .plan_dir
            .as_deref()
            .map(walks::load_plans)
            .unwrap_or_default();
        damaged.extend(plan_damage);
        let reach = crate::rig::OutputsReach::of(s.backends.iter().map(|b| b.kind()));
        rig.for_outputs(reach, &saved);
        let start = crate::rig::start_level(saved.max_level_dbfs, reach);
        let (start, peak) = match crate::stimulus::peak_limit(start) {
            Ok(m) => (start, m),
            // A stored level the file check let through but no limit can be made of: as with
            // none stored where loudspeakers may listen, whose limit `Daemon::start` made.
            Err(e) => {
                tracing::error!("max level {start} dBFS: {e}; starting quiet");
                (crate::rig::UNSTORED_START_DBFS, s.peak_limit)
            }
        };
        s.max_level_dbfs = start;
        s.peak_limit = peak;
        if let Some(d) = rig_damage.as_mut()
            && saved.max_level_dbfs.is_none()
        {
            // The one setting whose loss changes what the rig may play. Said as a fact of
            // the start, which stays true when the operator sets another level later.
            d.start_max_level = Some(start);
            if matches!(d.cause, crate::damage::Cause::OtherVersion { .. }) {
                let began = format!(
                    "no max level read: this start began at {} dBFS",
                    format!("{start:.1}").replace('-', "\u{2212}")
                );
                let lost = crate::rig::LOST_WITH_IT;
                d.reason = if d.set_aside_as.is_some() {
                    format!("{began}; {lost}")
                } else if reach != crate::rig::OutputsReach::Loudspeakers {
                    // Where the outputs reach nothing the level is never stored, so a
                    // read-only file holds no level back.
                    format!("{}; {began}; {lost}", d.reason)
                } else {
                    // Read-only for the run: a raise must be stored, a lowering need not be.
                    format!(
                        "{}; {began}, and it cannot be raised until the file is moved away and \
                         ac2d restarted (a lowering takes force for this run); {lost}",
                        d.reason
                    )
                };
            }
        }
        damaged.extend(rig_damage);
        if saved.max_level_dbfs.is_none() && reach == crate::rig::OutputsReach::Loudspeakers {
            tracing::info!(
                target: crate::AUDIT_TARGET,
                "max level {start:.1} dBFS: none stored, so the start is quiet; raise it with \
                 gen.max_level"
            );
        } else {
            tracing::info!(target: crate::AUDIT_TARGET, "max level {start:.1} dBFS");
        }
        // Who set the level: with it only, and as a name, since no client outlives the
        // daemon.
        let by = saved
            .max_level_by
            .clone()
            .filter(|_| saved.max_level_dbfs == Some(start))
            .map(|name| MaxLevelBy { name, client: None });
        // Every part of the rig settings is in the state before anything commits: a write of
        // the file is made from the state, so a part held back until later would be written
        // as empty by any write in between (a start's own restore writes one).
        let clocks = clocks::ClockWatch::new(&s);
        let store = Store::new(Dbfs(s.max_level_dbfs), by.clone(), s.replay)
            .with_clocks(clocks.at_start())
            .with_outputs(saved.outputs.clone())
            .with_rig(ac2_proto::model::Rig {
                monitor_at_start: saved.monitor_at_start,
                resume_stream_at_start: saved.resume_at_start,
                resume_stream: super::resume::reopens(&saved),
                osc_target: saved.osc_target,
                artnet_target: saved.artnet_target,
                artnet_fade: saved.artnet_fade,
                sacn_target: saved.sacn_target,
                levels: saved.levels,
                zone: crate::hostclock::zone(s.local_clock, crate::util::wall_ns()),
                ..Default::default()
            })
            .with_peers(saved.peers.clone())
            .with_calibrations(contents)
            .with_plans(plans)
            .with_autosave(Autosave {
                state: status,
                saved_at: None,
                log_failures: Vec::new(),
                rig_logs_held: false,
            })
            .with_server(s.server.network.summary());
        let dedup = Dedup::new(s.dedup);
        let rigm = rig_meas::RigMeas::new(&saved, s.rig_logs.as_deref());
        let stored_level = saved.max_level_dbfs;
        let mut c = Self {
            store,
            cal,
            dedup,
            stream: None,
            health: crate::health::Health::new(),
            audio_recovery: None,
            spare_links: Vec::new(),
            jobs: BTreeMap::new(),
            kept: kept::Kept::default(),
            probes: Arc::new(Probes::default()),
            holds: super::holds::Holds::default(),
            timing_job: None,
            preview: None,
            pending: Pending::default(),
            reply_warnings: Vec::new(),
            ids: ids::Ids::new(rigm.next_id()),
            generator: super::gen_model::Gen::new(Dbfs(s.max_level_dbfs), by),
            programs: super::max_level::Programs::default(),
            out: Output {
                slots: gen_slots::SlotTable::new(),
                tones: HashMap::new(),
                lock_off: HashSet::new(),
                detached_gate: None,
            },
            known: s.known.clone(),
            seqs: Arc::new(Seqs::default()),
            ka: Keepalive {
                seq: 0,
                due: Instant::now(),
            },
            clocks,
            refusals: crate::refusals::Refusals::default(),
            damaged,
            notify: if s.systemd_notify {
                ac2_paths::notify::Notifier::from_env()
            } else {
                ac2_paths::notify::Notifier::disabled()
            },
            traces: traces::TraceStore::default(),
            sweep: None,
            dynamics: None,
            level_steps: None,
            walk_resume: HashSet::new(),
            autosave,
            restore,
            logs: SplLogs {
                live: HashMap::new(),
                ended: HashMap::new(),
            },
            recording: None,
            replay_backend: None,
            replay_marks: None,
            working: working::Persist::untitled(),
            replaced_working: None,
            layout_keeps_clean: false,
            remote_inputs: Vec::new(),
            transfers: transfer::Transfers::new(s.transfers.clone()),
            file_jobs: file_jobs::FileJobs::default(),
            sims: sim::Sims::default(),
            remote: remote::RemoteCtl::new(),
            next_run: HashMap::new(),
            rig: RigState {
                settings: rig,
                meas: rigm,
                resume: super::resume::ResumeRun::new(&saved, s.resume_window),
                osc: osc::Cues::default(),
                artnet: artnet::Universe::new(s.dmx, s.rig_id, &s.name),
            },
            levels: Default::default(),
            s,
        };
        c.store_start_level(stored_level);
        c
    }

    /// Stores the level the daemon starts with when the file does not hold it. The level
    /// that protects the speakers then only ever rises by a `gen.max_level` typed twice.
    fn store_start_level(&mut self, stored: Option<f64>) {
        let now = self.s.max_level_dbfs;
        // A file read whole that holds the level in force needs nothing. Anything else
        // (no file, one set aside or recovered from its previous copy) is written now: after
        // the start the file holds the rest of the settings whole, and, where the outputs
        // may reach loudspeakers, the level in force. Where they reach nothing the write keeps the level as read
        // (`RigStore::persist`): the settings a recovery brought back are still written,
        // never a level set where nothing listens.
        if self.rig.settings.stored_level() == Some(now) {
            return;
        }
        if self.rig.settings.check().is_err() {
            // Read-only, either unreadable or in force but not stored (an original or a
            // damaged file that could not be kept): never written, and said so at open.
            return;
        }
        let s = self.rig_settings_now();
        match self.persist_rig(&s) {
            Ok(()) => {}
            Err(e) => {
                let then = match stored {
                    Some(s) => format!("the rig settings file may still hold {s:.1} dBFS"),
                    None => "a later start finds no level and starts as with none stored".into(),
                };
                tracing::error!("max level {now:.1} dBFS not stored ({}): {then}", e.msg);
            }
        }
    }
}
