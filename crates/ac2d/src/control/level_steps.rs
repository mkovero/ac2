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
use std::time::Instant;

use ac2_core::generator::{FADE_OUT_SECONDS, RAMP_SECONDS};
use ac2_core::level_steps::{self as core, ChannelReading, Figure};
use ac2_core::thdn::ThdnUnreadable;
use ac2_proto::frame::HARMONIC_DB_MIN;
use ac2_proto::model::{
    DistortionCurve, FreqRange, GenKey, LevelStep, LevelStepRow, LevelStepsData, LevelStepsFailure,
    LevelStepsInfo, LevelStepsInput, LevelStepsRun, LevelStepsStatus, StepLevel, SweepFailure,
    TraceOwner,
};
use ac2_proto::units::{Db, Dbfs, Hz, LevelStepsId, MeasId, TraceId};
use ac2_scene::distortion::level_steps::{self as steps_scene, sine_read};
use ac2_scene::not_measured;
use ac2_traces::meta;

use super::gen_model::Plays;
use super::{
    CalState, Change, Control, CoreBandLimit, CoreGenerator, CoreSignal, CoreSource, GenAction,
    GeneratorConfig, LeaseToken, MeasKind, ProtoError, ReplyBody, Seconds, StreamEpoch, TraceKind,
    TraceMeta, TraceSource, WallNs, block_index, dbfs_to_rms, gen_err, jobs,
};
use crate::jobs::JobHandle;
use crate::jobs::level_steps::{StepCmd, StepRead, Stepper};
use crate::route::Peer;
use crate::util::{check_outputs, internal, invalid, refused, wall_ns};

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
        self.check_lease(Instant::now());
        let lease = self.lease_check(client, token)?;
        let m = self.meas(meas)?;
        let MeasKind::LevelSteps { config } = &m.config.kind else {
            return Err(invalid(format!(
                "{} is not a level-steps measurement",
                m.config.name
            )));
        };
        let req = config.clone();
        let meas_name = m.config.name.clone();
        let number = self.next_run_number(meas);
        let name = name.unwrap_or_else(|| format!("Run {number}"));
        meta::check_edit(&name, None).map_err(invalid)?;
        req.check_inputs().map_err(invalid)?;
        req.check_steps().map_err(invalid)?;
        if self.pending.detecting.is_some() {
            return Err(refused(
                "a loopback detection is playing its burst; run once it is done",
            ));
        }
        self.check_run_armed(meas, "level-steps run")?;
        // Every level is admitted before anything plays: a run refused at its tenth step
        // would leave nine steps of a list the operator did not ask for.
        for l in &req.levels {
            if l.0 > self.s.max_level_dbfs {
                return Err(refused(format!(
                    "level {:.1} dBFS is above the max level {:.1} dBFS",
                    l.0, self.s.max_level_dbfs
                )));
            }
            if !self
                .s
                .peak_limit
                .admits_peak(dbfs_to_rms(l.0) * std::f64::consts::SQRT_2)
            {
                return Err(refused(format!(
                    "level {:.1} dBFS: the sine's peak would exceed the output limit",
                    l.0
                )));
            }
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
        // A remote measured input is read from the joined feed, whose columns start with
        // this rig's own, so the reference keeps its local column.
        let joined = self.job_map(rt, &req.measurement_inputs, false)?;
        let map = joined.as_deref().unwrap_or(&rt.input_map);
        let idx = |map: &[u16], input: u16, what: &str| {
            block_index(map, input).ok_or_else(|| self.not_captured(what, input))
        };
        let ref_idx = idx(&rt.input_map, req.reference_input, "reference")?;
        let in_idx = req
            .measurement_inputs
            .iter()
            .map(|&i| idx(map, i, "measured"))
            .collect::<Result<Vec<_>, _>>()?;
        let remote = self
            .clock_placed(&req.measurement_inputs)?
            .into_iter()
            .map(|(ch, name)| idx(map, ch, "measured").map(|i| (i, name)))
            .collect::<Result<Vec<_>, _>>()?;
        check_outputs(&req.outputs, Some(rt.output_channels))?;
        self.check_reference_played(&req.outputs, req.reference_input)?;
        let remote_inputs: Vec<u16> = remote
            .iter()
            .filter_map(|(c, _)| in_idx.iter().position(|i| i == c))
            .map(|p| req.measurement_inputs[p])
            .collect();

        let id = self.ids.level_steps();
        let mut job = Stepper::new(id, fs, n, ref_idx, in_idx, self.s.to_self.clone());
        if joined.is_some() {
            job = job.joined(remote);
        }
        let fid = self.ids.fanout();
        let (job, tx) = jobs::spawn(
            format!("ac2d-level-steps-{}", id.0),
            self.job_env(rt),
            fid,
            Box::new(job),
        )
        .map_err(|e| internal(format!("cannot start the analysis: {e}")))?;
        if joined.is_some() {
            rt.fanout.attach_joined(fid, tx);
        } else {
            rt.fanout.attach(fid, tx);
        }

        let plan: Vec<LevelStep> = played
            .iter()
            .flat_map(|&freq| {
                req.levels
                    .iter()
                    .map(move |&level| LevelStep { freq, level })
            })
            .collect();
        let key = GenKey::Meas { meas };
        if let Err(e) = self.play_step_sine(key, lease, &req.outputs, plan[0]) {
            if let Some(rt) = &self.stream {
                rt.fanout.detach(fid);
            }
            drop(job);
            return Err(e);
        }
        let top = req.highest().unwrap_or(plan[0].level);
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = true;
            v.fired_by = Some(lease);
            v.detached = None;
            v.plays = Plays::Run {
                level: top,
                outputs: req.outputs.clone(),
                carrier: Some(plan[0].freq),
            };
        }
        self.audit(&mut g, GenAction::Fire, Some(client), Some(key));
        self.commit_gen(g);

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
            clocks_lost: None,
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

    /// Fires a sine of `step`'s frequency and level, under the mixer's level control so
    /// that the next level of the same frequency ramps to it.
    fn play_step_sine(
        &mut self,
        key: GenKey,
        lease: ac2_proto::units::Rev,
        outputs: &[u16],
        step: LevelStep,
    ) -> Result<(), ProtoError> {
        let fs = self
            .stream
            .as_ref()
            .map(|rt| f64::from(rt.sample_rate))
            .ok_or_else(|| refused("no open stream to play into"))?;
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
        self.play_run(key, lease, outputs, Box::new(CoreSource(generator)), level)?;
        Ok(())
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
        self.commit(Change::LevelSteps(run));
        let key = GenKey::Meas { meas };
        let changed = if s.freq == prev.freq {
            self.step_level(key, s.level).map(|()| RAMP_SECONDS)
        } else {
            let lease = self.generator.voice(key).and_then(|v| v.fired_by);
            lease
                .ok_or_else(|| internal("the run's generator was fired by no lease"))
                .and_then(|lease| self.play_step_sine(key, lease, &outputs, s))
                .map(|()| {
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

    /// Detaches the job and silences the output; the generator is disarmed (the lease stays
    /// with its holder): a run is one shot.
    fn end_level_steps_output(&mut self) {
        let Some(a) = self.level_steps.as_mut() else {
            return;
        };
        let (job, meas) = (a.job.take(), a.run.meas);
        if let (Some(job), Some(rt)) = (job, &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
        self.end_run_voice(GenKey::Meas { meas });
    }

    /// Ends the run in progress, keeping its finished steps. The caller stops the output.
    pub(super) fn abort_level_steps(&mut self, reason: SweepFailure, msg: &str) {
        if !self.level_steps.as_ref().is_some_and(|d| d.run.active()) {
            return;
        }
        let job = self.level_steps.as_mut().and_then(|a| a.job.take());
        if let (Some(job), Some(rt)) = (job, &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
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
        if !self.level_steps.as_ref().is_some_and(|d| d.run.active()) {
            return;
        }
        let Some(mut a) = self.level_steps.take() else {
            return;
        };
        if let (Some(job), Some(rt)) = (a.job.take(), &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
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
        let t = TraceMeta {
            id: tid,
            edit: meta::new_edit(
                tid,
                run.name.clone(),
                None,
                TraceOwner::Meas { meas: run.meas },
            ),
            kind: TraceKind::LevelSteps,
            source: TraceSource::LevelSteps {
                meas: run.meas,
                meas_name: a.meas_name.clone(),
                run: run.id,
                number: a.number,
                epoch: a.epoch,
            },
            grid_id: grid.id(),
            delay: Seconds(0.0),
            depth: None,
            lf_window: None,
            spectrum: None,
            // Gains of an input re the reference: no calibration applies.
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(wall_ns()),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            superseded: false,
        };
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
