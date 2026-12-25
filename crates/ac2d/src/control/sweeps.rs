//! `sweep.run`: a run of a sweep measurement (`docs/design/sweep-distortion.md`), with the
//! settings the measurement holds; its result is a sweep trace the measurement owns.
//!
//! A run plays under the stimulus lease like firing does: the caller must hold the lease
//! and have armed the measurement's generator (`gen.arm` of it). The recorder job is attached to the capture fan-out before
//! the sweep train is handed to the output, so the recording starts no later than the first
//! sweep can arrive. A run of several levels plays one train: each level's sweeps, built at
//! that level, follow the level before after its silence, so the level changes only between
//! sweeps, where the output is silent, and every sweep starts from its own rising envelope.
//! While the train plays the generator is `firing`; each level's recording is analysed on
//! its own thread as soon as it is in, and its traces stored. Once the last level's
//! recording is in, the output is silenced and the generator disarmed — a sweep is one
//! shot, and the operator arms again for the next. Anything that stops the stimulus or the
//! stream — `gen.stop`, `gen.release`, a forced takeover, lease expiry, stream close or
//! reopen — or a level's dropout or refused analysis ends the run there: the levels
//! recorded before it are kept (their analyses finish first) and the run reads as
//! incomplete. A `file.load` discards what is not stored yet.

use std::time::Instant;

use super::gen_model::Plays;
use super::{
    ActiveSweep, CalState, Change, Control, ControlMsg, CoreBandLimit, CoreGenerator, CoreSignal,
    GenAction, GeneratorConfig, LeaseToken, MeasKind, ProtoError, Recording, ReplyBody, Seconds,
    SweepAnalysis, SweepConfig, SweepError, SweepFailure, SweepId, SweepInput, SweepRun,
    SweepStatus, SweepTrain, TraceKind, TraceMeta, TraceSource, WallNs, block_index, dbfs_to_rms,
    gen_err, jobs,
};
use crate::route::Peer;
use crate::sweep;
use crate::util::{check_outputs, internal, invalid, refused, wall_ns};
use ac2_proto::model::DynamicsFailure;
use ac2_proto::model::GenKey;
use ac2_proto::model::SweepInputKind;
use ac2_proto::model::TraceOwner;
use ac2_proto::units::Dbfs;
use ac2_proto::units::MeasId;
use ac2_scene::not_measured::{self, Stimulus};
use ac2_scene::remote_inputs::StreamInputNames;
use ac2_traces::meta;

impl Control {
    pub(super) fn sweep_run(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        meas: MeasId,
        name: Option<String>,
    ) -> Result<ReplyBody, ProtoError> {
        self.check_lease(Instant::now());
        let lease = self.lease_check(client, token)?;
        let m = self.meas(meas)?;
        let MeasKind::Sweep { config } = &m.config.kind else {
            return Err(invalid(format!(
                "{} is not a sweep measurement",
                m.config.name
            )));
        };
        let mut req: SweepConfig = config.clone();
        let meas_name = m.config.name.clone();
        let number = self.next_run_number(meas);
        let name = name.unwrap_or_else(|| format!("Run {number}"));
        meta::check_edit(&name, None).map_err(invalid)?;
        req.check_levels().map_err(|e| invalid(e.to_string()))?;
        // Every level is admitted before anything plays: a list with one level the output
        // would refuse plays none of it.
        if let Some((i, l)) = req
            .levels
            .iter()
            .enumerate()
            .find(|(_, l)| l.0 > self.s.max_level_dbfs)
        {
            return Err(refused(format!(
                "{}{:.1} dBFS is above the max level {:.1} dBFS",
                if req.levels.len() > 1 {
                    format!("level {}: ", i + 1)
                } else {
                    String::new()
                },
                l.0,
                self.s.max_level_dbfs
            )));
        }
        let top = req.top_level().0;
        if self.pending.detecting.is_some() {
            return Err(refused(
                "a loopback detection is playing its burst; sweep once it is done",
            ));
        }
        self.check_run_armed(meas, "sweep")?;
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to play into"));
        };
        // A sweep walk's run records the mics standing at its step, each trace named for its
        // point and mic; another run each input, named for its input when there are several.
        let walk = self.walk_sweep_plan(meas);
        if let Some(p) = &walk {
            if req.levels.len() > 1 {
                return Err(refused("a walk's sweep plays one level"));
            }
            req.measurement_inputs.clone_from(&p.inputs);
        }
        req.check_inputs().map_err(|e| invalid(e.to_string()))?;
        let reference = req.reference_input;
        // A remote measured input is read from the joined feed, whose columns start with
        // this rig's own, so the reference keeps its local column.
        // Crosstalk inputs are recorded as further columns after the measurement inputs.
        let recorded: Vec<u16> = req
            .measurement_inputs
            .iter()
            .chain(&req.crosstalk_inputs)
            .copied()
            .collect();
        let joined = self.job_map(rt, &recorded, false)?;
        let map = joined.as_deref().unwrap_or(&rt.input_map);
        let idx = |map: &[u16], input: u16, what: &str| {
            block_index(map, input).ok_or_else(|| self.not_captured(what, input))
        };
        let ref_idx = idx(&rt.input_map, reference, "reference")?;
        let role = |input: u16| {
            if req.crosstalk_inputs.contains(&input) {
                "crosstalk"
            } else {
                "measurement"
            }
        };
        let mic_idx = recorded
            .iter()
            .map(|&m| idx(map, m, role(m)))
            .collect::<Result<Vec<_>, _>>()?;
        let remote = self
            .clock_placed(&recorded)?
            .into_iter()
            .map(|(ch, name)| idx(map, ch, role(ch)).map(|i| (i, name)))
            .collect::<Result<Vec<_>, _>>()?;
        // The names are checked before anything plays.
        let (names, positions): (Vec<Vec<String>>, Vec<Option<_>>) = match walk {
            Some(ref p) => (
                p.names.iter().map(|n| vec![n.clone()]).collect(),
                p.positions.iter().cloned().map(Some).collect(),
            ),
            None => (
                self.sweep_trace_names(&name, &req.levels, &req.measurement_inputs),
                vec![None; req.measurement_inputs.len()],
            ),
        };
        for n in names.iter().flatten() {
            meta::check_edit(n, None).map_err(invalid)?;
        }
        let walk = walk.map(|p| p.at);
        check_outputs(&req.outputs, Some(rt.output_channels))?;
        self.check_reference_played(&req.outputs, reference)?;
        if !(1..=SweepConfig::MAX_REPEATS).contains(&req.repeats) {
            return Err(invalid(format!(
                "repeats must be 1 … {}",
                SweepConfig::MAX_REPEATS
            )));
        }
        let fs = f64::from(rt.sample_rate);
        let (spec, timing) = sweep::spec(
            req.sweep,
            req.levels[0].0,
            req.gate,
            req.tail,
            req.lf_harmonics,
            req.resolution,
            fs,
        )?;
        // Each sweep is built at its level, level after level: a sweep generator plays once.
        let sweeps = req
            .levels
            .iter()
            .flat_map(|l| std::iter::repeat_n(l.0, usize::from(req.repeats)))
            .map(|level_dbfs| {
                CoreGenerator::new(&GeneratorConfig {
                    signal: CoreSignal::Ess(timing.emitted),
                    sample_rate: fs,
                    seed: 0,
                    band: CoreBandLimit::NONE,
                    level_dbfs,
                    ceiling_dbfs: self.s.max_level_dbfs,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(gen_err)?;
        let crest = sweeps.first().map_or(1.0, CoreGenerator::crest_factor);
        if !self.s.peak_limit.admits_peak(dbfs_to_rms(top) * crest) {
            return Err(refused("the sweep's peak would exceed the output limit"));
        }
        let levels = u8::try_from(req.levels.len()).map_err(|_| invalid("too many levels"))?;

        // The recorder first: it must hear the first sweep from its first sample.
        let id = self.ids.sweep();
        let layout = jobs::sweep::Layout {
            lead: (sweep::LEAD_S * fs).round() as usize,
            period: timing.period_samples(fs),
            repeats: req.repeats,
            levels,
        };
        let mut recorder =
            jobs::sweep::Recorder::new(id, ref_idx, mic_idx, layout, self.s.to_self.clone());
        if joined.is_some() {
            // The joined feed hands on audio held back by the link offset, older than any
            // sample the train can reach: the recording starts where the capture stands
            // now, before the train is handed to the output.
            let from = rt.fanout.latest.load(std::sync::atomic::Ordering::Acquire);
            recorder = recorder.joined(from, remote);
        }
        let fid = self.ids.fanout();
        let (job, tx) = jobs::spawn(
            format!("ac2d-sweep-{}", id.0),
            self.job_env(rt),
            fid,
            Box::new(recorder),
        )
        .map_err(|e| internal(format!("cannot start the recorder: {e}")))?;
        if joined.is_some() {
            rt.fanout.attach_joined(fid, tx);
        } else {
            rt.fanout.attach(fid, tx);
        }

        // Then the train, under the lease gate like any stimulus.
        let key = GenKey::Meas { meas };
        let train = SweepTrain::new(sweeps, timing.sweep_samples(), timing.post_roll_samples(fs));
        if let Err(e) = self.play_run(
            key,
            lease,
            &req.outputs,
            Box::new(train),
            // The loudest level is what the output plays at most.
            crate::stimulus::fixed_level(top, crest),
        ) {
            if let Some(rt) = &self.stream {
                rt.fanout.detach(fid);
            }
            drop(job);
            return Err(e);
        }

        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = true;
            v.fired_by = Some(lease);
            v.detached = None;
            v.plays = Plays::Run {
                level: ac2_proto::units::Dbfs(top),
                outputs: req.outputs.clone(),
                carrier: None,
            };
        }
        self.audit(&mut g, GenAction::Fire, Some(client), Some(key));
        self.commit_gen(g);

        let run = SweepRun {
            id,
            meas,
            owner: client.id().clone(),
            name,
            reference_input: reference,
            measurement_inputs: req.measurement_inputs.clone(),
            crosstalk_inputs: req.crosstalk_inputs.clone(),
            outputs: req.outputs,
            levels: req.levels,
            sweep: req.sweep,
            sweep_duration: Seconds(timing.plan.duration_s()),
            post_roll: Seconds(timing.post_roll_samples(fs) as f64 / fs),
            repeats: req.repeats,
            gate: req.gate,
            lf_harmonics: req.lf_harmonics,
            resolution: req.resolution,
            status: SweepStatus::Playing {
                level: 1,
                repeat: 1,
            },
            started_at: WallNs(wall_ns()),
            clocks_lost: None,
        };
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "sweep {} by {}: {} × {:.2} s at {:?} dBFS on out {:?}, inputs {:?} re {}",
            id.0,
            client.id().0,
            run.repeats,
            run.sweep_duration.0,
            run.levels.iter().map(|l| l.0).collect::<Vec<_>>(),
            run.outputs.iter().map(|o| o + 1).collect::<Vec<_>>(),
            run.measurement_inputs
                .iter()
                .map(|i| i + 1)
                .collect::<Vec<_>>(),
            reference + 1
        );
        self.commit(Change::Sweep(run.clone()));
        // The sweep analysis works on the raw recordings: no curve is in its columns. Each
        // input's active curve still applies to everything measured through it, so its
        // trace gets it after capture (a display edit, normalised as the live jobs do).
        let inputs = run
            .measurement_inputs
            .iter()
            .zip(names.into_iter().zip(positions))
            .map(|(&input, (names, position))| SweepInput {
                names,
                input_name: self.input_name(input),
                kind: self.input_kind(input),
                position,
                mic: self
                    .cal_and_mic(input)
                    .1
                    .map(|m| ac2_proto::model::MicState { curve: None, ..m }),
                mic_curve: self.input_after_capture(input),
            })
            .collect();
        let crosstalk = run
            .crosstalk_inputs
            .iter()
            .map(|&input| {
                let curve = self.input_after_capture(input).map(|(_, k)| k);
                (input, self.input_name(input), curve)
            })
            .collect();
        self.sweep = Some(ActiveSweep {
            run: run.clone(),
            meas_name,
            number,
            spec,
            job: Some(job),
            epoch: self.epoch(),
            inputs,
            crosstalk,
            walk,
            analysing: 0,
            stored: Vec::new(),
            ended: None,
        });
        Ok(ReplyBody::Sweep(run))
    }

    /// The name of each input's trace at each level (by input, then level): the run's name,
    /// with several levels the level's (`Run 1 · −40.0 dBFS`), with several inputs then the
    /// input's (its mic, else the device's channel name, else `Input N`), so the traces of
    /// one run tell their levels and mics apart.
    fn sweep_trace_names(&self, run: &str, levels: &[Dbfs], inputs: &[u16]) -> Vec<Vec<String>> {
        inputs
            .iter()
            .map(|&i| {
                let input = (inputs.len() > 1).then(|| self.input_name(i));
                levels
                    .iter()
                    .map(|l| {
                        let level = (levels.len() > 1).then(|| ac2_scene::format::dbfs(l.0));
                        [Some(run.to_owned()), level, input.clone()]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ")
                    })
                    .collect()
            })
            .collect()
    }

    /// Input `i`'s kind for a sweep trace: a mic unless declared otherwise (an undeclared
    /// input reads as an uncalibrated mic everywhere).
    pub(super) fn input_kind(&self, i: u16) -> SweepInputKind {
        match ac2_proto::cal::stream_input(self.store.state(), i)
            .setup
            .map(|s| &s.kind)
        {
            None | Some(ac2_proto::model::InputKind::Mic { .. }) => SweepInputKind::Mic,
            Some(_) => SweepInputKind::Line,
        }
    }

    /// Input `i` by name: its mic, else the device's channel name, else `Input N`; an output
    /// source `out N`; another rig's input as every client names it (`MM1 34804 · pupu in 5`).
    pub(super) fn input_name(&self, i: u16) -> String {
        if let Some(r) = self.remote_input(i) {
            let st = self.store.state();
            let mic = ac2_proto::cal::stream_input(st, i)
                .setup
                .and_then(|s| s.mic().map(str::to_owned));
            let rig = ac2_proto::model::rig_name(&st.remote, r);
            return ac2_proto::model::remote_name(&rig, r.channel, mic.as_deref());
        }
        // An output source passes no converter or capsule: it has no mic nor device name.
        if let Some(n) = ac2_proto::model::output_source(i) {
            return ac2_scene::meter::output_source_name(n);
        }
        let device = self
            .stream
            .as_ref()
            .map_or_else(Vec::new, |rt| self.input_channel_names(rt));
        let mic = ac2_proto::cal::input_setup(&self.store.state().inputs, i)
            .mic()
            .map(str::to_owned);
        [mic, device.get(usize::from(i)).cloned()]
            .into_iter()
            .flatten()
            .map(|s| s.trim().to_owned())
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Input {}", i + 1))
    }

    /// The refusal of a run or job whose `role` (may be empty) reads stream channel `input`,
    /// which the stream does not capture.
    pub(super) fn not_captured(&self, role: &str, input: u16) -> ProtoError {
        let live = Some(&self.store.state().remote);
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&self.remote_inputs, live);
        invalid(names.not_captured(role, input, "the stream"))
    }

    /// Ends every sweep, dynamics or level-steps run under way (a level-steps run keeps its
    /// finished steps): its recorder stops, its
    /// audio is discarded. The caller stops the output itself (it is stopping it anyway).
    pub(super) fn abort_runs(&mut self, reason: SweepFailure, msg: &str) {
        self.abort_dynamics(dynamics_failure(reason), msg);
        self.abort_level_steps(reason, msg);
        self.abort_sweep(reason, msg);
    }

    /// Ends measurement `meas`'s run, if one is under way, as [`Self::abort_runs`] does;
    /// another measurement's run goes on.
    pub(super) fn abort_run(&mut self, meas: MeasId, reason: SweepFailure, msg: &str) {
        if self.dynamics.as_ref().is_some_and(|d| d.run.meas == meas) {
            self.abort_dynamics(dynamics_failure(reason), msg);
        }
        if self
            .level_steps
            .as_ref()
            .is_some_and(|d| d.run.meas == meas)
        {
            self.abort_level_steps(reason, msg);
        }
        if self.sweep.as_ref().is_some_and(|s| s.run.meas == meas) {
            self.abort_sweep(reason, msg);
        }
    }

    fn abort_sweep(&mut self, reason: SweepFailure, msg: &str) {
        let Some(a) = self.sweep.as_ref() else {
            return;
        };
        tracing::warn!("sweep {} aborted: {msg}", a.run.id.0);
        self.end_sweep(reason, msg.to_owned());
    }

    /// Drops the run under way with what it has not stored yet: a session load replaces
    /// every trace, so a level analysed after it would land in a session it was not played
    /// for.
    pub(super) fn discard_sweep(&mut self, msg: &str) {
        self.abort_sweep(SweepFailure::Stopped, msg);
        if let Some(mut a) = self.sweep.take() {
            a.run.status = SweepStatus::Failed {
                reason: SweepFailure::Stopped,
                msg: msg.to_owned(),
                traces: Vec::new(),
            };
            self.commit(Change::Sweep(a.run));
        }
    }

    /// The run ends before its last level: the recorder stops and the audio of the level
    /// under way is discarded. The levels already recorded are kept: the run ends once
    /// their analyses are in. Returns whether the train was still playing, which the
    /// caller stops unless it is stopping it anyway.
    fn end_sweep(&mut self, reason: SweepFailure, msg: String) -> bool {
        let Some(a) = self.sweep.as_mut() else {
            return false;
        };
        if a.ended.is_some() {
            return false;
        }
        let job = a.job.take();
        let playing = job.is_some();
        a.ended = Some((reason, msg));
        if let (Some(job), Some(rt)) = (job, &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
        if a.analysing > 0 && !matches!(a.run.status, SweepStatus::Analysing) {
            a.run.status = SweepStatus::Analysing;
            let run = a.run.clone();
            self.commit(Change::Sweep(run));
        }
        self.settle_sweep();
        playing
    }

    fn active(&mut self, id: SweepId) -> Option<&mut ActiveSweep> {
        self.sweep.as_mut().filter(|s| s.run.id == id)
    }

    pub(super) fn sweep_progress(&mut self, id: SweepId, level: u8, repeat: u8) {
        let Some(a) = self.active(id) else { return };
        match a.run.status {
            SweepStatus::Playing {
                level: l,
                repeat: r,
            } if (l, r) < (level, repeat) && a.ended.is_none() => {
                a.run.status = SweepStatus::Playing { level, repeat };
                let run = a.run.clone();
                self.commit(Change::Sweep(run));
            }
            _ => {}
        }
    }

    /// Level `level`'s recording is in: its analysis starts. After the last level the
    /// output is silenced and the generator disarmed (the lease stays with its holder).
    pub(super) fn sweep_recorded(
        &mut self,
        id: SweepId,
        level: u8,
        result: Result<Recording, String>,
    ) {
        let Some(a) = self.active(id) else { return };
        if a.ended.is_some() {
            return;
        }
        let last = usize::from(level) >= a.run.levels.len();
        let meas = a.run.meas;
        let rec = match result {
            Ok(r) => r,
            Err(msg) => {
                // Staying armed would leave a sweep source one Enter away from playing
                // again without the operator having armed it.
                if self.end_sweep(SweepFailure::Dropout, self.at_level(level, msg)) {
                    self.end_run_voice(GenKey::Meas { meas });
                }
                return;
            }
        };
        let Some(a) = self.active(id) else { return };
        let spec = ac2_core::sweep::SweepSpec {
            level_dbfs: a.run.levels[usize::from(level - 1)].0,
            ..a.spec
        };
        let repeats = a.run.repeats;
        let crosstalk = a.run.crosstalk_inputs.len();
        a.analysing += 1;
        if last {
            let job = a.job.take();
            a.run.status = SweepStatus::Analysing;
            let run = a.run.clone();
            if let (Some(job), Some(rt)) = (job, &self.stream) {
                rt.fanout.detach(job.fanout_id);
            }
            // The train has played out: silence the source and disarm before the (longer)
            // analysis.
            self.end_run_voice(GenKey::Meas { meas });
            self.commit(Change::Sweep(run));
        }
        let to = self.s.to_self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("ac2d-sweep-analysis-{}-{level}", id.0))
            .spawn(move || {
                let result = sweep::analyse(&spec, &rec, repeats, crosstalk);
                let _ = to.send(ControlMsg::SweepAnalysed { id, level, result });
            });
        if let Err(e) = spawned {
            if let Some(a) = self.active(id) {
                a.analysing -= 1;
            }
            let msg = self.at_level(level, format!("cannot start the analysis: {e}"));
            if self.end_sweep(SweepFailure::Analysis, msg) {
                self.end_run_voice(GenKey::Meas { meas });
            }
        }
    }

    /// `msg` about level `level` of the run under way, naming the level when it has several.
    fn at_level(&self, level: u8, msg: String) -> String {
        match self.sweep.as_ref().map(|a| &a.run.levels) {
            Some(ls) if ls.len() > 1 => format!(
                "level {level} ({}): {msg}",
                ac2_scene::format::dbfs(ls[usize::from(level - 1)].0)
            ),
            _ => msg,
        }
    }

    /// Stores level `level`'s traces, one per measurement input, each crosstalk input a
    /// curve on the one measurement input's trace. One input's refused analysis refuses the
    /// level, naming the input: a level that kept the other inputs would read as a complete
    /// set of positions when it is not. A refused level ends the run there; the levels
    /// stored before it are kept. A silent crosstalk input is no refusal: it reads below its
    /// floor.
    pub(super) fn sweep_analysed(&mut self, id: SweepId, level: u8, analysed: sweep::Analysed) {
        let sweep::Analysed {
            driven: results,
            crosstalk: xt_results,
        } = analysed;
        let titles: Vec<String> = self
            .sweep
            .as_ref()
            .filter(|a| a.run.id == id)
            .map(|a| {
                a.run
                    .measurement_inputs
                    .iter()
                    .zip(&a.inputs)
                    .map(|(&i, si)| {
                        not_measured::input_title(&si.input_name, self.remote_input(i).is_some())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let st = self.store.state();
        let (open, live) = (st.stream.open.clone(), st.remote.clone());
        let remote = open.map_or_else(Vec::new, |o| o.config.remote_inputs);
        let names = StreamInputNames::new(&remote, Some(&live));
        let Some(active) = self.active(id) else {
            return;
        };
        active.analysing = active.analysing.saturating_sub(1);
        let several = active.run.measurement_inputs.len() > 1;
        let inputs = active.run.measurement_inputs.clone();
        let meas = active.run.meas;
        let mut analyses = Vec::with_capacity(results.len());
        let mut refused = None;
        // The level is not measured only when no measured input carries the sweep above its
        // noise: one that does makes it a measurement, and the others are stored as read.
        let no_sweep = |r: &Result<SweepAnalysis, SweepError>| match r {
            Ok(a) => !a.carries_sweep,
            Err(e) => matches!(e, SweepError::NoSignal),
        };
        if !results.is_empty() && results.iter().all(no_sweep) {
            refused = Some((
                SweepFailure::NoStimulus,
                not_measured::text(&titles, &Stimulus::Sweep),
            ));
        }
        for (input, r) in inputs.iter().zip(results) {
            if refused.is_some() {
                break;
            }
            match r {
                Ok(a) => analyses.push(a),
                Err(e) => {
                    let msg = if several && !matches!(e, SweepError::NoReference { .. }) {
                        format!("{}: {e}", names.words(*input))
                    } else {
                        e.to_string()
                    };
                    refused = Some((sweep::failure(&e), msg));
                    break;
                }
            }
        }
        if refused.is_none() && analyses.len() != inputs.len() {
            refused = Some((
                SweepFailure::Analysis,
                "the analysis returned no result for every input".into(),
            ));
        }
        let mut crosstalk = Vec::with_capacity(xt_results.len());
        let mut xt_clipped = false;
        if refused.is_none() {
            let grid = sweep::grid(&active.spec);
            for ((input, name, curve), r) in active.crosstalk.iter().zip(xt_results) {
                match r {
                    Ok(x) => {
                        xt_clipped |= x.clipped;
                        let mut x = sweep::crosstalk_curve(*input, name.clone(), &x);
                        // The trace's mic curve is the measurement input's: this input's own
                        // has no place on the trace, so its share of the ratio is taken here.
                        if let Some(k) = curve {
                            ac2_traces::mic::correct_undriven(&grid, &mut x.curve, k);
                        }
                        crosstalk.push(x);
                    }
                    Err(e) => {
                        let msg = format!("crosstalk {}: {e}", names.words(*input));
                        refused = Some((sweep::failure(&e), msg));
                        break;
                    }
                }
            }
            if refused.is_none() && crosstalk.len() != active.crosstalk.len() {
                refused = Some((
                    SweepFailure::Analysis,
                    "the analysis returned no result for every crosstalk input".into(),
                ));
            }
        }
        if let Some((reason, msg)) = refused {
            let msg = self.at_level(level, msg);
            if self.end_sweep(reason, msg) {
                self.end_run_voice(GenKey::Meas { meas });
            }
            self.settle_sweep();
            return;
        }
        let Some(active) = self.sweep.take() else {
            return;
        };
        let traces: Vec<_> = analyses
            .iter()
            .zip(inputs.iter().zip(&active.inputs))
            .map(|(a, (&input, si))| {
                // Crosstalk inputs need exactly one measurement input: its trace is this one.
                let xt = (crosstalk.clone(), xt_clipped);
                self.store_sweep_trace(&active, level, a, xt, input, si)
            })
            .collect();
        let mut active = active;
        active.stored.push((level, traces));
        self.sweep = Some(active);
        self.settle_sweep();
    }

    /// Ends the run once nothing of it is under way: every level stored, or the run ended
    /// early and the analyses of the levels recorded before are in.
    fn settle_sweep(&mut self) {
        let Some(a) = self.sweep.as_ref() else {
            return;
        };
        let complete = a.stored.len() == a.run.levels.len();
        if a.analysing > 0 || (!complete && a.ended.is_none()) {
            return;
        }
        let Some(mut active) = self.sweep.take() else {
            return;
        };
        active.stored.sort_by_key(|(level, _)| *level);
        let traces: Vec<_> = std::mem::take(&mut active.stored)
            .into_iter()
            .flat_map(|(_, t)| t)
            .collect();
        let mut run = active.run;
        match active.ended {
            Some((reason, msg)) if !complete => {
                tracing::warn!(
                    "sweep {} incomplete, {} trace(s) kept: {msg}",
                    run.id.0,
                    traces.len()
                );
                run.status = SweepStatus::Failed {
                    reason,
                    msg,
                    traces,
                };
                self.commit(Change::Sweep(run));
            }
            _ => {
                run.status = SweepStatus::Done {
                    traces: traces.clone(),
                };
                self.commit(Change::Sweep(run));
                if let Some(at) = &active.walk {
                    self.walk_swept(at, &traces);
                }
            }
        }
    }

    /// The trace of one measurement input at level `level` (1-based) of a run.
    fn store_sweep_trace(
        &mut self,
        active: &ActiveSweep,
        level: u8,
        a: &SweepAnalysis,
        (crosstalk, crosstalk_clipped): (Vec<ac2_proto::model::CrosstalkCurve>, bool),
        input: u16,
        si: &SweepInput,
    ) -> ac2_proto::units::TraceId {
        let run = &active.run;
        let at = usize::from(level - 1);
        let grid = sweep::grid(&active.spec);
        let (columns, data) = sweep::trace_data(a, run.resolution, crosstalk, crosstalk_clipped);
        let tid = self.traces.alloc();
        let t = TraceMeta {
            id: tid,
            edit: meta::new_edit(
                tid,
                si.names[at].clone(),
                None,
                TraceOwner::Meas { meas: run.meas },
            ),
            kind: TraceKind::Sweep,
            source: TraceSource::Sweep {
                meas: run.meas,
                meas_name: active.meas_name.clone(),
                run: run.id,
                number: active.number,
                epoch: active.epoch,
                sweep: run.sweep,
                level: run.levels[at],
                repeats: run.repeats,
                lf_harmonics: run.lf_harmonics,
                reference_input: run.reference_input,
                measurement_input: input,
                input_name: si.input_name.clone(),
                input_kind: si.kind,
            },
            grid_id: grid.id(),
            delay: Seconds(a.arrival_s),
            depth: None,
            lf_window: None,
            spectrum: None,
            // A ratio of two inputs: no calibration applies.
            cal: CalState::Uncalibrated,
            mic: si.mic.clone(),
            mic_curve: si.mic_curve.as_ref().map(|(m, _)| m.clone()),
            created_at: WallNs(wall_ns()),
            eq_in: self.eq_in_live(run.meas),
            position: si.position.clone(),
            captured_unsettled: false,
            superseded: false,
        };
        tracing::info!(
            "sweep {} level {level} input {} stored as trace {tid}: arrival {:.3} ms, reference {:+.1} dB{}",
            run.id.0,
            input + 1,
            a.arrival_s * 1000.0,
            a.reference_db,
            if a.clipped { ", CLIPPED" } else { "" }
        );
        self.add_trace(
            t,
            grid,
            columns,
            Some(data),
            None,
            si.mic_curve.as_ref().map(|(_, k)| k.clone()),
        );
        tid
    }
}

fn dynamics_failure(reason: SweepFailure) -> DynamicsFailure {
    match reason {
        SweepFailure::LeaseExpired => DynamicsFailure::LeaseExpired,
        SweepFailure::StreamClosed => DynamicsFailure::StreamClosed,
        _ => DynamicsFailure::Stopped,
    }
}
