//! `sweep.run`: a run of a sweep measurement (`docs/design/sweep-distortion.md`), with the
//! settings the measurement holds; its result is a sweep trace the measurement owns.
//!
//! A run plays under the stimulus lease like firing does: the caller must hold the lease
//! and have armed the measurement's generator (`gen.arm` of it). The recorder job is attached to the capture fan-out before
//! the sweep train is handed to the output, so the recording starts no later than the first
//! sweep can arrive. While the train plays the generator is `firing`; once the recording is
//! in, the output is silenced and the generator disarmed — a sweep is one shot, and the
//! operator arms again for the next — and the analysis runs on its own thread. Anything
//! that stops the stimulus or the stream — `gen.stop`, `gen.release`, a forced takeover,
//! lease expiry, stream close or reopen, `file.load` — aborts the run and discards its
//! audio.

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
use crate::util::{internal, invalid, refused, wall_ns};
use ac2_audio::Slot;
use ac2_proto::model::DynamicsFailure;
use ac2_proto::model::TraceOwner;
use ac2_proto::units::MeasId;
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
        self.lease_check(client, token)?;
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
        let level = req.level;
        if !level.0.is_finite() {
            return Err(invalid("level must be finite"));
        }
        if level.0 > self.s.ceiling_dbfs {
            return Err(refused(format!(
                "{:.1} dBFS is above the global maximum {:.1} dBFS",
                level.0, self.s.ceiling_dbfs
            )));
        }
        if self.sweep.is_some() {
            return Err(refused("a sweep is already running"));
        }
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
            req.measurement_inputs.clone_from(&p.inputs);
        }
        req.check_inputs().map_err(|e| invalid(e.to_string()))?;
        let reference = req.reference_input;
        // A remote measured input is read from the joined feed, whose columns start with
        // this rig's own, so the reference keeps its local column.
        let joined = self.job_map(rt, &req.measurement_inputs, false)?;
        let map = joined.as_deref().unwrap_or(&rt.input_map);
        let idx = |map: &[u16], input: u16, what: &str| {
            block_index(map, input).ok_or_else(|| {
                invalid(format!(
                    "{what} input {} is not captured by the stream",
                    input + 1
                ))
            })
        };
        let ref_idx = idx(&rt.input_map, reference, "reference")?;
        let mic_idx = req
            .measurement_inputs
            .iter()
            .map(|&m| idx(map, m, "measurement"))
            .collect::<Result<Vec<_>, _>>()?;
        let remote = self
            .clock_placed(&req.measurement_inputs)?
            .into_iter()
            .map(|(ch, name)| idx(map, ch, "measurement").map(|i| (i, name)))
            .collect::<Result<Vec<_>, _>>()?;
        // The names are checked before anything plays.
        let (names, positions): (Vec<String>, Vec<Option<_>>) = match walk {
            Some(ref p) => (
                p.names.clone(),
                p.positions.iter().cloned().map(Some).collect(),
            ),
            None => (
                self.sweep_trace_names(&name, &req.measurement_inputs),
                vec![None; req.measurement_inputs.len()],
            ),
        };
        for n in &names {
            meta::check_edit(n, None).map_err(invalid)?;
        }
        let walk = walk.map(|p| p.at);
        if req.outputs.is_empty() {
            return Err(invalid("no output channels"));
        }
        for (i, o) in req.outputs.iter().enumerate() {
            if req.outputs[..i].contains(o) {
                return Err(invalid(format!("output {o} listed twice")));
            }
            if *o >= rt.output_channels {
                return Err(invalid(format!(
                    "output {o} is not an output of the stream"
                )));
            }
        }
        self.check_loopback_claimed(&req.outputs, reference)?;
        if !(1..=SweepConfig::MAX_REPEATS).contains(&req.repeats) {
            return Err(invalid(format!(
                "repeats must be 1 … {}",
                SweepConfig::MAX_REPEATS
            )));
        }
        let fs = f64::from(rt.sample_rate);
        let (spec, timing) = sweep::spec(
            req.sweep,
            level.0,
            req.gate,
            req.tail,
            req.lf_harmonics,
            req.resolution,
            fs,
        )?;
        let sweeps = (0..req.repeats)
            .map(|_| {
                CoreGenerator::new(&GeneratorConfig {
                    signal: CoreSignal::Ess(timing.emitted),
                    sample_rate: fs,
                    seed: 0,
                    band: CoreBandLimit::NONE,
                    level_dbfs: level.0,
                    ceiling_dbfs: self.s.ceiling_dbfs,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(gen_err)?;
        let crest = sweeps.first().map_or(1.0, CoreGenerator::crest_factor);
        if !self.s.max_level.admits_peak(dbfs_to_rms(level.0) * crest) {
            return Err(refused("the sweep's peak would exceed the output limit"));
        }

        // The recorder first: it must hear the first sweep from its first sample.
        let id = self.ids.sweep();
        let lead = (sweep::LEAD_S * fs).round() as usize;
        let period = timing.period_samples(fs);
        let total = lead + usize::from(req.repeats) * period;
        let mut recorder = jobs::sweep::Recorder::new(
            id,
            ref_idx,
            mic_idx,
            total,
            lead,
            period,
            req.repeats,
            self.s.to_self.clone(),
        );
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
        let deadline = Instant::now() + self.s.lease_expiry;
        if let Some(l) = &mut self.out.lease {
            l.deadline = deadline;
        }
        let Some(rt) = self.stream.as_mut() else {
            return Err(refused("no open stream to play into"));
        };
        let play = (|| {
            rt.set_routes(&Plays::run_routes(&req.outputs))?;
            let train =
                SweepTrain::new(sweeps, timing.sweep_samples(), timing.post_roll_samples(fs));
            let generation = rt
                .gen_handle
                .set_source(
                    Slot::FIRST,
                    Box::new(train),
                    crate::stimulus::fixed_level(level.0, crest),
                )
                .map_err(|e| internal(e.to_string()))?;
            super::generator::start_output(&mut rt.gen_handle, generation, deadline)
                .map(|starts| (starts, generation))
        })();
        let generation = match play {
            Ok((starts, generation)) => {
                if starts {
                    self.generator_edge(crate::jobs::finder::GeneratorEdge::Started);
                }
                generation
            }
            Err(e) => {
                rt.fanout.detach(fid);
                drop(job);
                self.stop_output();
                return Err(e);
            }
        };
        // The train is no level-controlled generator: a later fire builds its own source.
        self.out.level = None;
        self.out.source = None;
        self.out.tone_ctl = None;
        self.out.generation = Some(generation);
        #[cfg(feature = "fault-injection")]
        self.overtake_fault();

        let mut g = self.generator.clone();
        g.firing = true;
        g.plays = Some(Plays::Run {
            level,
            outputs: req.outputs.clone(),
            carrier: None,
        });
        self.audit(&mut g, GenAction::Fire, Some(client));
        self.commit_gen(g);

        let run = SweepRun {
            id,
            meas,
            owner: client.id().clone(),
            name,
            reference_input: reference,
            measurement_inputs: req.measurement_inputs.clone(),
            outputs: req.outputs,
            level,
            sweep: req.sweep,
            sweep_duration: Seconds(timing.plan.duration_s()),
            post_roll: Seconds(timing.post_roll_samples(fs) as f64 / fs),
            repeats: req.repeats,
            gate: req.gate,
            lf_harmonics: req.lf_harmonics,
            resolution: req.resolution,
            status: SweepStatus::Playing { repeat: 1 },
            started_at: WallNs(wall_ns()),
        };
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "sweep {} by {}: {} × {:.2} s at {:.1} dBFS on out {:?}, inputs {:?} re {}",
            id.0,
            client.id().0,
            run.repeats,
            run.sweep_duration.0,
            level.0,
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
            .map(|(&input, (name, position))| SweepInput {
                name,
                position,
                mic: self
                    .cal_and_mic(input)
                    .1
                    .map(|m| ac2_proto::model::MicState { curve: None, ..m }),
                mic_curve: self.input_after_capture(input),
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
            walk,
        });
        Ok(ReplyBody::Sweep(run))
    }

    /// The name of each input's trace: the run's name alone for one input; with several,
    /// the run's name and the input's (its mic, else the device's channel name, else
    /// `Input N`), so the traces of one play tell their mics apart.
    fn sweep_trace_names(&self, run: &str, inputs: &[u16]) -> Vec<String> {
        if inputs.len() < 2 {
            return inputs.iter().map(|_| run.to_owned()).collect();
        }
        inputs
            .iter()
            .map(|&i| format!("{run} · {}", self.input_name(i)))
            .collect()
    }

    /// Input `i` by name: its mic, else the device's channel name, else `Input N`; another
    /// rig's input as every client names it (`MM1 34804 · pupu in 5`).
    pub(super) fn input_name(&self, i: u16) -> String {
        if let Some(r) = self.remote_input(i) {
            let st = self.store.state();
            let mic = ac2_proto::cal::stream_input(st, i)
                .setup
                .and_then(|s| s.mic().map(str::to_owned));
            let rig = ac2_proto::model::rig_name(&st.remote, r);
            return ac2_proto::model::remote_name(&rig, r.channel, mic.as_deref());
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

    /// Ends the sweep or dynamics run in progress without a result: its recorder stops,
    /// its audio is discarded. The caller stops the output itself (it is stopping it
    /// anyway).
    pub(super) fn abort_runs(&mut self, reason: SweepFailure, msg: &str) {
        let dynamics = match reason {
            SweepFailure::LeaseExpired => DynamicsFailure::LeaseExpired,
            SweepFailure::StreamClosed => DynamicsFailure::StreamClosed,
            _ => DynamicsFailure::Stopped,
        };
        self.abort_dynamics(dynamics, msg);
        let Some(mut a) = self.sweep.take() else {
            return;
        };
        if let (Some(job), Some(rt)) = (a.job.take(), &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
        tracing::warn!("sweep {} aborted: {msg}", a.run.id.0);
        a.run.status = SweepStatus::Failed {
            reason,
            msg: msg.to_owned(),
        };
        self.commit(Change::Sweep(a.run));
    }

    fn active(&mut self, id: SweepId) -> Option<&mut ActiveSweep> {
        self.sweep.as_mut().filter(|s| s.run.id == id)
    }

    pub(super) fn sweep_progress(&mut self, id: SweepId, repeat: u8) {
        let Some(a) = self.active(id) else { return };
        match a.run.status {
            SweepStatus::Playing { repeat: r } if r < repeat => {
                a.run.status = SweepStatus::Playing { repeat };
                let run = a.run.clone();
                self.commit(Change::Sweep(run));
            }
            _ => {}
        }
    }

    /// The recording is in: the output is silenced, the generator disarmed (the lease stays
    /// with its holder) and the analysis starts.
    pub(super) fn sweep_recorded(&mut self, id: SweepId, result: Result<Recording, String>) {
        let Some(a) = self.active(id) else { return };
        let job = a.job.take();
        let spec = a.spec;
        let repeats = a.run.repeats;
        if let (Some(job), Some(rt)) = (job, &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
        // The train has played out: silence the source and disarm before the (longer)
        // analysis. Staying armed would leave a sweep source one Enter away from playing
        // again without the operator having armed it.
        self.stop_output();
        let mut g = self.generator.clone();
        if g.firing || g.armed {
            g.firing = false;
            g.armed = false;
            self.audit(&mut g, GenAction::Stop, None);
            self.commit_gen(g);
        }
        let rec = match result {
            Ok(r) => r,
            Err(msg) => {
                self.fail_sweep(SweepFailure::Dropout, msg);
                return;
            }
        };
        let Some(a) = self.active(id) else { return };
        a.run.status = SweepStatus::Analysing;
        let run = a.run.clone();
        self.commit(Change::Sweep(run));
        let to = self.s.to_self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("ac2d-sweep-analysis-{}", id.0))
            .spawn(move || {
                let result = sweep::analyse(&spec, &rec, repeats);
                let _ = to.send(ControlMsg::SweepAnalysed { id, result });
            });
        if let Err(e) = spawned {
            self.fail_sweep(
                SweepFailure::Analysis,
                format!("cannot start the analysis: {e}"),
            );
        }
    }

    /// Stores one trace per measurement input. One input's refused analysis fails the whole
    /// run, naming the input: a run that kept the other inputs would read as a complete set
    /// of positions when it is not.
    pub(super) fn sweep_analysed(
        &mut self,
        id: SweepId,
        results: Vec<Result<SweepAnalysis, SweepError>>,
    ) {
        let Some(active) = self.active(id) else {
            return;
        };
        let several = active.run.measurement_inputs.len() > 1;
        let inputs = active.run.measurement_inputs.clone();
        let mut analyses = Vec::with_capacity(results.len());
        for (input, r) in inputs.iter().zip(results) {
            match r {
                Ok(a) => analyses.push(a),
                Err(e) => {
                    let msg = if several && !matches!(e, SweepError::NoReference { .. }) {
                        format!("input {}: {e}", input + 1)
                    } else {
                        e.to_string()
                    };
                    self.fail_sweep(sweep::failure(&e), msg);
                    return;
                }
            }
        }
        if analyses.len() != inputs.len() {
            self.fail_sweep(
                SweepFailure::Analysis,
                "the analysis returned no result for every input".into(),
            );
            return;
        }
        let Some(active) = self.sweep.take() else {
            return;
        };
        let traces: Vec<_> = analyses
            .iter()
            .zip(inputs.iter().zip(&active.inputs))
            .map(|(a, (&input, si))| self.store_sweep_trace(&active, a, input, si))
            .collect();
        let mut run = active.run;
        run.status = SweepStatus::Done {
            traces: traces.clone(),
        };
        self.commit(Change::Sweep(run));
        if let Some(at) = &active.walk {
            self.walk_swept(at, &traces);
        }
    }

    /// The trace of one measurement input of a finished run.
    fn store_sweep_trace(
        &mut self,
        active: &ActiveSweep,
        a: &SweepAnalysis,
        input: u16,
        si: &SweepInput,
    ) -> ac2_proto::units::TraceId {
        let run = &active.run;
        let grid = sweep::grid(&active.spec);
        let (columns, data) = sweep::trace_data(a, run.resolution);
        let tid = self.traces.alloc();
        let t = TraceMeta {
            id: tid,
            edit: meta::new_edit(
                tid,
                si.name.clone(),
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
                level: run.level,
                repeats: run.repeats,
                lf_harmonics: run.lf_harmonics,
                reference_input: run.reference_input,
                measurement_input: input,
            },
            grid_id: grid.id(),
            delay: Seconds(a.arrival_s),
            depth: None,
            lf_window: None,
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
            "sweep {} input {} stored as trace {tid}: arrival {:.3} ms, reference {:+.1} dB{}",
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

    fn fail_sweep(&mut self, reason: SweepFailure, msg: String) {
        let Some(mut a) = self.sweep.take() else {
            return;
        };
        tracing::warn!("sweep {} failed: {msg}", a.run.id.0);
        a.run.status = SweepStatus::Failed { reason, msg };
        self.commit(Change::Sweep(a.run));
    }
}
