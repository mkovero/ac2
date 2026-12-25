//! `file.save` / `file.load` / `file.list` / `file.salvage`: sessions on the daemon host
//! (format: `ac2_traces::session`; the working state's session and recovery copy:
//! [`super::working`]; archives from and to clients: [`super::transfer`]).
//!
//! A load replaces every measurement and trace, stops and disarms the generator and drops
//! its owner, and starts a new stream epoch newer than any epoch recorded in the loaded
//! traces: a trace captured in another run must never look like it shares the live time
//! base just because the epoch counters happen to match.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ac2_proto::event::{Change, Patch};
use ac2_proto::grid::GridDef;
use ac2_proto::model::{
    ClientRole, CurveRef, Delay, ImportFormat, ImportRole, MeasKind, MeasScope, Measurement,
    Polarity, RemoteInput, Salvage, SalvageRefusal, SessionFile, SessionOrigin, SessionRef, Stream,
    SweepFailure, TraceKind, TraceOwner,
};
use ac2_proto::units::{Db, MeasId, Rev, Seconds, StreamEpoch, TraceId, TransferId, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody, Warning};
use ac2_scene::meter::output_source_name;
use ac2_traces::session::upgrade::{Reader, Steps};
use ac2_traces::session::{
    self, Manifest, SavedDelay, SavedMeasurement, Session as SessionData, SessionError,
};

use super::file_jobs::{Cancel, FileDone, Pending, ReplaceFrom, ReplaceRead, Work};
use super::load_check::check_session;
use super::transfer::UploadSource;
use super::{Control, delay_samples};
use crate::autosave::upgrade;
use crate::route::Peer;
use crate::util::{internal, invalid, missing, perr, perr_detail, refused, wall_ns};

pub(super) fn session_err(e: SessionError) -> ProtoError {
    let msg = e.to_string();
    match e {
        SessionError::NotFound(_) => missing(msg),
        SessionError::Version { found, .. } => perr_detail(
            ErrorCode::Unsupported,
            msg,
            ErrorDetail::SessionVersion {
                found,
                supported: session::VERSION,
            },
        ),
        SessionError::NotASession(_) | SessionError::BadName(_) | SessionError::Corrupt { .. } => {
            invalid(msg)
        }
        SessionError::LogVersion { .. } => perr(ErrorCode::Unsupported, msg),
        // Readable, but read only with its original kept, which the disk did not allow.
        SessionError::Unkept { .. } => refused(msg),
        SessionError::Io { .. } => internal(msg),
    }
}

pub(super) fn info(name: &str, dir: &Path, m: &Manifest) -> SessionFile {
    SessionFile {
        name: name.to_owned(),
        path: dir.to_string_lossy().into_owned(),
        saved_at: m.saved_at,
        measurements: u32::try_from(m.measurements.len()).unwrap_or(u32::MAX),
        traces: u32::try_from(m.traces.len()).unwrap_or(u32::MAX),
    }
}

impl Control {
    /// The directory a reference names. Paths are for clients on the local pair only: one
    /// on the network may only use the daemon's own session directory.
    pub(super) fn session_path(
        &self,
        client: &Peer,
        r: &SessionRef,
    ) -> Result<(String, PathBuf), ProtoError> {
        match r {
            SessionRef::Name { name } => {
                session::validate_name(name).map_err(session_err)?;
                Ok((name.clone(), self.s.session_dir.join(name)))
            }
            SessionRef::Path { path } => {
                if !client.is_local() {
                    return Err(refused(
                        "remote clients name sessions; paths are for local clients only",
                    ));
                }
                let p = PathBuf::from(path);
                if !p.is_absolute() {
                    return Err(invalid(
                        "a session path must be absolute (the daemon's working directory is not the client's)",
                    ));
                }
                let name = p
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                Ok((name, p))
            }
            SessionRef::Upload { .. } => Err(invalid(
                "an upload is opened with file.load or salvaged with file.salvage only",
            )),
        }
    }

    /// The origin a save to, or load from, `r` gives the working state.
    fn origin_of(r: &SessionRef, dir: &Path) -> SessionOrigin {
        match r {
            SessionRef::Name { name } => SessionOrigin::Name { name: name.clone() },
            SessionRef::Path { .. } | SessionRef::Upload { .. } => SessionOrigin::Path {
                path: dir.to_string_lossy().into_owned(),
            },
        }
    }

    /// The measurements as a session saves them: the session's only, none filed under a
    /// rig meter ([`super::rig_meas`]).
    pub(super) fn saved_measurements(&self) -> Vec<SavedMeasurement> {
        self.store
            .state()
            .measurements
            .iter()
            .filter(|m| m.config.scope == MeasScope::Session)
            .map(|m| {
                let mut sm =
                    super::rig_meas::saved_of(m, self.delay_of(m.id), self.next_run_number(m.id));
                if let MeasKind::Math { config } = &mut sm.config.kind {
                    config.owner = self.session_owner(config.owner);
                }
                sm
            })
            .collect()
    }

    /// Everything a session holds, as of now; without the SPL logs' rows unless
    /// `with_logs` (the autosave keeps its logs on disk itself).
    pub(super) fn session_data(&self, with_logs: bool) -> Result<SessionData, ProtoError> {
        let traces = self
            .store
            .state()
            .traces
            .iter()
            .map(|t| {
                self.stored(t.id).map(|mut s| {
                    s.meta.edit.owner = self.session_owner(s.meta.edit.owner);
                    s
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SessionData {
            saved_at: WallNs(wall_ns()),
            measurements: self.saved_measurements(),
            spl_logs: if with_logs {
                self.saved_spl_logs(MeasScope::Session)
            } else {
                Vec::new()
            },
            traces,
            walks: self.store.state().walks.clone(),
            plans: self.store.state().walk_plans.clone(),
            remote_inputs: self.remote_table(),
        })
    }

    /// `file.save`: the content now, written by a worker ([`super::file_jobs`]).
    pub(super) fn begin_save(
        &mut self,
        client: &Peer,
        r: &SessionRef,
        overwrite: bool,
    ) -> Result<(Pending, Work), ProtoError> {
        let (name, dir) = self.session_path(client, r)?;
        let origin = Self::origin_of(r, &dir);
        // Its own session is saved again without asking.
        let ask = !overwrite && self.working.origin.as_ref() != Some(&origin);
        let data = self.session_data(true)?;
        let hash = self.content_hash();
        let (n, d) = (name.clone(), dir.clone());
        let work: Work = Box::new(move |cancel: &Cancel| {
            FileDone::Save((|| {
                if ask && let Some(p) = session::peek(&d) {
                    return Err(super::transfer::exists(&n, p.saved_at.unwrap_or_default()));
                }
                cancel.check()?;
                session::save(&d, &data).map_err(session_err)
            })())
        });
        Ok((
            Pending::Save {
                name,
                dir,
                origin,
                hash,
            },
            work,
        ))
    }

    pub(super) fn finish_save(
        &mut self,
        name: &str,
        dir: &Path,
        origin: SessionOrigin,
        hash: u64,
        written: Result<Manifest, ProtoError>,
    ) -> Result<ReplyBody, ProtoError> {
        let m = written?;
        tracing::info!("session saved to {}", dir.display());
        self.mark_saved_as(Some(origin), m.saved_at, hash);
        Ok(ReplyBody::SessionFile(info(name, dir, &m)))
    }

    /// `file.list`: read by a worker; it changes nothing, so it runs beside anything.
    pub(super) fn begin_list(&self) -> (Pending, Work) {
        let dir = self.s.session_dir.clone();
        let steps = self.s.session_upgrade;
        let work: Work =
            Box::new(move |_: &Cancel| {
                FileDone::List(session::list(&dir, steps).map_err(session_err).map(|l| {
                    ReplyBody::Sessions(l.iter().map(|(n, p, m)| info(n, p, m)).collect())
                }))
            });
        (Pending::List, work)
    }

    /// `file.load`: read (an upload unpacked first) and checked by a worker, committed by
    /// [`Self::finish_replace`].
    pub(super) fn begin_load(
        &mut self,
        client: &Peer,
        r: &SessionRef,
        discard: bool,
    ) -> Result<(Pending, Work), ProtoError> {
        self.guard_unsaved(discard)?;
        let (from, src) = match r {
            SessionRef::Upload { transfer } => {
                let (file, archive) = self.transfers.claim(client, *transfer)?;
                let stage = self.stage_path("upload");
                (
                    ReplaceFrom::Upload {
                        transfer: *transfer,
                        file,
                        stage: stage.clone(),
                    },
                    Source::Upload(UploadSource {
                        archive,
                        stage,
                        disk: self.unpack_disk(),
                    }),
                )
            }
            _ => {
                let (name, dir) = self.session_path(client, r)?;
                let origin = Self::origin_of(r, &dir);
                let src = Source::Dir(dir.clone());
                (ReplaceFrom::Dir { name, dir, origin }, src)
            }
        };
        self.begin_replace(client, discard, from, src)
    }

    /// `file.new`: a replace with the empty session.
    pub(super) fn begin_new(
        &mut self,
        client: &Peer,
        discard: bool,
    ) -> Result<(Pending, Work), ProtoError> {
        self.guard_unsaved(discard)?;
        self.begin_replace(client, discard, ReplaceFrom::Empty, Source::Empty)
    }

    /// The working state as it is goes to the recovery copy when it has unsaved changes:
    /// captured here, written by the worker after the new session read well.
    fn begin_replace(
        &mut self,
        client: &Peer,
        discard: bool,
        from: ReplaceFrom,
        src: Source,
    ) -> Result<(Pending, Work), ProtoError> {
        let kept = self.kept()?;
        let steps = self.s.session_upgrade;
        let work: Work = Box::new(move |_: &Cancel| {
            let read = src.read(steps);
            // A session that cannot replace the working state must not take the recovery
            // copy's place.
            let kept = if read.is_ok() {
                kept.map(super::working::Kept::stage)
            } else {
                None
            };
            FileDone::Replace(ReplaceRead { read, kept })
        });
        Ok((
            Pending::Replace {
                client: client.clone(),
                discard,
                from,
                standing: self.standing(),
            },
            work,
        ))
    }

    /// Commits a `file.load` / `file.new` its worker read: only onto the working state it
    /// began on (`super::file_jobs`).
    pub(super) fn finish_replace(
        &mut self,
        client: &Peer,
        discard: bool,
        from: ReplaceFrom,
        standing: (u64, u64),
        r: ReplaceRead,
    ) -> Result<ReplyBody, ProtoError> {
        let ReplaceRead { read, kept } = r;
        let checked = read.and_then(|(m, data)| {
            if self.standing() != standing {
                return Err(perr(
                    ErrorCode::Conflict,
                    "the working state changed while the session was being read; nothing \
                     was replaced: ask again",
                ));
            }
            self.guard_unsaved(discard)?;
            // Refused before the working state is kept aside: a load that cannot happen
            // must not take the recovery copy's place.
            check_session(&data)?;
            Ok((m, data))
        });
        let (m, data) = match checked {
            Ok(x) => x,
            Err(e) => {
                if let Some(k) = kept {
                    k.discard();
                }
                return Err(e);
            }
        };
        // The load checks run again in `replace_session`: one refused there leaves the
        // recovery copy that was kept before.
        let epoch = match self.replace_session(Some(client), data) {
            Ok(e) => e,
            Err(e) => {
                if let Some(k) = kept {
                    k.discard();
                }
                return Err(e);
            }
        };
        if let Some(k) = kept {
            self.keep(k);
        }
        let read_manifest = |m: Option<Manifest>| m.ok_or_else(|| internal("no manifest read"));
        match from {
            ReplaceFrom::Empty => {
                self.set_working(super::working::Persist::untitled());
                tracing::info!("new untitled session");
                Ok(ReplyBody::Ack {
                    rev: self.store.rev(),
                })
            }
            ReplaceFrom::Dir { name, dir, origin } => {
                let m = read_manifest(m)?;
                tracing::info!(
                    "session loaded from {} (epoch {}, disarmed)",
                    dir.display(),
                    epoch.0
                );
                self.mark_saved(Some(origin), m.saved_at);
                Ok(ReplyBody::SessionFile(info(&name, &dir, &m)))
            }
            ReplaceFrom::Upload {
                transfer,
                file,
                stage,
            } => {
                let m = read_manifest(m)?;
                self.transfers.remove(transfer);
                tracing::info!("session loaded from {file} (epoch {}, disarmed)", epoch.0);
                self.mark_saved(
                    Some(SessionOrigin::Client { path: file.clone() }),
                    m.saved_at,
                );
                let mut f = info(&file, &stage, &m);
                f.path = file;
                Ok(ReplyBody::SessionFile(f))
            }
        }
    }

    /// `file.salvage`: each trace file of the session through `trace.import`'s reader, and
    /// each SPL log of this build's log version as a stopped meter ([`super::salvage_logs`]).
    /// A worker reads the files (an upload unpacked first); [`Self::finish_salvage`] imports.
    pub(super) fn begin_salvage(
        &mut self,
        client: &Peer,
        r: &SessionRef,
    ) -> Result<(Pending, Work), ProtoError> {
        let (transfer, src) = match r {
            SessionRef::Upload { transfer } => {
                let archive = self.transfers.claim(client, *transfer)?.1;
                let src = UploadSource {
                    archive,
                    stage: self.stage_path("upload"),
                    disk: self.unpack_disk(),
                };
                (Some(*transfer), Source::Upload(src))
            }
            _ => (None, Source::Dir(self.session_path(client, r)?.1)),
        };
        let work: Work = Box::new(move |_: &Cancel| FileDone::Salvage(src.read_traces()));
        Ok((Pending::Salvage { transfer }, work))
    }

    pub(super) fn finish_salvage(
        &mut self,
        transfer: Option<TransferId>,
        read: Result<SalvageRead, ProtoError>,
    ) -> Result<ReplyBody, ProtoError> {
        let SalvageRead {
            dir,
            version,
            files,
            logs,
        } = read?;
        let mut imported = Vec::new();
        let mut refused = Vec::new();
        for (rel, content) in files {
            let content = match content {
                Ok(c) => c,
                Err(reason) => {
                    refused.push(SalvageRefusal { file: rel, reason });
                    continue;
                }
            };
            // A target stays a target; everything else comes back as a measured trace.
            let role = if ac2_traces::text::header_kind(&content) == Some(TraceKind::Target) {
                ImportRole::Target
            } else {
                ImportRole::Trace
            };
            match self.import_trace_file(
                rel.clone(),
                ImportFormat::Ac2Csv,
                role,
                None,
                &content,
                TraceOwner::Imported,
            ) {
                Ok(ReplyBody::Trace(t)) => imported.push(t),
                Ok(_) => {}
                Err(e) => refused.push(SalvageRefusal {
                    file: rel,
                    reason: e.msg,
                }),
            }
        }
        let (spl_logs, log_refused) = self.import_salvaged_logs(logs);
        refused.extend(log_refused);
        if let Some(t) = transfer {
            self.transfers.remove(t);
        }
        tracing::info!(
            "salvaged {} traces and {} SPL logs from {} ({} refused)",
            imported.len(),
            spl_logs.len(),
            dir,
            refused.len()
        );
        Ok(ReplyBody::Salvage(Salvage {
            version,
            imported,
            spl_logs,
            refused,
        }))
    }

    /// Every check that can refuse `data` replacing the working session, run on it as it
    /// will commit: its measurements renumbered from `ids` past the rig meters', its remote
    /// inputs placed on the open stream.
    fn load_checks(
        &self,
        data: &mut SessionData,
        ids: &mut super::ids::Ids,
    ) -> Result<Checked, ProtoError> {
        self.prepare_load(data, ids)?;
        let remote_inputs = self.place_remote_inputs(data)?;
        drop_unheld_references(data);
        let grids = check_session(data)?;
        let meas: Vec<MeasId> = data.measurements.iter().map(|m| m.id).collect();
        super::walks::check_walks(&data.walks, &data.plans, &meas)?;
        // A new epoch, newer than every epoch the loaded traces were captured in.
        // `check_session` bounds those, so only a rig whose own epoch ran out is refused.
        let newest = data
            .traces
            .iter()
            .filter_map(|t| t.meta.source.shared_epoch().map(|e| e.0))
            .max()
            .unwrap_or(0);
        let epoch = self
            .epoch()
            .0
            .max(newest)
            .checked_add(1)
            .map(StreamEpoch)
            .ok_or_else(|| internal("the stream epoch is exhausted"))?;
        Ok(Checked {
            grids,
            epoch,
            remote_inputs,
        })
    }

    /// Whether a session read for `pending`, asked by `client` as `role`, would replace
    /// the working session now: every check that can refuse it, run before anything stops
    /// for it, so a refused load changes nothing. Its commit runs them again: only the
    /// working state can have changed meanwhile.
    pub(super) fn load_would_commit(
        &self,
        client: &Peer,
        role: Option<ClientRole>,
        pending: &Pending,
        done: &FileDone,
    ) -> bool {
        let FileDone::Replace(ReplaceRead {
            read: Ok((_, data)),
            ..
        }) = done
        else {
            return false;
        };
        let own = match pending {
            Pending::Replace {
                discard, standing, ..
            } => {
                self.standing() == *standing
                    && self.guard_unsaved(*discard).is_ok()
                    && check_session(data).is_ok()
            }
            Pending::Recover { standing, .. } => {
                self.standing() == *standing && self.replaced_working.is_some()
            }
            _ => false,
        };
        own && self.peer_role(client) == role
            && self
                .load_checks(&mut data.clone(), &mut self.ids.clone())
                .is_ok()
    }

    /// Replaces every session measurement and every trace with `data`, disarmed (module
    /// docs); the rig meters go on ([`super::rig_meas`]). Returns the new stream epoch.
    pub(super) fn replace_session(
        &mut self,
        client: Option<&Peer>,
        mut data: SessionData,
    ) -> Result<StreamEpoch, ProtoError> {
        // Everything is checked before anything changes: a refused load leaves the state
        // as it was.
        let mut ids = self.ids.clone();
        let Checked {
            mut grids,
            epoch,
            remote_inputs,
        } = self.load_checks(&mut data, &mut ids)?;
        self.ids = ids;
        self.remote_inputs = remote_inputs;
        let (add_outs, mut source_notes) = self.load_output_sources(&data);
        let mark = self.stream_mark();

        // Disarmed, no owner; a sweep or level-steps run in progress is discarded.
        self.discard_level_steps("a session was loaded");
        self.abort_runs(SweepFailure::Stopped, "a session was loaded");
        self.discard_sweep("a session was loaded");
        self.stop_everything(client);
        if !self.generator.leases.is_empty() {
            let mut g = self.generator.clone();
            g.leases.clear();
            self.commit_gen(g);
        }

        // Out with the old; the rig meters, their jobs and logs stay.
        let old_meas: Vec<MeasId> = self
            .store
            .state()
            .measurements
            .iter()
            .filter(|m| m.config.scope == MeasScope::Session)
            .map(|m| m.id)
            .collect();
        for id in old_meas {
            self.stop_job(id);
            self.drop_spl_log(id);
            self.drop_delay(id);
            self.commit(Change::Measurement(Patch::Deleted(id)));
        }
        self.clear_walks();
        let old_traces: Vec<_> = self.store.state().traces.iter().map(|t| t.id).collect();
        for id in old_traces {
            self.commit(Change::Trace(Patch::Deleted(id)));
        }
        self.traces.clear();

        if self.stream.is_some() {
            // The stream reopens on the inputs it had and the output sources the session's
            // measurements read ([`Self::load_output_sources`]), without generator routes:
            // nothing is armed after a load. A device that fails to reopen leaves the stream
            // open with its audio stopped and being reopened (`reopen_at`); the saved state
            // still loads.
            match self.reopen_at(epoch, &add_outs) {
                // A client's load reopened the stream in a new epoch: the stream to resume
                // follows it as after any client's reopen. One that did not reopen keeps the
                // stored stream. Only a stream open with them captures the added sources;
                // one that failed takes them into the configuration it is being reopened
                // with, which the stopped stream shows.
                Ok(_) => {
                    source_notes.extend(
                        add_outs
                            .iter()
                            .map(|&output| Warning::OutputSourceAdded { output }),
                    );
                    if !add_outs.is_empty() {
                        let names: Vec<String> =
                            add_outs.iter().map(|&n| output_source_name(n)).collect();
                        tracing::info!(
                            "session load: {} taken as output source(s) of the stream",
                            names.join(", ")
                        );
                    }
                    if client.is_some() {
                        self.resume_follow(mark);
                    }
                }
                Err(e) => {
                    tracing::warn!("session load: the audio stream did not reopen: {}", e.msg);
                }
            }
        } else if self.audio_recovery.is_some() {
            // The stream's audio is stopped: it stays open and keeps being reopened, now in
            // the loaded state's epoch and with the output sources the session reads.
            self.rebase_recovery(epoch, &add_outs);
        } else {
            self.commit(Change::Stream(Stream {
                epoch,
                open: None,
                stopped: None,
            }));
        }

        // In with the new: the SPL logs first, so a meter's job carries on from its log.
        for l in data.spl_logs {
            self.set_spl_log(l.info.meas, crate::leq_log::LeqLog::restored(l));
        }
        // Traces first: a math trace's stored operands must be there when it starts.
        for t in data.traces {
            // A capture names the curve it was taken of, and that curve holds its slot: a
            // new measurement never gets that id, or its captures would take the slot of a
            // stranger's.
            use ac2_proto::model::TraceSource;
            if let TraceSource::Captured { meas, .. } | TraceSource::Math { meas, .. } =
                &t.meta.source
            {
                self.ids.meas_past(*meas);
            }
            self.register_grid(t.grid.clone());
            self.traces
                .insert(t.meta.id, t.grid, t.columns, t.sweep, t.ir, t.mic_curve);
            self.traces.set_crosstalk_mics(t.meta.id, t.crosstalk_mics);
            self.traces.set_dynamics(t.meta.id, t.dynamics);
            self.traces.set_level_steps(t.meta.id, t.level_steps);
            self.commit(Change::Trace(Patch::Set(t.meta)));
        }
        let fs = self.stream.as_ref().map(|r| f64::from(r.sample_rate));
        let mut loaded = Vec::with_capacity(data.measurements.len());
        for sm in data.measurements {
            self.ids.meas_past(sm.id);
            self.raise_next_run(sm.id, sm.next_run);
            let delay = matches!(sm.config.kind, MeasKind::Transfer { .. }).then(|| {
                let d = sm.delay.unwrap_or(SavedDelay {
                    applied: Seconds(0.0),
                    nudged: Seconds(0.0),
                    tracking: false,
                });
                let samples = fs.map_or(0.0, |fs| delay_samples(d.applied.0, fs));
                let nudged = fs.map_or(0.0, |fs| delay_samples(d.nudged.0, fs));
                // Its rev is the measurement's `config_rev`, set as it is committed.
                Delay {
                    applied: fs.map_or(d.applied, |fs| Seconds(samples / fs)),
                    applied_samples: samples,
                    nudged: fs.map_or(d.nudged, |fs| Seconds(nudged / fs)),
                    nudged_samples: nudged,
                    tracking: d.tracking,
                    ..Delay::zero(sm.id, Rev(0))
                }
            });
            let grid_id = grids.remove(&sm.id).map(|g| self.register_grid(g));
            let running = sm.running && sm.config.kind.is_job();
            // A math trace takes its owner's family; an index no theme has is no choice.
            let colour = sm
                .colour
                .filter(|c| c.is_valid() && !matches!(sm.config.kind, MeasKind::Math { .. }));
            // A layout no client could draw is no layout.
            let layout = sm.layout.filter(|l| l.check().is_ok());
            // Only a transfer curve has a phase and a coherence to set: a curve setting on
            // another kind is one no command could set, so none.
            let transfer = matches!(sm.config.kind, MeasKind::Transfer { .. });
            let mut meas = Measurement {
                id: sm.id,
                config: sm.config,
                config_rev: Rev(self.store.rev().0 + 1),
                edit_rev: Rev(self.store.rev().0 + 1),
                rev: Rev(self.store.rev().0 + 1),
                // A sweep measurement never runs on its own: only `sweep.run` plays it.
                running,
                grid_id,
                colour,
                layout,
                // One no command could set is none.
                offset: Some(sm.offset)
                    .filter(|o| Measurement::offset_ok(*o))
                    .unwrap_or(Db(0.0)),
                polarity: if transfer {
                    sm.polarity
                } else {
                    Polarity::Normal
                },
                coherence_mask: sm
                    .coherence_mask
                    .filter(|b| transfer && Measurement::coherence_mask_ok(*b)),
                phase_reference: sm.phase_reference.filter(|_| transfer),
                visible: sm.visible,
                eq: sm.eq,
            };
            self.ensure_spl_log(&meas, None);
            meas.config_rev = Rev(self.store.rev().0 + 1);
            loaded.push(self.commit_meas_with_delay(meas, delay)?);
        }
        // The EQ curves are the daemon's: recomputed from their sets, not trusted from the
        // file.
        for m in &loaded {
            self.eq_refresh(m.id);
        }
        // Then the jobs, once every measurement is there: a math trace looks its live
        // operands up whatever their order.
        if self.stream.is_some() {
            for mut meas in loaded.into_iter().filter(|m| m.running) {
                match self.start_job(&meas) {
                    Ok(Some(g)) => {
                        let id = Some(self.register_grid(g));
                        if id != meas.grid_id {
                            meas.grid_id = id;
                            self.commit(Change::Measurement(Patch::Set(meas)));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!("measurement {} not started: {}", meas.id, e.msg),
                }
            }
        }
        self.load_walks(data.walks, data.plans);
        self.prune_layouts();
        // A client's load says in its reply what it did to the stream's output sources; a
        // load at start has no reply, and its log lines say it.
        if client.is_some() {
            self.reply_warnings.extend(source_notes);
        }
        Ok(epoch)
    }
}

/// What a session that passed [`Control::load_checks`] commits with.
struct Checked {
    grids: HashMap<MeasId, GridDef>,
    /// The stream epoch it starts.
    epoch: StreamEpoch,
    /// The working session's remote input table it brings ([`Control::place_remote_inputs`]).
    remote_inputs: Vec<RemoteInput>,
}

/// Drops each phase reference of `data` that does not name a curve with a phase the file
/// holds. Its ids are the file's (moved with them by [`super::rig_meas::remap_ids`]), and a
/// load replaces every curve the daemon held but the rig meters, which are SPL meters and
/// so never a reference: one naming anything else would resolve to nothing, or to whatever
/// is later given that id.
fn drop_unheld_references(data: &mut SessionData) {
    let live: BTreeSet<MeasId> = data
        .measurements
        .iter()
        .filter(|m| m.config.kind.publishes_tf())
        .map(|m| m.id)
        .collect();
    let traces: BTreeSet<TraceId> = data
        .traces
        .iter()
        .filter(|t| t.meta.kind.carries_phase())
        .map(|t| t.meta.id)
        .collect();
    for m in &mut data.measurements {
        let held = match m.phase_reference {
            Some(CurveRef::Live { meas }) => live.contains(&meas),
            Some(CurveRef::Trace { trace }) => traces.contains(&trace),
            None => true,
        };
        if !held {
            tracing::warn!(
                "session load: the phase reference of {} names no curve with a phase in the \
                 session; dropped",
                m.config.name
            );
            m.phase_reference = None;
        }
    }
}

/// What a replace reads its new working state from, on the worker.
pub(super) enum Source {
    Dir(PathBuf),
    /// An upload's archive, unpacked into the staging directory first.
    Upload(UploadSource),
    Empty,
}

/// What `file.salvage`'s worker read: where from (for the log), the session's format
/// version, each trace file (`traces/<file>`) with its content or why it was not read, and
/// each SPL log (`spl/<file>`).
pub(crate) struct SalvageRead {
    dir: String,
    version: Option<u32>,
    files: Vec<(String, Result<Vec<u8>, String>)>,
    logs: Vec<super::salvage_logs::SalvagedLog>,
}

/// The trace files of session directory `dir`. Disk work.
fn read_traces(dir: &Path) -> Result<SalvageRead, ProtoError> {
    if !dir.join(session::MANIFEST).is_file() {
        return Err(session_err(SessionError::NotASession(dir.to_owned())));
    }
    let version = session::peek(dir).map(|p| p.version);
    let mut paths: Vec<PathBuf> = match std::fs::read_dir(dir.join("traces")) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) && !p.is_dir())
            .collect(),
        Err(_) => Vec::new(),
    };
    paths.sort();
    let files = paths
        .into_iter()
        .map(|p| {
            let rel = format!(
                "traces/{}",
                p.file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            );
            (rel, std::fs::read(&p).map_err(|e| e.to_string()))
        })
        .collect();
    Ok(SalvageRead {
        dir: dir.display().to_string(),
        version,
        files,
        logs: super::salvage_logs::read_logs(dir),
    })
}

impl Source {
    /// `file.salvage`'s read (an upload unpacked into the staging directory first, removed
    /// after). Disk work.
    fn read_traces(self) -> Result<SalvageRead, ProtoError> {
        match self {
            Self::Dir(dir) => read_traces(&dir),
            Self::Upload(src) => {
                let r = src.unpack().and_then(|()| read_traces(&src.stage));
                super::transfer::remove_dir(&src.stage);
                r
            }
            Self::Empty => Err(internal("nothing to salvage")),
        }
    }

    /// The session (with its manifest), checked as a load checks it; one of an earlier
    /// format version that `steps` upgrade is read upgraded. A folder's manifest is kept
    /// beside it as read first ([`crate::autosave::upgrade::keep`]): a save to the folder
    /// would replace it; an upload's staging folder is removed after, so nothing is kept.
    /// Disk work.
    fn read(self, steps: &Steps) -> Result<(Option<Manifest>, SessionData), ProtoError> {
        let read_dir = |dir: &Path, r: Reader<'_>| {
            let (m, data) = session::load_with(dir, r).map_err(session_err)?;
            check_session(&data)?;
            Ok((Some(m), data))
        };
        match self {
            Self::Dir(dir) => read_dir(&dir, upgrade::keeping(steps)),
            Self::Upload(src) => {
                let r = src
                    .unpack()
                    .and_then(|()| read_dir(&src.stage, Reader::new(steps)));
                super::transfer::remove_dir(&src.stage);
                r
            }
            Self::Empty => Ok((
                None,
                SessionData {
                    saved_at: WallNs(wall_ns()),
                    measurements: Vec::new(),
                    spl_logs: Vec::new(),
                    traces: Vec::new(),
                    walks: Vec::new(),
                    plans: Vec::new(),
                    remote_inputs: Vec::new(),
                },
            )),
        }
    }
}
