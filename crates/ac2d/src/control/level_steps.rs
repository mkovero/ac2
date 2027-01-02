//! `level_steps.run`: a sine stepped through a list of levels at each of a few frequencies;
//! its result is one level-steps trace the measurement owns, a row per step and measured
//! input (gain re the reference, THD, THD+N).
//!
//! A run plays under the stimulus lease as a sweep does. Every level is admitted against
//! the maximum and the output limit before anything plays: a list with one refused level
//! is refused whole. Control drives the steps: a level change goes through the output
//! mixer's level ramp, a frequency change fires a new sine (the slot fades out and in), and
//! the job is told to read the step from the sample at which the change has reached the
//! inputs (the stream's round trip plus the ramp). The job reads each step with a fresh
//! analysis averaging the whole dwell, so the reading holds only the step's own level.
//!
//! A run stopped part-way keeps its finished steps as an incomplete trace.

use std::sync::atomic::Ordering;

use ac2_core::generator::{FADE_OUT_SECONDS, RAMP_SECONDS};
use ac2_core::level_steps::{self as core, ChannelReading, Figure};
use ac2_core::thdn::ThdnUnreadable;
use ac2_proto::frame::HARMONIC_DB_MIN;
use ac2_proto::model::{
    DistortionCurve, FreqRange, GenKey, LevelStep, LevelStepRow, LevelStepsData, LevelStepsFailure,
    LevelStepsInfo, LevelStepsInput, LevelStepsRun, LevelStepsStatus, StepLevel, SweepFailure,
};
use ac2_proto::units::{Db, Dbfs, Hz, LevelStepsId, MeasId, TraceId};
use ac2_scene::distortion::level_steps::{self as steps_scene, sine_read};
use ac2_scene::not_measured;

use super::gen_model::Plays;
use super::runs::{Asked, Fire, RunKind};
use super::{
    Change, Control, CoreBandLimit, CoreGenerator, CoreSignal, CoreSource, GeneratorConfig,
    LeaseToken, MeasKind, ProtoError, ReplyBody, StreamEpoch, TraceKind, TraceSource, WallNs,
    dbfs_to_rms, gen_err, jobs,
};
use crate::jobs::JobHandle;
use crate::jobs::level_steps::{StepCmd, StepRead, Stepper};
use crate::route::Peer;
use crate::util::{internal, invalid, refused, wall_ns};

pub(super) struct ActiveLevelSteps {
    pub(super) run: LevelStepsRun,
    meas_name: String,
    number: u32,
    epoch: StreamEpoch,
    fs: f64,
    n: usize,
    /// The job; gone once the run has ended.
    job: Option<JobHandle>,
    /// The steps in the order played.
    plan: Vec<LevelStep>,
    /// Finished steps.
    done: Vec<LevelStep>,
    /// Rows of finished steps, a list per measured input.
    rows: Vec<Vec<LevelStepRow>>,
    /// The measured inputs' names, kinds and whether each is another rig's.
    inputs: Vec<LevelStepsInput>,
    /// Some measured input carried the sine at some step.
    heard: bool,
}

/// Power in dB, clamped as the harmonics plate clamps: a sine read as zero power is a
/// finite floor, not −∞.
fn db(power: f64) -> f64 {
    if power > 0.0 {
        (10.0 * power.log10()).max(HARMONIC_DB_MIN)
    } else {
        HARMONIC_DB_MIN
    }
}

/// A sine's level from its mean square, on the scale levels are played on: 0 dBFS is a
/// full-scale sine, whose mean square is ½.
fn sine_dbfs(ms: f64) -> f64 {
    db(2.0 * ms)
}

/// A figure as a row stores it: under what a sample resolves it is a bound, as a sweep's is
/// ([`DistortionCurve::SAMPLE_LIMIT_DB`]).
pub(crate) fn step_level(f: Figure) -> StepLevel {
    let limit = DistortionCurve::SAMPLE_LIMIT_DB;
    match f {
        Figure::Ratio(r) if db(r) >= limit => StepLevel::Db { value: Db(db(r)) },
        Figure::Ratio(r) | Figure::AtMost(r) => StepLevel::BelowFloor {
            bound: Db(db(r).max(limit)),
        },
        Figure::CantTell => StepLevel::CantTell,
    }
}

/// A step's row of one input. An input on which the THD+N fit found no sine near the one
/// played (the harmonics plate's "no … sine on this input") has no level: the power in the
/// sine's lobe is then the noise there, not a gain. Its row is stored at the analysis'
/// floor, which reads as no sine everywhere.
fn row(reference: f64, m: &ChannelReading) -> LevelStepRow {
    let no_sine = matches!(m.thd_n, Err(ThdnUnreadable::NoSine));
    let fundamental = if no_sine { None } else { m.fundamental() };
    let measured = sine_dbfs(fundamental.unwrap_or(0.0));
    let (thd, thd_n) = if no_sine {
        (StepLevel::CantTell, StepLevel::CantTell)
    } else {
        (
            step_level(core::thd(&m.harmonics)),
            step_level(core::thd_n(&m.thd_n)),
        )
    };
    LevelStepRow {
        reference: Dbfs(reference),
        measured: Dbfs(measured),
        gain: Db(measured - reference),
        thd,
        thd_n,
        clipped: m.peak >= crate::fanout::CLIP_FULL_SCALE,
    }
}

impl Control {
    pub(super) fn level_steps_run(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        meas: MeasId,
        name: Option<String>,
    ) -> Result<ReplyBody, ProtoError> {
        let Asked {
            lease,
            config: req,
            meas_name,
            number,
            name,
        } = self.run_asked(
            client,
            token,
            meas,
            name,
            RunKind::LevelSteps,
            |k| match k {
                MeasKind::LevelSteps { config } => Some(config),
                _ => None,
            },
        )?;
        req.check_inputs().map_err(invalid)?;
        req.check_steps().map_err(invalid)?;
        self.check_run_free(meas, RunKind::LevelSteps)?;
        // Every level is admitted before anything plays: a run refused at its tenth step
        // would leave nine steps of a list the operator did not ask for.
        for l in &req.levels {
            self.check_max_level("level ", l.0)?;
            self.check_run_peak(
                l.0,
                std::f64::consts::SQRT_2,
                &format!(
                    "level {:.1} dBFS: the sine's peak would exceed the output limit",
                    l.0
                ),
            )?;
        }
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to play into"));
        };
        let fs = f64::from(rt.sample_rate);
        let n = core::fft_len(req.dwell.0, fs);
        let played: Vec<Hz> = req
            .frequencies
            .iter()
            .map(|f| Hz(core::play_freq(f.0, fs, n)))
            .collect();
        if let Some(f) = played.iter().find(|f| f.0 <= 0.0 || f.0 >= 0.45 * fs) {
            return Err(invalid(format!(
                "{:.1} Hz is not a frequency a {n}-point analysis at {fs} Hz reads",
                f.0
            )));
        }
        let take = self.run_inputs(
            rt,
            req.reference_input,
            &req.measurement_inputs,
            |_| "measured",
        )?;
        self.check_run_outputs(&req.outputs, req.reference_input)?;
        let remote_inputs: Vec<u16> = take
            .remote
            .iter()
            .filter_map(|(c, _)| take.recorded.iter().position(|i| i == c))
            .map(|p| req.measurement_inputs[p])
            .collect();

        let id = self.ids.level_steps();
        // Each step states the sample it is read from: the take itself has no start.
        let joined = take.joined;
        let job = Stepper::new(id, fs, n, take, self.s.to_self.clone());
        let plan: Vec<LevelStep> = played
            .iter()
            .flat_map(|&freq| {
                req.levels
                    .iter()
                    .map(move |&level| LevelStep { freq, level })
            })
            .collect();
        let top = req.highest().unwrap_or(plan[0].level);
        let (source, level) = self.step_sine(fs, plan[0])?;
        let job = self.fire_run(Fire {
            kind: RunKind::LevelSteps,
            id: id.0,
            meas,
            client,
            lease,
            job: Box::new(job),
            joined,
            source,
            level,
            plays: Plays::Run {
                level: top,
                outputs: req.outputs.clone(),
                carrier: Some(plan[0].freq),
            },
        })?;

        let steps = plan.len() as u32;
        let run = LevelStepsRun {
            id,
            meas,
            owner: client.id().clone(),
            name,
            reference_input: req.reference_input,
            measurement_inputs: req.measurement_inputs.clone(),
            outputs: req.outputs,
            played,
            levels: req.levels,
            dwell: req.dwell,
            status: LevelStepsStatus::Playing { step: 0, steps },
            started_at: WallNs(wall_ns()),
            clocks_lost: Vec::new(),
        };
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "level steps {} by {}: {steps} steps up to {:.1} dBFS on out {:?}, inputs {:?} re {}, \
             {:.1} s each",
            id.0,
            client.id().0,
            top.0,
            run.outputs.iter().map(|o| o + 1).collect::<Vec<_>>(),
            run.measurement_inputs
                .iter()
                .map(|i| i + 1)
                .collect::<Vec<_>>(),
            run.reference_input + 1,
            run.dwell.0
        );
        self.commit(Change::LevelSteps(run.clone()));
        let inputs = run
            .measurement_inputs
            .iter()
            .map(|&i| LevelStepsInput {
                input: i,
                name: self.input_name(i),
                kind: self.input_kind(i),
                remote: remote_inputs.contains(&i),
                rows: Vec::new(),
            })
            .collect::<Vec<_>>();
        let first = plan[0];
        self.level_steps = Some(ActiveLevelSteps {
            run: run.clone(),
            meas_name,
            number,
            epoch: self.epoch(),
            fs,
            n,
            job: Some(job),
            rows: vec![Vec::new(); inputs.len()],
            inputs,
            plan,
            done: Vec::new(),
            heard: false,
        });
        // A fresh fire fades in from silence.
        self.send_step(0, first.freq.0, RAMP_SECONDS);
        Ok(ReplyBody::LevelSteps(run))
    }

    /// A sine of `step`'s frequency and level, under the mixer's level control so that the
    /// next level of the same frequency ramps to it.
    fn step_sine(
        &self,
        fs: f64,
        step: LevelStep,
    ) -> Result<(Box<dyn ac2_audio::SignalSource>, ac2_audio::SourceLevel), ProtoError> {
        let generator = CoreGenerator::new(&GeneratorConfig {
            signal: CoreSignal::Sine {
                freq_hz: step.freq.0,
            },
            sample_rate: fs,
            seed: 0,
            band: CoreBandLimit::NONE,
            level_dbfs: step.level.0,
            ceiling_dbfs: self.s.max_level_dbfs,
        })
        .map_err(gen_err)?;
        let level =
            crate::stimulus::controlled_level(&generator, step.level.0, self.s.max_level_dbfs);
        Ok((Box::new(CoreSource(generator)), level))
    }

    /// Tells the job to read step `step` at `f0`, from the sample at which a change made
    /// now and taking `change_s` at the output has reached the inputs.
    fn send_step(&mut self, step: u32, f0: f64, change_s: f64) {
        let round_trip = super::gen_feed::latency(self.store.state());
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let Some(a) = self.level_steps.as_ref() else {
            return;
        };
        let now = rt.fanout.latest.load(Ordering::Acquire);
        let from = now + round_trip + (change_s * a.fs).ceil() as u64;
        let len = (a.run.dwell.0 * a.fs).round() as u64;
        if let Some(job) = &a.job {
            job.send(jobs::JobCmd::LevelStep(StepCmd {
                step,
                from,
                len,
                f0,
            }));
        }
    }

    /// Step `step` of run `id` has been read, or the run broke while reading it.
    pub(super) fn level_step_read(
        &mut self,
        id: LevelStepsId,
        step: u32,
        result: Result<StepRead, jobs::level_steps::Failure>,
    ) {
        if !result
            .as_ref()
            .is_ok_and(|(r, _)| r.fundamental().is_some())
        {
            self.lease_before_fault();
        }
        let Some(a) = self
            .level_steps
            .as_mut()
            .filter(|a| a.run.id == id && a.run.active())
        else {
            return;
        };
        if step as usize != a.done.len() {
            return;
        }
        let (r, ms) = match result {
            Ok(r) => r,
            Err((reason, msg)) => {
                self.end_level_steps_output();
                self.fail_level_steps(reason, msg);
                return;
            }
        };
        let Some(reference) = r.fundamental() else {
            let s = a.plan[step as usize];
            let msg = format!(
                "the reference input carries no {:.1} Hz sine at {:.1} dBFS: is it wired to \
                 the outputs played?",
                s.freq.0, s.level.0
            );
            self.end_level_steps_output();
            self.fail_level_steps(LevelStepsFailure::NoReference, msg);
            return;
        };
        let reference = sine_dbfs(reference);
        for (rows, m) in a.rows.iter_mut().zip(&ms) {
            rows.push(row(reference, m));
        }
        a.done.push(a.plan[step as usize]);
        a.heard |= a.rows.iter().any(|r| r.last().is_some_and(sine_read));
        let next = step + 1;
        let steps = a.plan.len() as u32;
        if next == steps {
            let heard = a.heard;
            self.end_level_steps_output();
            // Every step played and no input carried the sine at any: nothing was measured.
            if !heard {
                self.level_steps_not_measured();
                return;
            }
            let Some(mut a) = self.level_steps.take() else {
                return;
            };
            let trace = self.store_level_steps_trace(&a);
            a.run.status = LevelStepsStatus::Done { trace };
            self.commit(Change::LevelSteps(a.run));
            return;
        }
        let (prev, s) = (a.plan[step as usize], a.plan[next as usize]);
        a.run.status = LevelStepsStatus::Playing { step: next, steps };
        let (run, meas, outputs) = (a.run.clone(), a.run.meas, a.run.outputs.clone());
        let fs = a.fs;
        self.commit(Change::LevelSteps(run));
        let key = GenKey::Meas { meas };
        let changed = if s.freq == prev.freq {
            self.step_level(key, s.level).map(|()| RAMP_SECONDS)
        } else {
            let lease = self.generator.voice(key).and_then(|v| v.fired_by);
            lease
                .ok_or_else(|| internal("the run's generator was fired by no lease"))
                .and_then(|lease| {
                    let (source, level) = self.step_sine(fs, s)?;
                    self.play_run(key, lease, &outputs, source, level)
                })
                .map(|_| {
                    self.step_carrier(key, s.freq);
                    FADE_OUT_SECONDS + RAMP_SECONDS
                })
        };
        match changed {
            Ok(change_s) => self.send_step(next, s.freq.0, change_s),
            Err(e) => {
                self.end_level_steps_output();
                self.fail_level_steps(
                    LevelStepsFailure::Stopped,
                    format!("the output did not take step {}: {}", next + 1, e.msg),
                );
            }
        }
    }

    /// Ramps the run's slot to `level` through the mixer's level control.
    fn step_level(&mut self, key: GenKey, level: Dbfs) -> Result<(), ProtoError> {
        let slot = self
            .generator
            .voice(key)
            .map(|v| v.slot)
            .ok_or_else(|| internal("the run's generator is not armed"))?;
        let rt = self
            .stream
            .as_mut()
            .ok_or_else(|| refused("no open stream to play into"))?;
        rt.gen_handle
            .set_level(slot, dbfs_to_rms(level.0))
            .map_err(|e| refused(e.to_string()))?;
        // A transfer's averages from before the step are of another stimulus.
        self.stimulus_changed(key);
        Ok(())
    }

    /// Names `freq` as the sine the run's generator plays, so the spectra reading it lock
    /// their harmonics to the new sine and not to the run's first.
    fn step_carrier(&mut self, key: GenKey, freq: Hz) {
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key)
            && let Plays::Run { carrier, .. } = &mut v.plays
        {
            *carrier = Some(freq);
        }
        self.commit_gen(g);
    }

    fn end_level_steps_output(&mut self) {
        if let Some(a) = self.level_steps.as_mut() {
            let (job, meas) = (a.job.take(), a.run.meas);
            self.end_run_output(meas, job);
        }
    }

    /// Ends the run in progress, keeping its finished steps. The caller stops the output.
    pub(super) fn abort_level_steps(&mut self, reason: SweepFailure, msg: &str) {
        let job = self.level_steps.as_mut().and_then(|a| a.job.take());
        self.end_run_job(job);
        let reason = match reason {
            SweepFailure::LeaseExpired => LevelStepsFailure::LeaseExpired,
            SweepFailure::StreamClosed => LevelStepsFailure::StreamClosed,
            _ => LevelStepsFailure::Stopped,
        };
        self.fail_level_steps(reason, msg.to_owned());
    }

    /// Ends the run in progress with no trace of its finished steps: for a session load,
    /// which deletes every trace, so the run names none that is gone. The caller stops the
    /// output.
    pub(super) fn discard_level_steps(&mut self, msg: &str) {
        let Some(mut a) = self.level_steps.take() else {
            return;
        };
        self.end_run_job(a.job.take());
        tracing::warn!("level steps {} discarded: {msg}", a.run.id.0);
        a.run.status = LevelStepsStatus::Failed {
            reason: LevelStepsFailure::Stopped,
            msg: msg.to_owned(),
            trace: None,
        };
        self.commit(Change::LevelSteps(a.run));
    }

    /// Ends the run as not measured: no measured input carried the sine at any step played,
    /// so its rows hold no reading and no trace is stored. The caller stops the output.
    fn level_steps_not_measured(&mut self) {
        let Some(mut a) = self.level_steps.take() else {
            return;
        };
        let titles: Vec<String> = a.inputs.iter().map(steps_scene::input_title).collect();
        let freqs = a.done.iter().fold(Vec::new(), |mut v, s| {
            if !v.contains(&s.freq.0) {
                v.push(s.freq.0);
            }
            v
        });
        let msg = not_measured::text(
            &titles,
            &not_measured::Stimulus::Sine {
                freqs: &freqs,
                steps: a.done.len(),
            },
        );
        tracing::warn!("level steps {} not measured: {msg}", a.run.id.0);
        a.run.status = LevelStepsStatus::Failed {
            reason: LevelStepsFailure::NoStimulus,
            msg,
            trace: None,
        };
        self.commit(Change::LevelSteps(a.run));
    }

    /// Ends the run as failed; its finished steps, if any, are stored as an incomplete trace.
    fn fail_level_steps(&mut self, reason: LevelStepsFailure, msg: String) {
        let Some(mut a) = self.level_steps.take() else {
            return;
        };
        tracing::warn!("level steps {} failed: {msg}", a.run.id.0);
        let trace = (!a.done.is_empty()).then(|| self.store_level_steps_trace(&a));
        a.run.status = LevelStepsStatus::Failed { reason, msg, trace };
        self.commit(Change::LevelSteps(a.run));
    }

    fn store_level_steps_trace(&mut self, a: &ActiveLevelSteps) -> TraceId {
        let run = &a.run;
        let (lo, hi) = ac2_core::thdn::band(a.fs);
        let data = LevelStepsData {
            info: LevelStepsInfo {
                sample_rate_hz: Hz(a.fs),
                fft: a.n as u32,
                band: FreqRange {
                    lo_hz: Hz(lo),
                    hi_hz: Hz(hi),
                },
                dwell: run.dwell,
                reference_input: run.reference_input,
                planned: a.plan.len() as u32,
                steps: a.done.clone(),
            },
            inputs: a
                .inputs
                .iter()
                .zip(&a.rows)
                .map(|(i, rows)| LevelStepsInput {
                    rows: rows.clone(),
                    ..i.clone()
                })
                .collect(),
        };
        let grid = ac2_traces::text::level_steps::grid(a.plan[0].freq);
        let tid = self.traces.alloc();
        let mut t = Self::run_trace(
            tid,
            run.name.clone(),
            run.meas,
            TraceKind::LevelSteps,
            TraceSource::LevelSteps {
                meas: run.meas,
                meas_name: a.meas_name.clone(),
                run: run.id,
                number: a.number,
                epoch: a.epoch,
            },
            grid.id(),
        );
        t.clocks_lost = self.clocks_lost_on(&run.clocks_lost, &run.measurement_inputs);
        tracing::info!(
            "level steps {} stored as trace {tid}: {} of {} steps, {} inputs",
            run.id.0,
            data.info.steps.len(),
            data.info.planned,
            data.inputs.len()
        );
        self.traces.set_level_steps(tid, Some(Box::new(data)));
        self.add_trace(
            t,
            grid,
            ac2_traces::text::level_steps::columns(),
            None,
            None,
            None,
        );
        tid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A digital loopback: what is left beside the sine is the rounding of its samples,
    /// which reads as a sweep's distortion there does, as the limit of a sample.
    #[test]
    fn a_digital_loopbacks_figures_read_under_what_a_sample_resolves() {
        let (fs, dwell) = (48_000.0, 1.0);
        let n = core::fft_len(dwell, fs);
        let f0 = core::play_freq(1000.0, fs, n);
        let len = (dwell * fs) as usize;
        let w = std::f64::consts::TAU * f0 / fs;
        let x: Vec<f32> = (0..len)
            .map(|i| (0.5 * (w * i as f64).sin()) as f32)
            .collect();
        let mut r = core::StepReader::new(fs, n, len, f0, 10, 1);
        for b in x.chunks(1000) {
            r.push(b, &[b]);
        }
        let (_, inputs) = r.read();
        let row = row(-6.0, &inputs[0]);
        let limit = StepLevel::BelowFloor {
            bound: Db(DistortionCurve::SAMPLE_LIMIT_DB),
        };
        assert_eq!((row.thd, row.thd_n), (limit, limit), "{:?}", inputs[0]);
    }
}
