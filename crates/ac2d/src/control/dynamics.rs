//! `dynamics.run`: a run of a dynamics measurement (`docs/design/dynamics.md`); its result
//! is one dynamics trace the measurement owns, holding every measured input.
//!
//! A run plays under the stimulus lease as a sweep does: the caller holds the lease and has
//! armed the measurement's generator. The job is attached to the capture fan-out before the programme is
//! handed to the output, so it hears the linearity check from its start. The job analyses
//! as the audio arrives and publishes the rests it finds recovered to the programme source;
//! once the last rest is in, the output is silenced, the generator disarmed, and the trace
//! stored. Anything that stops the stimulus or the stream aborts the run (with the
//! programme's fade-out) and discards it.
//!
//! The source counts its longest rests itself, so the run's length is bounded whatever the
//! job does; a job that has not finished a few seconds past that bound has lost the
//! programme, and the run fails rather than waiting for ever.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_core::dynamics::{
    self as core, DynamicsResult, Onset, Phase, Programme, ProgrammeConfig, Release,
};
use ac2_proto::model::{
    DynamicsData, DynamicsEdges, DynamicsFailure, DynamicsHarmonics, DynamicsInfo, DynamicsInput,
    DynamicsLevel, DynamicsOnset, DynamicsOvershoot, DynamicsPhase, DynamicsRow, DynamicsRun,
    DynamicsStatus, DynamicsStep, DynamicsThump, DynamicsTime, DynamicsWindows, SweepFailure,
};
use ac2_proto::units::{Db, Dbfs, DynamicsId, Hz, MeasId, TraceId};

use super::gen_model::Plays;
use super::runs::{Asked, Fire, RunKind};
use super::{
    Change, Control, CoreBandLimit, CoreGenerator, CoreSignal, CoreSource, GeneratorConfig,
    LeaseToken, MeasKind, ProtoError, ReplyBody, Seconds, StreamEpoch, TraceKind, TraceSource,
    WallNs, gen_err, jobs,
};
use crate::jobs::JobHandle;
use crate::route::Peer;
use crate::util::{invalid, refused, wall_ns};

/// How long past the programme's longest run the job may take to see its end: the capture
/// latency and the analysis of the last rest, with room to spare.
const FINISH_GRACE: Duration = Duration::from_secs(10);

pub(super) struct ActiveDynamics {
    pub(super) run: DynamicsRun,
    meas_name: String,
    number: u32,
    epoch: StreamEpoch,
    programme: Arc<Programme>,
    /// The job; gone once the run has ended.
    job: Option<JobHandle>,
    /// When the run has certainly played out.
    deadline: Instant,
    /// The measured inputs' names, in the run's order.
    input_names: Vec<String>,
}

fn onset(o: DynamicsOnset) -> Onset {
    match o {
        DynamicsOnset::Zero => Onset::Zero,
        DynamicsOnset::Peak => Onset::Peak,
    }
}

impl Control {
    pub(super) fn dynamics_table(&self, id: TraceId) -> Result<ReplyBody, ProtoError> {
        self.trace_meta(id)?;
        let d = self
            .traces
            .dynamics(id)
            .ok_or_else(|| invalid(format!("trace {id} is not a dynamics trace")))?;
        Ok(ReplyBody::DynamicsTable(Box::new(
            ac2_traces::dynamics::table(&d.info, &d.inputs),
        )))
    }

    pub(super) fn dynamics_envelope(
        &self,
        id: TraceId,
        input: u16,
        step: u32,
    ) -> Result<ReplyBody, ProtoError> {
        self.trace_meta(id)?;
        let d = self
            .traces
            .dynamics(id)
            .ok_or_else(|| invalid(format!("trace {id} is not a dynamics trace")))?;
        let e = d.envelope(input, step).map_err(invalid)?;
        Ok(ReplyBody::DynamicsEnvelope(Box::new(e)))
    }

    pub(super) fn dynamics_run(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        meas: MeasId,
        name: Option<String>,
        rests_from: Option<TraceId>,
    ) -> Result<ReplyBody, ProtoError> {
        let Asked {
            lease,
            config: req,
            meas_name,
            number,
            name,
        } = self.run_asked(client, token, meas, name, RunKind::Dynamics, |k| match k {
            MeasKind::Dynamics { config } => Some(config),
            _ => None,
        })?;
        req.check_inputs().map_err(invalid)?;
        self.check_run_free(meas, RunKind::Dynamics)?;
        let replay = match rests_from {
            None => None,
            Some(t) => {
                let d = self.traces.dynamics(t).ok_or_else(|| {
                    invalid(format!("trace {t} is not a dynamics trace to replay"))
                })?;
                Some(d.info.steps.iter().map(|s| s.rest.0).collect::<Vec<_>>())
            }
        };
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to play into"));
        };
        let fs = f64::from(rt.sample_rate);
        let programme = Programme::new(
            &ProgrammeConfig {
                carrier_hz: req.carrier.0,
                onset: onset(req.onset),
                pilot_dbfs: req.pilot.0,
                bursts_dbfs: req.bursts.iter().map(|b| b.0).collect(),
                durations_s: req.durations.iter().map(|d| d.0).collect(),
                rest_max_s: req.rest_max.0,
                replay_rests_s: replay,
            },
            fs,
        )
        .map_err(|e| invalid(e.to_string()))?;
        // Checked when it plays, against the maximum in force now, as a sweep's level is: a
        // measurement louder than the maximum is kept between the runs the maximum is raised for.
        let top = programme.highest_dbfs();
        self.check_max_level("", top)?;
        let mut take = self.run_inputs(
            rt,
            req.reference_input,
            &req.measurement_inputs,
            |_| "measured",
        )?;
        self.check_run_outputs(&req.outputs, req.reference_input)?;
        let programme = Arc::new(programme);
        let release = Release::new();
        let generator = CoreGenerator::new(&GeneratorConfig {
            signal: CoreSignal::Programme {
                programme: Arc::clone(&programme),
                release: release.clone(),
            },
            sample_rate: fs,
            seed: 0,
            band: CoreBandLimit::NONE,
            level_dbfs: top,
            ceiling_dbfs: self.s.max_level_dbfs,
        })
        .map_err(gen_err)?;
        self.check_run_peak(
            top,
            generator.crest_factor(),
            "the programme's peak would exceed the output limit",
        )?;

        let id = self.ids.dynamics();
        let analyser = core::Analyser::new(&programme, take.recorded.len());
        let titles = req
            .measurement_inputs
            .iter()
            .map(|&i| {
                let remote = self.remote_input(i).is_some();
                ac2_scene::not_measured::input_title(&self.input_name(i), remote)
            })
            .collect();
        let joined = take.joined;
        Self::take_from_now(&mut take, rt);
        let job = jobs::dynamics::Recorder::new(
            id,
            take,
            titles,
            analyser,
            release,
            self.s.to_self.clone(),
        );
        let carrier = Hz(programme.carrier_hz());
        let level = crate::stimulus::fixed_level(top, generator.crest_factor());
        let job = self.fire_run(Fire {
            kind: RunKind::Dynamics,
            id: id.0,
            meas,
            client,
            lease,
            job: Box::new(job),
            joined,
            source: Box::new(CoreSource(generator)),
            level,
            // The highest level is the generator's: what the output plays at its loudest.
            plays: Plays::Run {
                level: Dbfs(top),
                outputs: req.outputs.clone(),
                carrier: Some(carrier),
            },
        })?;

        let p_s = f64::from(programme.period) / fs;
        let longest = programme.longest_seconds();
        let steps = programme.steps() as u32;
        let run = DynamicsRun {
            id,
            meas,
            owner: client.id().clone(),
            name,
            reference_input: req.reference_input,
            measurement_inputs: req.measurement_inputs.clone(),
            outputs: req.outputs,
            carrier,
            onset: req.onset,
            pilot: req.pilot,
            bursts: req.bursts,
            durations: programme
                .burst_periods
                .iter()
                .map(|&n| Seconds(f64::from(n) * p_s))
                .collect(),
            rest_max: Seconds(f64::from(programme.rest_max_periods) * p_s),
            rests_from,
            longest: Seconds(longest),
            status: DynamicsStatus::Playing {
                step: 0,
                steps,
                phase: DynamicsPhase::Waiting,
            },
            started_at: WallNs(wall_ns()),
            clocks_lost: None,
        };
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "dynamics {} by {}: {steps} steps at {:.2} Hz up to {top:.1} dBFS on out {:?}, \
             inputs {:?} re {}, at most {longest:.0} s",
            id.0,
            client.id().0,
            carrier.0,
            run.outputs.iter().map(|o| o + 1).collect::<Vec<_>>(),
            run.measurement_inputs
                .iter()
                .map(|i| i + 1)
                .collect::<Vec<_>>(),
            run.reference_input + 1
        );
        self.commit(Change::Dynamics(run.clone()));
        let input_names = run
            .measurement_inputs
            .iter()
            .map(|&i| self.input_name(i))
            .collect();
        self.dynamics = Some(ActiveDynamics {
            run: run.clone(),
            meas_name,
            number,
            epoch: self.epoch(),
            programme,
            job: Some(job),
            deadline: Instant::now() + Duration::from_secs_f64(longest) + FINISH_GRACE,
            input_names,
        });
        Ok(ReplyBody::Dynamics(run))
    }

    fn active_dynamics(&mut self, id: DynamicsId) -> Option<&mut ActiveDynamics> {
        self.dynamics
            .as_mut()
            .filter(|d| d.run.id == id && d.run.active())
    }

    pub(super) fn dynamics_progress(&mut self, id: DynamicsId, phase: Phase) {
        let Some(a) = self.active_dynamics(id) else {
            return;
        };
        let DynamicsStatus::Playing { steps, .. } = a.run.status else {
            return;
        };
        let (step, phase) = match phase {
            Phase::Waiting => (0, DynamicsPhase::Waiting),
            Phase::Check => (0, DynamicsPhase::Check),
            Phase::Burst(n) => (n + 1, DynamicsPhase::Burst),
            Phase::Rest(n) => (n + 1, DynamicsPhase::Rest),
            // The result follows.
            Phase::Done => return,
        };
        a.run.status = DynamicsStatus::Playing { step, steps, phase };
        let run = a.run.clone();
        self.commit(Change::Dynamics(run));
    }

    /// The run has ended in the job: silence and disarm, then store its trace or its
    /// failure.
    pub(super) fn dynamics_done(
        &mut self,
        id: DynamicsId,
        result: Result<DynamicsResult, jobs::dynamics::Failure>,
    ) {
        if result.is_err() {
            self.lease_before_fault();
        }
        if self.active_dynamics(id).is_none() {
            return;
        }
        self.end_dynamics_output();
        let r = match result {
            Ok(r) => r,
            Err((reason, msg)) => {
                self.fail_dynamics(reason, msg);
                return;
            }
        };
        if self.dynamics.as_ref().is_some_and(|a| {
            r.inputs.len() != a.run.measurement_inputs.len() || r.steps.len() != a.programme.steps()
        }) {
            self.fail_dynamics(
                DynamicsFailure::Mismatch,
                "the analysis returned no result for every input and step".into(),
            );
            return;
        }
        // The slot holds only a run in progress: an ended run is in the state store, and a
        // slot left behind would refuse deleting its measurement.
        let Some(mut a) = self.dynamics.take() else {
            return;
        };
        let trace = self.store_dynamics_trace(&a, r);
        a.run.status = DynamicsStatus::Done { trace };
        self.commit(Change::Dynamics(a.run));
    }

    fn end_dynamics_output(&mut self) {
        if let Some(a) = self.dynamics.as_mut() {
            let (job, meas) = (a.job.take(), a.run.meas);
            self.end_run_output(meas, job);
        }
    }

    /// Fails a run whose job has not seen the programme's end well after it must have
    /// played out.
    pub(super) fn check_dynamics_deadline(&mut self, now: Instant) {
        let late = self
            .dynamics
            .as_ref()
            .is_some_and(|d| d.run.active() && d.deadline <= now);
        if late {
            self.end_dynamics_output();
            self.fail_dynamics(
                DynamicsFailure::Mismatch,
                "the programme played out but its end never reached the reference input".into(),
            );
        }
    }

    /// Ends the dynamics run in progress without a result. The caller stops the output.
    pub(super) fn abort_dynamics(&mut self, reason: SweepFailure, msg: &str) {
        let job = self.dynamics.as_mut().and_then(|a| a.job.take());
        self.end_run_job(job);
        let reason = match reason {
            SweepFailure::LeaseExpired => DynamicsFailure::LeaseExpired,
            SweepFailure::StreamClosed => DynamicsFailure::StreamClosed,
            _ => DynamicsFailure::Stopped,
        };
        self.fail_dynamics(reason, msg.to_owned());
    }

    fn fail_dynamics(&mut self, reason: DynamicsFailure, msg: String) {
        let Some(mut a) = self.dynamics.take() else {
            return;
        };
        tracing::warn!("dynamics {} failed: {msg}", a.run.id.0);
        a.run.status = DynamicsStatus::Failed { reason, msg };
        self.commit(Change::Dynamics(a.run));
    }

    fn store_dynamics_trace(&mut self, a: &ActiveDynamics, r: DynamicsResult) -> TraceId {
        let run = &a.run;
        let p = &a.programme;
        let fs = p.sample_rate;
        let data = DynamicsData {
            info: DynamicsInfo {
                sample_rate_hz: Hz(fs),
                carrier: run.carrier,
                period: p.period,
                onset: run.onset,
                pilot: run.pilot,
                bursts: run.bursts.clone(),
                durations: run.durations.clone(),
                rest_max: run.rest_max,
                replayed: run.rests_from.is_some(),
                reference_input: run.reference_input,
                steps: r
                    .steps
                    .iter()
                    .map(|s| DynamicsStep {
                        level: Dbfs(s.level_dbfs),
                        burst: Seconds(s.burst_samples as f64 / fs),
                        rest: Seconds(s.rest_samples as f64 / fs),
                        recovered: s.recovered,
                    })
                    .collect(),
            },
            inputs: r
                .inputs
                .iter()
                .zip(run.measurement_inputs.iter().zip(&a.input_names))
                .map(|(i, (&input, name))| DynamicsInput {
                    input,
                    name: name.clone(),
                    delay: i.delay_samples.map(|d| Seconds(d / fs)),
                    g0: i.g0_db.map(Db),
                    rows: i.rows.iter().map(row).collect(),
                })
                .collect(),
            envelopes: r
                .inputs
                .iter()
                .map(|i| i.envelopes.iter().map(|e| edges(e)).collect())
                .collect(),
        };
        let grid = ac2_traces::text::dynamics::grid(run.carrier);
        let tid = self.traces.alloc();
        let t = Self::run_trace(
            tid,
            run.name.clone(),
            run.meas,
            TraceKind::Dynamics,
            TraceSource::Dynamics {
                meas: run.meas,
                meas_name: a.meas_name.clone(),
                run: run.id,
                number: a.number,
                epoch: a.epoch,
            },
            grid.id(),
        );
        tracing::info!(
            "dynamics {} stored as trace {tid}: {} steps, {} inputs",
            run.id.0,
            data.info.steps.len(),
            data.inputs.len()
        );
        self.traces.set_dynamics(tid, Some(Box::new(data)));
        self.add_trace(
            t,
            grid,
            ac2_traces::text::dynamics::columns(),
            None,
            None,
            None,
        );
        tid
    }
}

fn time(t: core::Time) -> DynamicsTime {
    match t {
        core::Time::Seconds(s) => DynamicsTime::Seconds { value: Seconds(s) },
        core::Time::WithinPeriod => DynamicsTime::WithinPeriod,
        core::Time::CantTell => DynamicsTime::CantTell,
        core::Time::NoGainReduction => DynamicsTime::NoGainReduction,
    }
}

fn level(r: core::Reading) -> DynamicsLevel {
    match r {
        core::Reading::Db(v) => DynamicsLevel::Db { value: Db(v) },
        core::Reading::BelowFloor => DynamicsLevel::BelowFloor,
        core::Reading::CantTell => DynamicsLevel::CantTell,
    }
}

fn harmonics(w: &core::WindowHarmonics) -> DynamicsHarmonics {
    DynamicsHarmonics {
        h: w.h.map(level),
        thd: level(w.thd),
    }
}

fn thump(t: &core::Thump) -> DynamicsThump {
    DynamicsThump {
        peak: level(t.peak),
        rms: level(t.rms),
    }
}

fn row(r: &core::StepRow) -> DynamicsRow {
    let [attack, settled, release, rest] = &r.harmonics;
    DynamicsRow {
        gr_end: r.gr_end.map(Db),
        gr_settled: r.gr_settled.map(Db),
        settled: r.settled,
        attack_tau: time(r.attack_tau),
        attack_2db: time(r.attack_2db),
        settle_0_5db: time(r.settle_0_5db),
        overshoot: r.overshoot.map(|o| DynamicsOvershoot {
            level: Db(o.db),
            at: Seconds(o.at),
            reference: Db(o.reference_db),
        }),
        release_tau: time(r.release_tau),
        recovery_2db: time(r.recovery_2db),
        recovery_0_5db: time(r.recovery_0_5db),
        harmonics: DynamicsWindows {
            attack: harmonics(attack),
            settled: harmonics(settled),
            release: harmonics(release),
            rest: harmonics(rest),
        },
        thump_start: thump(&r.thump[0]),
        thump_end: thump(&r.thump[1]),
        drift: r.drift.map(Db),
    }
}

fn edges(points: &[core::EnvelopePoint]) -> DynamicsEdges {
    let mut e = DynamicsEdges::default();
    for p in points {
        let curve = match p.edge {
            core::Edge::Start => &mut e.start,
            core::Edge::End => &mut e.end,
        };
        curve.push(p.t as f32, p.gr_db, p.h_db, Some(p.thd_db));
    }
    e
}

impl Control {
    /// A measurement whose run is playing keeps its settings until the run ends: the run's
    /// analysis reads the programme it was started with.
    pub(super) fn check_dynamics_idle(&self, meas: MeasId) -> Result<(), ProtoError> {
        if self
            .run_under_way()
            .is_some_and(|r| r.kind == RunKind::Dynamics && r.meas == meas)
        {
            return Err(refused(
                "its dynamics run is playing: change it once the run has ended",
            ));
        }
        Ok(())
    }
}
