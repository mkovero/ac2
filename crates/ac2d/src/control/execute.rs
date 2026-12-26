//! [`Control::execute`]: one command against the state store, the dispatch from each
//! [`Command`] to the handler that runs it.

use ac2_proto::{
    DelayInsertArgs, DelayNudgeArgs, DelaySetArgs, DelayTrackArgs, SimFitArgs, SimMapArgs,
    SimRunArgs, WalkCaptureArgs, WalkDeleteArgs, WalkGotoArgs, WalkRedoArgs, WalkSkipArgs,
    WalkSwapArgs,
};
use ac2_proto::{GenMaxLevelArgs, GenSettingsArgs};

use ac2_proto::event::{Change, Patch};
use ac2_proto::model::{
    ClientRole, ColourFamily, CurveRef, GenWhich, MeasConfig, MeasKind, Measurement, SweepFailure,
};
use ac2_proto::units::{Db, MeasId, Rev, Seconds};
use ac2_proto::{CalSplElectricalArgs, Command, ProtoError, ReplyBody, TraceImportArgs, Welcome};

use crate::jobs::JobCmd;
use crate::leq_log::NewLog;
use crate::route::Peer;
use crate::util::{internal, invalid, missing, refused};

use super::validate::{
    check_meas_name, display_only, not_a_sweep, smoothing_only, spl_in_place, stale_meas,
    validate_meas,
};
use super::{Control, DelaySource, cal, owners};

impl Control {
    pub(super) fn execute(&mut self, peer: &Peer, cmd: Command) -> Result<ReplyBody, ProtoError> {
        let client = peer.id();
        let ack = |rev: Rev| Ok(ReplyBody::Ack { rev });
        // No command acts on a firing state the output path has already ended.
        self.check_muted();
        self.rig_preflight(&cmd)?;
        match cmd {
            Command::Hello { client: software } => {
                tracing::info!("hello from {} ({software})", client.0);
                self.programs.hello(client, &software);
                Ok(ReplyBody::Welcome(Welcome {
                    server: format!(
                        "ac2d {} (build {})",
                        env!("CARGO_PKG_VERSION"),
                        env!("AC2_BUILD_ID")
                    ),
                    client_id: client.clone(),
                    daemon_incarnation: self.s.incarnation,
                    stream_epoch: self.epoch(),
                    rev: self.store.rev(),
                    rig_id: self.s.rig_id,
                    name: self.s.name.clone(),
                    role: self.peer_role(peer).unwrap_or(ClientRole::Viewer),
                }))
            }
            Command::StreamDevices => Err(internal("stream.devices is answered asynchronously")),
            Command::StreamPreview { .. } => {
                Err(internal("stream.preview is answered asynchronously"))
            }
            Command::StreamPreviewStop => {
                self.stop_preview();
                ack(self.store.rev())
            }
            Command::StreamDetectLoopback { .. } => Err(internal(
                "stream.detect_loopback is answered asynchronously",
            )),
            Command::StreamControlPanel { .. } => {
                Err(internal("stream.control_panel is answered asynchronously"))
            }
            Command::StreamOpen { config } => {
                let mark = self.stream_mark();
                let r = self.rig_stream_open(peer, config);
                self.resume_follow(mark);
                r
            }
            Command::StreamClose => {
                // Nothing to resume is on disk before the stream closes.
                self.resume_forget();
                self.rig_stream_closing();
                self.stream_close(peer);
                ack(self.store.rev())
            }
            Command::StreamStatus => Ok(ReplyBody::Stream(self.store.state().stream.clone())),

            Command::GenAcquire { instance } => self.gen_acquire(peer, instance),
            // It may wait for a fade: answered on the request path (`Self::arm_or_wait`).
            Command::GenArm(_) => Err(internal("gen.arm is answered on the request path")),
            Command::GenFire {
                lease_token,
                r#gen,
                detach,
            } => self.gen_fire(peer, lease_token, r#gen, detach),
            Command::GenSettings(GenSettingsArgs {
                lease_token,
                r#gen,
                spec,
            }) => self.gen_settings(peer, lease_token, r#gen, spec),
            Command::GenRefresh { lease_token } => {
                let lease = self.lease_check(peer, lease_token)?;
                self.refresh_deadline(lease);
                Ok(ReplyBody::Lease(self.wire_lease(lease_token)))
            }
            Command::GenRelease { lease_token } => {
                let lease = self.lease_check(peer, lease_token)?;
                self.end_lease(lease, super::gen_lease::LeaseEnd::Released);
                Ok(ReplyBody::Generator(self.store.state().generator.clone()))
            }
            Command::GenMaxLevel(GenMaxLevelArgs { max_level, confirm }) => {
                self.gen_max_level(peer, max_level, confirm)
            }
            Command::StreamOutputs { outputs } => self.stream_outputs(outputs),
            Command::ServerInfo => Ok(ReplyBody::Server(self.server_info(peer))),
            Command::ServerNetwork {
                enabled,
                bind,
                port,
            } => self.server_network(peer, enabled, bind, port),
            Command::AuthAuthorize { name, key, role } => {
                self.server_authorize(peer, &name, &key, role)
            }
            Command::AuthRevoke { name } => self.server_revoke(peer, &name),
            Command::AuthAdmitRig { key, rig_id, name } => {
                self.admit_rig(peer, &name, &key, rig_id)
            }
            Command::AuthRevokeRig { rig_id } => self.auth_revoke_rig(peer, rig_id),
            Command::RigPair { peer: p } => self.rig_pair(p),
            Command::RigUnpair { rig_id: rig } => self.rig_unpair(rig),
            Command::RigSharedClock { rig_id, shared } => self.rig_shared_clock(rig_id, shared),
            Command::SourceState => Ok(ReplyBody::SourceState(Box::new(self.source_state()))),
            Command::RigMonitorAtStart { base, on } => self.rig_monitor_at_start(base, on),
            Command::RigResumeStreamAtStart { base, on } => {
                self.rig_resume_stream_at_start(base, on)
            }
            Command::OscTarget { base, addr } => self.osc_target(base, addr),
            Command::OscTest { msg } => self.osc_test(&msg),
            Command::ArtnetTarget { base, target } => self.artnet_target(base, target),
            Command::SacnTarget { base, target } => self.sacn_target(base, target),
            Command::ArtnetFade { base, seconds } => self.artnet_fade(base, seconds),
            Command::ArtnetTest { channels } => self.artnet_test(&channels),
            Command::LevelsSet {
                base,
                ballistic,
                correlation_window,
                over_threshold,
                correlation_gate,
                loudness_target,
            } => self.levels_set(
                base,
                ballistic,
                correlation_window,
                over_threshold,
                correlation_gate,
                loudness_target,
            ),
            Command::LevelsReset { channels } => self.levels_reset(channels),
            Command::GenStop { which } => {
                // Anyone may stop the output; a stop of nothing changes nothing, so a client
                // repeating it can neither flood every client with events nor write over
                // who last acted on the generator. Keys stop only the generator they name,
                // so a stop naming one already gone never cuts what plays now.
                match which {
                    GenWhich::All => {
                        self.end_waits(|_| true, super::gen_wait::WaitEnd::StopAll);
                        if self.generator_active() {
                            self.abort_runs(SweepFailure::Stopped, "the stimulus was stopped");
                            self.stop_everything(Some(peer));
                        }
                    }
                    GenWhich::Gens { gens } => {
                        self.end_gen_waits(&gens);
                        for k in gens {
                            self.stop_voice(k, Some(peer), "the stimulus was stopped");
                        }
                    }
                }
                Ok(ReplyBody::Generator(self.store.state().generator.clone()))
            }

            Command::MeasCreate { config } => self.meas_create(config).map(ReplyBody::Measurement),
            Command::MeasUpdate { meas, base, config } => {
                self.meas_update(Some(peer), meas, base, config)
            }
            Command::MeasColour { meas, colour } => {
                let mut m = self.meas(meas)?.clone();
                if matches!(m.config.kind, MeasKind::Math { .. }) {
                    return Err(invalid(format!(
                        "{} is a math trace: it is drawn in its owner's colours",
                        m.config.name
                    )));
                }
                if colour.is_some_and(|c| !c.is_valid()) {
                    return Err(invalid(format!(
                        "colour families are 0 … {} and neutral",
                        ColourFamily::HUES - 1
                    )));
                }
                // Only how its curves are drawn changes: the job and its frames go on.
                m.colour = colour;
                Ok(self.reply_meas(m))
            }
            Command::MeasLayout {
                meas,
                layout,
                automatic,
            } => {
                let mut m = self.meas(meas)?.clone();
                if let Some(l) = &layout {
                    l.check().map_err(invalid)?;
                    l.check_groups(|w| self.drawn_by_group(w))
                        .map_err(invalid)?;
                }
                // Only what clients show changes: the job and its frames go on.
                m.layout = layout;
                // A client's own first screen is no operator's change: a session that had
                // nothing unsaved still has nothing unsaved.
                self.layout_keeps_clean = automatic && !self.is_dirty();
                let r = self.reply_meas(m);
                self.layout_keeps_clean = false;
                Ok(r)
            }
            Command::MeasOffset { meas, offset } => {
                let mut m = self.meas(meas)?.clone();
                if !Measurement::offset_ok(offset) {
                    return Err(invalid(format!(
                        "the offset must be finite and within ±{} dB",
                        Measurement::OFFSET_MAX_DB
                    )));
                }
                // Display only: the job and its frames go on, levels as measured.
                m.offset = offset;
                Ok(self.reply_meas(m))
            }
            Command::MeasPolarity(ac2_proto::MeasPolarityArgs { meas, polarity }) => {
                let mut m = self.meas(meas)?.clone();
                only_transfer(&m, "polarity")?;
                // Display only: the job and its frames go on, phase as measured.
                m.polarity = polarity;
                Ok(self.reply_meas(m))
            }
            Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs { meas, below }) => {
                let mut m = self.meas(meas)?.clone();
                only_transfer(&m, "coherence mask")?;
                if below.is_some_and(|b| !Measurement::coherence_mask_ok(b)) {
                    return Err(invalid(
                        "a coherence mask is a γ² strictly between 0 and 1".to_string(),
                    ));
                }
                m.coherence_mask = below;
                Ok(self.reply_meas(m))
            }
            Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs { meas, reference }) => {
                let mut m = self.meas(meas)?.clone();
                only_transfer(&m, "phase reference")?;
                match reference {
                    // Its own live curve names the one it draws; another transfer
                    // function's live curve (a transfer math trace's too) is a phase drawn
                    // beside it.
                    Some(CurveRef::Live { meas: r }) => {
                        let target = self.meas(r)?;
                        if !target.config.kind.publishes_tf() {
                            return Err(invalid(format!(
                                "{}: a phase reference is a transfer measurement's curve",
                                target.config.name
                            )));
                        }
                    }
                    Some(CurveRef::Trace { trace }) => {
                        let Some(t) = self.store.state().traces.iter().find(|t| t.id == trace)
                        else {
                            return Err(missing(format!("no trace {trace}")));
                        };
                        if !t.kind.carries_phase() {
                            return Err(invalid(format!(
                                "{}: a phase reference is a curve with a phase",
                                t.edit.name
                            )));
                        }
                    }
                    None => {}
                }
                m.phase_reference = reference;
                Ok(self.reply_meas(m))
            }
            Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas, visible }) => {
                let mut m = self.meas(meas)?.clone();
                // Display only, for every kind: the job runs on and its frames flow, so a
                // hidden curve shown again is current at once.
                m.visible = visible;
                Ok(self.reply_meas(m))
            }
            Command::MeasDelete { meas, traces } => self.meas_delete(peer, meas, traces),
            Command::MeasEq { meas, edit } => self.meas_eq(peer, meas, edit),
            Command::MeasStart { meas } => self.meas_start(meas).map(ReplyBody::Measurement),
            Command::MeasStop { meas } => {
                let mut m = self.meas(meas)?.clone();
                not_a_sweep(&m)?;
                self.stop_job_keeping(meas);
                m.running = false;
                Ok(self.reply_meas(m))
            }
            Command::MeasReset { meas } => {
                not_a_sweep(self.meas(meas)?)?;
                if let MeasKind::Math { .. } = self.meas(meas)?.config.kind {
                    // Its operands hold the averages; resetting one is the operator's choice.
                    return Err(invalid(
                        "a math trace holds no averages of its own; reset its operands",
                    ));
                }
                self.check_dynamics_idle(meas)?;
                if let Some(j) = self.jobs.get(&meas) {
                    j.send(JobCmd::Reset);
                    return ack(self.store.rev());
                }
                if self.kept.get(meas).is_none() && !self.kept.has_frames(meas) {
                    // Stopped with nothing kept and no frame of it left: nothing to
                    // invalidate.
                    return ack(self.store.rev());
                }
                // Stopped: its kept result and frames go, and a new config rev tells the
                // views that the frames they hold are no longer its result.
                self.drop_kept(meas);
                let mut m = self.meas(meas)?.clone();
                m.config_rev = Rev(self.store.rev().0 + 1);
                ack(self.commit(Change::Measurement(Patch::Set(m))))
            }

            Command::MeasHoldClear(args) => self.clear_hold(args),

            Command::DelayFind { .. } => Err(internal("delay.find is answered asynchronously")),
            Command::DelayInsert(DelayInsertArgs { meas, pick }) => {
                self.transfer_delay(meas)?;
                let Some(f) = self.store.state().delay_finding(meas) else {
                    return Err(invalid(
                        "no delay finding to insert; run delay.find or use delay.set",
                    ));
                };
                if let Some(reasons) = f.no_estimate() {
                    return Err(refused(format!(
                        "the last finding has no estimate ({reasons:?}); find again or use delay.set"
                    )));
                }
                let delay = f
                    .arrival(pick)
                    .ok_or_else(|| {
                        missing("the last finding has no such arrival (ranked picks need an ambiguous finding)",
                        )
                    })?
                    .delay;
                self.set_delay(meas, delay, DelaySource::Insert)
            }
            Command::DelaySet(DelaySetArgs { meas, delay }) => {
                self.set_delay(meas, delay, DelaySource::Typed)
            }
            Command::DelayNudge(DelayNudgeArgs { meas, by }) => {
                let d = self.transfer_delay(meas)?;
                if !by.0.is_finite() {
                    return Err(invalid("the step must be finite"));
                }
                let delay = Seconds(d.applied.0 + by.0);
                self.set_delay(meas, delay, DelaySource::Nudge)
            }
            Command::DelayTrack(DelayTrackArgs { meas, enabled }) => {
                // Tracking on or off moves neither `applied` nor `nudged`: the delay's rev
                // stays, and so does the stamp of the frames computed under it.
                let mut d = self.transfer_delay(meas)?.clone();
                d.tracking = enabled;
                if let Some(j) = self.jobs.get(&meas) {
                    j.send(JobCmd::Track { enabled });
                }
                Ok(self.reply_delay(d))
            }

            Command::TraceList => Ok(ReplyBody::Traces(self.store.state().traces.clone())),
            Command::TraceCapture { meas, name, slot } => {
                self.trace_capture(meas, name, slot, None)
            }
            Command::TraceGet { trace, peaks } => self.trace_get(trace, &peaks),
            Command::DynamicsTable { trace } => self.dynamics_table(trace),
            Command::DynamicsEnvelope(a) => self.dynamics_envelope(a.trace, a.input, a.step),
            Command::AlignOverlap { a, b } => self.align_overlap(a, b),
            Command::TraceUpdate { trace, edit } => self.trace_update(trace, edit),
            Command::TraceDelete { trace } => self.trace_delete(trace),
            Command::TraceAverage {
                traces,
                method,
                reference,
                name,
            } => self.trace_average(&traces, method, reference, name),
            Command::TraceImport(TraceImportArgs {
                transfer,
                format,
                role,
                ir,
                owner,
            }) => self.trace_import(peer, transfer, format, role, ir, owner),
            Command::TraceTarget(ac2_proto::TraceTargetArgs { curve, name, owner }) => {
                self.trace_target(curve, name, owner)
            }
            Command::TraceExport { trace, format } => self.trace_export(peer, trace, format),
            Command::TraceMicCurve { trace, curve } => self.trace_mic_curve(trace, curve),

            Command::CalSpl {
                channel: input,
                mic,
                calibrator_level,
                calibrator_freq,
            } => self.cal_spl(input, mic, calibrator_level, calibrator_freq),
            Command::CalSplElectrical(CalSplElectricalArgs {
                channel: input,
                mic,
                connection,
                volts,
                freq,
                mic_sensitivity,
                loading,
                uncertainty,
                replace_acoustic,
            }) => self.cal_spl_electrical(cal::ElectricalArgs {
                input,
                mic,
                connection,
                volts,
                freq,
                mic_sensitivity,
                loading,
                uncertainty,
                replace_acoustic,
            }),
            Command::CalCurveImport(ac2_proto::CalCurveImportArgs {
                mic,
                label,
                file_name,
                content,
                channel: input,
            }) => self.cal_curve_import(mic, label, file_name, content, input),
            Command::CalCurveRename { curve, label } => self.cal_curve_rename(curve, label),
            Command::CalCurveDelete { curve } => self.cal_curve_delete(curve),
            Command::CalList => self.cal_list(),
            Command::CalLine { channel, volts } => self.cal_line(channel, volts),
            Command::CalDelete { key } => self.cal_delete(&key),
            Command::StreamInputs { inputs, pairs } => self.stream_inputs(inputs, pairs),

            Command::SplLogGet {
                meas,
                log,
                from,
                max,
            } => self.spl_log_get(meas, log, from, max),
            Command::SplLogNew { meas } => self.spl_log_new(meas),
            Command::SplBandTransfer {
                meas,
                foh,
                at_place,
                background,
                place,
            } => self.spl_band_transfer(peer, meas, &foh, &at_place, background.as_ref(), &place),
            Command::SplHistoryGet { meas, span } => self.spl_history_get(meas, span),
            Command::SplBandLogGet(ac2_proto::SplBandLogGetArgs {
                meas,
                from,
                until,
                step,
            }) => self.spl_band_log_get(meas, from, until, step),
            Command::SplBandHistoryGet(ac2_proto::SplBandHistoryGetArgs {
                meas,
                windows,
                span,
            }) => self.spl_band_history_get(meas, &windows, span),

            Command::SweepRun(ac2_proto::SweepRunArgs {
                lease_token,
                meas,
                name,
            }) => self.sweep_run(peer, lease_token, meas, name),
            Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
                lease_token,
                meas,
                name,
                rests_from,
            }) => self.dynamics_run(peer, lease_token, meas, name, rests_from),
            Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
                lease_token,
                meas,
                name,
            }) => self.level_steps_run(peer, lease_token, meas, name),

            Command::StateSnapshot => self.state_snapshot(peer),
            Command::StateSince { rev } => self.state_since(rev),
            Command::GridGet { grid_id } => self
                .known
                .grids
                .get(grid_id)
                .map(ReplyBody::Grid)
                .ok_or_else(|| missing(format!("no grid {grid_id}"))),
            Command::FileSave { .. }
            | Command::FileLoad { .. }
            | Command::FileNew { .. }
            | Command::FileRecover
            | Command::FileSalvage { .. }
            | Command::FileList
            | Command::FileImport { .. }
            | Command::FileDelete { .. }
            | Command::FileRename { .. }
            | Command::FileDownloadBegin { .. } => {
                Err(internal("session file work is answered asynchronously"))
            }
            Command::FileUploadBegin {
                file,
                bytes,
                sha256,
            } => self.file_upload_begin(peer, file, bytes, sha256),
            Command::FileUploadChunk {
                transfer,
                offset,
                data,
            } => self.file_upload_chunk(peer, transfer, offset, &data),
            Command::FileUploadAbort { transfer } => self.file_upload_abort(peer, transfer),
            Command::FileDownloadChunk { transfer, offset } => {
                self.file_download_chunk(peer, transfer, offset)
            }
            Command::FileDownloadEnd { transfer, saved_as } => {
                self.file_download_end(peer, transfer, saved_as)
            }
            Command::RecStart { request } => self.rec_start(peer, request),
            Command::RecStop => self.rec_stop(),
            Command::RecList => self.rec_list(),
            Command::RecDelete { recording } => self.rec_delete(peer, &recording),
            Command::StreamReplay { recording, pace } => {
                // A replay ends the live stream: it forgets the stream to resume once its
                // checks pass, before the stream closes.
                let mark = self.stream_mark();
                let r = self.stream_replay(peer, &recording, pace);
                self.resume_follow(mark);
                r
            }
            Command::PlanSave { plan } => self.plan_save(plan),
            Command::PlanList => Ok(ReplyBody::Plans(self.store.state().plans.clone())),
            Command::PlanDelete { name } => self.plan_delete(&name),
            Command::WalkNew(ac2_proto::WalkNewArgs {
                name,
                plan,
                kind,
                meas,
                points,
            }) => self.walk_new(name, plan, kind, meas, points),
            Command::WalkUpdate(ac2_proto::WalkUpdateArgs { walk, name, points }) => {
                self.walk_update(walk, name, points)
            }
            Command::WalkGoto(WalkGotoArgs { walk, step }) => self.walk_goto(walk, step),
            Command::WalkCapture(WalkCaptureArgs { walk }) => self.walk_capture(walk),
            Command::WalkSkip(WalkSkipArgs { walk, point }) => self.walk_skip(walk, point),
            Command::WalkRedo(WalkRedoArgs { walk, point }) => self.walk_redo(walk, point),
            Command::WalkSwap(WalkSwapArgs { walk, points }) => self.walk_swap(walk, &points),
            Command::WalkDelete(WalkDeleteArgs { walk }) => self.walk_delete(walk),
            Command::SimRun(SimRunArgs { request }) => self.sim_run(request),
            Command::SimFit(SimFitArgs { request }) => self.sim_fit(request),
            Command::SimMap(SimMapArgs { request }) => self.sim_map(request),
            Command::SimCancel => self.sim_cancel(),
        }
    }

    /// `meas.create`: the new measurement, stopped.
    pub(super) fn meas_create(&mut self, config: MeasConfig) -> Result<Measurement, ProtoError> {
        check_meas_name(&config)?;
        validate_meas(&config)?;
        self.check_stimulus_set(None, &config)?;
        super::maths::new_average_has_two(&config.kind)?;
        self.spl_needs_mic(&config)?;
        self.check_meas_owner(None, &config.kind)?;
        let grid = self.grid_of(None, &config.kind)?;
        let id = self.ids.meas();
        let grid_id = grid.map(|g| self.register_grid(g));
        let m = Measurement {
            id,
            config,
            config_rev: Rev(self.store.rev().0 + 1),
            edit_rev: Rev(self.store.rev().0 + 1),
            rev: Rev(self.store.rev().0 + 1),
            running: false,
            grid_id,
            colour: None,
            layout: None,
            offset: Db(0.0),
            polarity: ac2_proto::model::Polarity::Normal,
            coherence_mask: None,
            phase_reference: None,
            visible: true,
            eq: Vec::new(),
        };
        let m = self.commit_meas_with_delay(m, None)?;
        self.ensure_spl_log(&m, None);
        Ok(self.meas(m.id)?.clone())
    }

    /// `meas.update`: the measurement with `config`, if `base` is its `edit_rev`. Its
    /// generator, armed or firing, follows once the measurement is stored; whether it can is
    /// checked before anything changes, so a refused update never changes what plays.
    pub(super) fn meas_update(
        &mut self,
        client: Option<&Peer>,
        meas: MeasId,
        base: Rev,
        config: MeasConfig,
    ) -> Result<ReplyBody, ProtoError> {
        check_meas_name(&config)?;
        validate_meas(&config)?;
        self.spl_needs_mic(&config)?;
        let m = self.meas(meas)?.clone();
        if base != m.edit_rev {
            return Err(stale_meas(meas, m.edit_rev));
        }
        self.check_stimulus_set(m.config.stimulus.as_ref(), &config)?;
        self.check_dynamics_idle(meas)?;
        self.check_meas_owner(Some(meas), &config.kind)?;
        self.check_operand_update(meas, &config.kind)?;
        self.check_walk_meas_update(meas, &config.kind)?;
        self.check_eq_update(meas, &config.kind)?;
        let follow = self.meas_gen_check(meas, &config)?;
        let r = self.meas_store_update(meas, config)?;
        self.meas_gen_follow(client, meas, follow);
        Ok(r)
    }

    /// The checked update stored: what it changes restarts, recomputes or goes on.
    fn meas_store_update(
        &mut self,
        meas: MeasId,
        config: MeasConfig,
    ) -> Result<ReplyBody, ProtoError> {
        let mut m = self.meas(meas)?.clone();
        let others = MeasConfig {
            stimulus: m.config.stimulus.clone(),
            ..config.clone()
        };
        if config.stimulus != m.config.stimulus && others == m.config {
            // Only the stimulus changes: nothing plays or computes from it, so the job
            // and its frames' config rev go on.
            m.config = config;
            return Ok(self.reply_meas(m));
        }
        if owners::owner_only(&m.config, &config) {
            // Moving a math trace changes where it is listed, not what it
            // computes: its job and its frames' config rev go on.
            m.config = config;
            return Ok(self.reply_meas(m));
        }
        let grid = self.grid_of(Some(meas), &config.kind)?;
        let old_leq = match &m.config.kind {
            MeasKind::Spl { config } => Some(config.leq.clone()),
            _ => None,
        };
        if let Some(spl) = spl_in_place(&m.config.kind, &config.kind) {
            m.config = config;
            m.config_rev = Rev(self.store.rev().0 + 1);
            if let Some(j) = self.jobs.get(&meas) {
                j.send(JobCmd::Spl {
                    config: Box::new(spl),
                    rev: m.config_rev,
                });
            }
            let m = self.commit_meas_read(m);
            self.ensure_spl_log(&m, old_leq.as_ref());
            return Ok(ReplyBody::Measurement(self.meas(meas)?.clone()));
        }
        if display_only(&m.config.kind, &config.kind) {
            // Only how clients draw it changes: the job, its averages and the
            // config rev its frames carry go on.
            m.config = config;
            return Ok(self.reply_meas(m));
        }
        if let Some(change) = smoothing_only(&m.config.kind, &config.kind) {
            // Display smoothing changes in place: averaging goes on, and the next
            // frame carries the new setting under the new rev.
            m.config = config;
            m.config_rev = Rev(self.store.rev().0 + 1);
            if self.kept.smoothing(meas, &change, m.config_rev) {
                self.republish_kept(meas);
            } else {
                self.drop_kept(meas);
            }
            if let Some(j) = self.jobs.get(&meas) {
                j.send(JobCmd::Smoothing {
                    change,
                    rev: m.config_rev,
                });
            }
            return Ok(self.reply_meas(m));
        }
        // A running job starts over with the new configuration: a stopped one's kept
        // result no longer describes it.
        self.drop_kept(meas);
        // The log is of the old input: the new one gets its own.
        let other_input = matches!((&m.config.kind, &config.kind),
            (MeasKind::Spl { config: a }, MeasKind::Spl { config: b }) if a.input != b.input);
        m.config = config;
        if other_input {
            self.stop_job(meas);
            self.end_log(&m, NewLog::OtherInput);
        }
        m.grid_id = grid.map(|g| self.register_grid(g));
        // The log and the entity follow the new configuration before the job
        // starts, so a restarted meter reports against its new windows. A kind
        // change from a transfer drops its finding and delay first; the
        // measurement's own commit comes next, under the rev it names (one more
        // for each of those deletes), and a delay made with it after.
        self.ensure_spl_log(&m, old_leq.as_ref());
        let drops = match (self.delay_of(meas).is_some(), &m.config.kind) {
            (true, MeasKind::Transfer { .. }) | (false, _) => 0,
            (true, _) => 1 + u64::from(self.store.state().delay_finding(meas).is_some()),
        };
        m.config_rev = Rev(self.store.rev().0 + 1 + drops);
        if m.running && self.stream.is_some() {
            self.stop_job(meas);
            if let Some(g) = self.start_job(&m)? {
                m.grid_id = Some(self.register_grid(g));
            }
        }
        self.commit_meas_with_delay(m, None)?;
        // Its grid may have changed: the sets' curves follow it.
        self.eq_refresh(meas);
        Ok(ReplyBody::Measurement(self.meas(meas)?.clone()))
    }

    /// `meas.start`: its job runs while a stream is open.
    pub(super) fn meas_start(&mut self, meas: MeasId) -> Result<Measurement, ProtoError> {
        let mut m = self.meas(meas)?.clone();
        not_a_sweep(&m)?;
        if !m.running
            && self.stream.is_some()
            && let Some(g) = self.start_job(&m)?
        {
            m.grid_id = Some(self.register_grid(g));
        }
        m.running = true;
        self.commit(Change::Measurement(Patch::Set(m.clone())));
        self.resume_walks();
        Ok(self.meas(meas)?.clone())
    }
}

/// Refuses a curve setting on a measurement whose curves have no phase or coherence: only a
/// transfer measurement's live curve carries both.
fn only_transfer(m: &Measurement, what: &str) -> Result<(), ProtoError> {
    match m.config.kind {
        MeasKind::Transfer { .. } => Ok(()),
        _ => Err(invalid(format!(
            "{}: a {what} is a transfer measurement's",
            m.config.name
        ))),
    }
}
