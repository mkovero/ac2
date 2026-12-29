//! Measurement jobs on the open stream: start and stop, timing, delay setting, finding and tracking.

use std::sync::Arc;
use std::time::Instant;

use ac2_proto::event::{Change, Patch};
use ac2_proto::grid::GridDef;
use ac2_proto::model::{DelayOutcome, FinderBand, MeasKind, Measurement};
use ac2_proto::units::{MeasId, Rev, Seconds, StreamEpoch, WallNs};
use ac2_proto::{ProtoError, ReplyBody};

use crate::calstore::{self, InputCal};
use crate::conv;
use crate::jobs::finder::Found;
use crate::jobs::programme::{Captured, Declared, Programme};
use crate::jobs::{self, Analysis, JobCmd, JobEnv, block_index};
use crate::remote::peer_levels::RemoteRows;
use crate::stream::Runtime;
use crate::stream_meters;
use crate::util::{internal, invalid, wall_ns};

use super::holds::hold_of;
use super::{
    Control, DelaySource, MAX_DELAY_S, check_delay, check_find, delay_samples, static_grid,
};

/// A tracked arrival closer than this to the applied one, samples, leaves the delay alone:
/// half the tracker's fine agreement, below which two estimates are the same arrival, and a
/// phase step of under 2° at 10 kHz (48 kHz) that a resettle would not be worth.
const TRACK_TOLERANCE_SAMPLES: f64 = 0.05;

impl Control {
    pub(super) fn job_env(&self, rt: &Runtime) -> JobEnv {
        self.env_at(rt.epoch)
    }

    pub(super) fn env_at(&self, epoch: StreamEpoch) -> JobEnv {
        JobEnv {
            ctx: self.s.ctx.clone(),
            endpoint: self.s.endpoint.clone(),
            incarnation: self.s.incarnation,
            epoch,
            seqs: Arc::clone(&self.seqs),
            interest: Arc::clone(&self.s.interest),
            fps: self.s.fps,
            frames: self.s.frames.clone(),
            hold: None,
        }
    }

    /// The calibration and mic curve a job on `input` of the open stream uses (Q7 §3).
    pub(super) fn input_cal(&self, rt: &Runtime, input: u16) -> InputCal {
        if ac2_proto::model::remote_slot(input).is_some() {
            return self.remote_input_cal(input);
        }
        calstore::resolve(self.store.state(), &self.cal, &rt.open.input_device, input)
    }

    /// Hands every running job its input's current calibration and mic curve. The log of
    /// an SPL meter whose input has another sensitivity or mic curve ends first; its job starts its
    /// interval, windows and states over when it takes the calibration.
    pub(super) fn refresh_cal(&mut self) {
        let meters: Vec<Measurement> = self
            .store
            .state()
            .measurements
            .iter()
            .filter(|m| matches!(m.config.kind, MeasKind::Spl { .. }))
            .filter(|m| self.jobs.contains_key(&m.id))
            .cloned()
            .collect();
        for m in meters {
            self.settle_log(&m);
        }
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        for m in &self.store.state().measurements {
            let Some(job) = self.jobs.get(&m.id) else {
                continue;
            };
            let input = match &m.config.kind {
                MeasKind::Spectrum { config } => config.input,
                MeasKind::Rta { config } => config.input,
                MeasKind::Spl { config } => config.input,
                MeasKind::Transfer { config } => config.measurement_input,
                // Its operands' mic curves are in their results already.
                MeasKind::Math { .. } => continue,
                // Runs only when fired; each run reads the input's mic then.
                MeasKind::Sweep { .. }
                | MeasKind::Dynamics { .. }
                | MeasKind::LevelSteps { .. } => {
                    continue;
                }
            };
            job.send(JobCmd::Cal(Box::new(self.input_cal(rt, input))));
        }
    }

    /// Starts the job of `m` on the open stream; returns its grid when it has one.
    pub(super) fn start_job(&mut self, m: &Measurement) -> Result<Option<GridDef>, ProtoError> {
        if self.stream.is_some()
            && let MeasKind::Spl { config } = &m.config.kind
        {
            // Checked at meas.create too; the input may have been redeclared since.
            self.mic_input(config.input, "an SPL meter")?;
            self.settle_log(m);
        }
        self.kept.forget(m.id);
        if self.stream.is_none() || !m.config.kind.is_job() {
            return Ok(None);
        }
        let mut leq = matches!(m.config.kind, MeasKind::Spl { .. }).then(|| self.leq_setup(m.id));
        // A spectrum publishes display columns but captures every bin: `trace.capture`
        // looks the capture's grid up by id.
        if let (MeasKind::Spectrum { config }, Some(rt)) = (&m.config.kind, &self.stream) {
            let g = jobs::spectrum::capture_grid(config, rt.sample_rate);
            self.register_grid(g);
        }
        // A math trace combines on one grid and, a spectrum's, publishes on another.
        let math = match (&m.config.kind, &self.stream) {
            (MeasKind::Math { config }, Some(rt)) => {
                let (grids, stored) = self.math_setup(m.id, config, rt.sample_rate)?;
                self.register_grid(grids.grid.clone());
                if let Some((g, _)) = &grids.display {
                    self.register_grid(g.clone());
                }
                Some((grids, stored))
            }
            _ => None,
        };
        // A spectrum made while a sine fires reads it from its first frame.
        let told = matches!(m.config.kind, MeasKind::Spectrum { .. }).then(|| self.tone_feed(m.id));
        let Some(rt) = self.stream.as_ref() else {
            return Ok(None);
        };
        let fs = rt.sample_rate;
        let stamp = self.job_stamp(m);
        let joined = self.job_map(
            rt,
            &super::remote::kind_inputs(&m.config.kind),
            matches!(m.config.kind, MeasKind::Transfer { .. }),
        )?;
        let map = joined.as_deref().unwrap_or(&rt.input_map);
        let idx = |input: u16| block_index(map, input).ok_or_else(|| self.not_captured("", input));
        let (analysis, grid): (Box<dyn Analysis>, Option<GridDef>) = match &m.config.kind {
            MeasKind::Transfer { config } => {
                let d = self
                    .job_delay(m)
                    .ok_or_else(|| internal("transfer measurement without its delay"))?;
                let a = jobs::transfer::Transfer::new(
                    job_ctx(m, stamp, rt.epoch, config.clone()),
                    fs,
                    (idx(config.reference_input)?, idx(config.measurement_input)?),
                    &d,
                    self.s.to_self.clone(),
                    self.input_cal(rt, config.measurement_input)
                        .correction
                        .as_deref(),
                    super::cross_rig::cross_side(&m.config.kind, &rt.open.config.remote_inputs)
                        .is_some(),
                )
                .map_err(invalid)?;
                (Box::new(a), static_grid(&m.config.kind))
            }
            MeasKind::Spectrum { config } => {
                let mut a = jobs::spectrum::Spectrum::new(
                    m.id,
                    config.clone(),
                    fs,
                    rt.open.buffer_frames,
                    idx(config.input)?,
                    self.input_cal(rt, config.input),
                    stamp,
                )
                .map_err(invalid)?;
                if let Some((_, feed)) = told {
                    a.set_tone(feed);
                }
                a.report_to(self.s.to_self.clone());
                (Box::new(a), Some(jobs::spectrum::grid(config, fs)))
            }
            MeasKind::Rta { config } => {
                let bank = jobs::rta::bank(config, fs).map_err(invalid)?;
                let g = jobs::rta::grid(config, &bank);
                let a = jobs::rta::Rta::new(
                    m.id,
                    config.clone(),
                    fs,
                    idx(config.input)?,
                    self.input_cal(rt, config.input),
                    stamp,
                )
                .map_err(invalid)?;
                (Box::new(a), Some(g))
            }
            MeasKind::Spl { config } => {
                let (input, cal) = (idx(config.input)?, self.input_cal(rt, config.input));
                let config = config.clone();
                let leq = leq
                    .take()
                    .ok_or_else(|| internal("SPL meter without its log"))?;
                // A remote input's joined blocks are on this stream's sample index, paced by
                // its capture: the same progress is theirs.
                let a = jobs::spl::Spl::new(
                    job_ctx(m, stamp, rt.epoch, config),
                    fs,
                    input,
                    cal,
                    leq,
                    Arc::clone(&rt.fanout.latest),
                )
                .map_err(invalid)?;
                (Box::new(a), None)
            }
            MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. } => {
                return Ok(None);
            }
            MeasKind::Math { config } => {
                let (grids, stored) = math.ok_or_else(|| internal("math trace without setup"))?;
                let shown = grids
                    .display
                    .as_ref()
                    .map_or_else(|| grids.grid.clone(), |(g, _)| g.clone());
                let a = jobs::math::MathJob::new(
                    job_ctx(m, stamp, rt.epoch, config.clone()),
                    fs,
                    grids,
                    stored,
                    Arc::clone(&self.probes),
                );
                (Box::new(a), Some(shown))
            }
        };
        // Math traces ask their live operands for results; a math trace is never one.
        let probed = matches!(
            m.config.kind,
            MeasKind::Transfer { .. } | MeasKind::Spectrum { .. } | MeasKind::Rta { .. }
        );
        let fid = self.ids.fanout();
        let (handle, tx) = jobs::spawn(
            format!("ac2d-meas-{}", m.id.0),
            JobEnv {
                hold: hold_of(self.store.state(), m).map(|a| self.holds.of(m.id, a)),
                ..self.job_env(rt)
            },
            fid,
            analysis,
        )
        .map_err(|e| internal(format!("cannot start job: {e}")))?;
        if joined.is_some() {
            rt.fanout.attach_joined(fid, tx);
        } else {
            rt.fanout.attach(fid, tx);
        }
        self.probes.set(m.id, handle.probe().filter(|_| probed));
        if let Some(old) = self.jobs.insert(m.id, handle)
            && let Some(rt) = &self.stream
        {
            rt.fanout.detach(old.fanout_id);
        }
        match told {
            Some(t) => self.out.tones.insert(m.id, t),
            None => self.out.tones.remove(&m.id),
        };
        tracing::info!("measurement {} running", m.id.0);
        self.cross_start(m);
        Ok(grid)
    }

    /// Stops measurement `id`'s job; the result it had goes with it.
    pub(super) fn stop_job(&mut self, id: MeasId) {
        self.end_job(id, false);
    }

    /// Stops measurement `id`'s job (`meas.stop`), keeping its result for `trace.capture`.
    pub(super) fn stop_job_keeping(&mut self, id: MeasId) {
        self.end_job(id, true);
    }

    fn end_job(&mut self, id: MeasId, keep: bool) {
        let orphaned: Vec<u64> = self
            .pending
            .finds
            .iter()
            .filter(|(_, p)| p.meas == id)
            .map(|(t, _)| *t)
            .collect();
        for t in orphaned {
            if let Some(p) = self.pending.finds.remove(&t) {
                let e = invalid("the measurement stopped during delay.find");
                self.answer(&p.route, &p.client, p.id, Err(e), Instant::now());
            }
        }
        self.probes.set(id, None);
        self.cross_stop(id);
        match self.jobs.remove(&id) {
            Some(h) => {
                if let Some(rt) = &self.stream {
                    rt.fanout.detach(h.fanout_id);
                }
                self.kept.framed(id);
                if keep {
                    match h.stop_keeping() {
                        Some(s) => self.keep_stopped(id, s),
                        None => self.kept.forget(id),
                    }
                } else {
                    self.kept.forget(id);
                    drop(h);
                }
            }
            // Stopped already: a second `meas.stop` keeps what the first kept.
            None if keep => {}
            None => self.kept.forget(id),
        }
    }

    /// What a job stopped by `meas.stop` left. A job that sends no final frames leaves
    /// its last ones on view; one of a topic not sent since an in-place change (a delay,
    /// smoothing or meter setting, nobody subscribed) is of an older configuration than
    /// the result, which every view drops by its rev, so it goes from the slots too, and
    /// what stays on view is of the kept result. A frame of a newer configuration than the
    /// result would contradict it: then neither stands.
    fn keep_stopped(&mut self, id: MeasId, s: crate::jobs::Stopped) {
        let rev = s.captured.frame.stamp.config_rev;
        if s.finals.is_empty() {
            if s.last_revs.iter().any(|(_, r)| *r > rev) {
                self.drop_kept(id);
                return;
            }
            for (t, _) in s.last_revs.iter().filter(|(_, r)| *r != rev) {
                self.s.outbox.clear(&t.to_bytes());
            }
        }
        match self.meas(id).ok().cloned() {
            Some(m) => {
                let at = self.at_stop(&m, &s.captured);
                self.kept.keep(
                    id,
                    super::kept::KeptResult {
                        captured: s.captured,
                        finals: s.finals,
                        at,
                    },
                );
            }
            None => self.kept.forget(id),
        }
    }

    /// The kept result of `meas` no longer describes it (a reset, a new delay, a new
    /// configuration). A stopped measurement's final frames go from the slots with it, so
    /// no view opened later draws a curve a capture would refuse.
    pub(super) fn drop_kept(&mut self, meas: MeasId) {
        self.kept.forget(meas);
        if !self.jobs.contains_key(&meas) {
            self.s
                .outbox
                .clear(&ac2_proto::Subscription::Meas(meas).prefix());
            self.s.outbox.clear(format!("bins/{}/", meas.0).as_bytes());
            self.s.outbox.clear(format!("hold/{}/", meas.0).as_bytes());
            self.kept.unframed(meas);
        }
    }

    /// A stopped transfer's kept result relabelled (a smoothing change): every final frame
    /// its job sent goes out again, in the same order, under the new config rev, the `tf`
    /// smoothed from the kept averages as the job smooths its own, so the views draw what
    /// a capture now shows. A result whose grid is gone cannot be smoothed: it goes, with
    /// its frames.
    pub(super) fn republish_kept(&mut self, meas: MeasId) {
        use ac2_proto::frame::FrameData;
        if self.jobs.contains_key(&meas) {
            return;
        }
        let Some(k) = self.kept.get(meas) else {
            return;
        };
        let FrameData::Tf(raw) = &k.captured.frame.data else {
            return;
        };
        let grid = k
            .captured
            .frame
            .stamp
            .grid_id
            .and_then(|g| self.known.grids.get(g))
            .and_then(|g| match g {
                GridDef::Log { ppo, k_min, k_max } => {
                    Some(ac2_core::grid::LogGrid { ppo, k_min, k_max })
                }
                _ => None,
            });
        let Some(grid) = grid else {
            tracing::error!("measurement {meas}: its kept result's grid is not registered");
            self.drop_kept(meas);
            return;
        };
        let tf = jobs::tf_smooth::resmooth(raw, grid);
        let mut frames = Vec::with_capacity(k.finals.len());
        for f in &k.finals {
            let mut f = f.clone();
            if let FrameData::Tf(t) = &mut f.data {
                *t = tf.clone();
            }
            f.stamp.seq = self.seqs.next(f.data.topic());
            frames.push(f);
        }
        // Every frame or none: one left out would leave the slots of two revs, and the
        // views would draw part of the result.
        for f in frames {
            let sent = match ac2_proto::CodedFrame::from_frame(&f) {
                Ok(coded) => self.send_retrying(coded),
                Err(e) => {
                    tracing::error!("measurement {meas}: kept frame not encodable: {e}");
                    false
                }
            };
            if !sent {
                tracing::warn!(
                    "measurement {meas}: a relabelled final frame could not be sent; its \
                     kept result goes"
                );
                self.drop_kept(meas);
                return;
            }
        }
    }

    /// Hands `coded` to the I/O thread as a job's final frame is: a full queue is woken
    /// and tried again, [`jobs::FINAL_TRIES`] times.
    pub(super) fn send_retrying(&self, coded: ac2_proto::CodedFrame) -> bool {
        for _ in 0..jobs::FINAL_TRIES {
            if self.s.frames.send(coded.clone()).is_ok() {
                self.s.outbox.wake();
                return true;
            }
            self.s.outbox.wake();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        false
    }

    pub(super) fn stop_all_jobs(&mut self) {
        let ids: Vec<MeasId> = self.jobs.keys().copied().collect();
        for id in ids {
            self.stop_job(id);
        }
        // The kept results go, and the callers clear the slots: a stopped measurement that
        // kept one or had frames on view gets a new config rev, so the views drop the
        // frames they hold of it as a capture now refuses it.
        for id in self.kept.clear() {
            if let Ok(m) = self.meas(id)
                && !m.running
            {
                let mut m = m.clone();
                m.config_rev = Rev(self.store.rev().0 + 1);
                self.commit(Change::Measurement(Patch::Set(m)));
            }
        }
        if let Some(h) = self.timing_job.take() {
            if let Some(rt) = &self.stream {
                rt.fanout.detach(h.fanout_id);
            }
            drop(h);
        }
    }

    /// Starts the stream input meters; the fan-out publishes them, they stop with it.
    pub(super) fn start_stream_levels(&self) {
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        // The stream's pairs follow `stream.inputs` through the policy; the seed only
        // decorrelates the goniometers' sampling positions between pairs, parts and streams.
        let n = rt.input_map.len();
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let opened = wall_ns();
        let seed = opened ^ u64::from(rt.epoch.0);
        let parts = stream_meters::groups(n, stream_meters::worker_count(n, cores))
            .into_iter()
            .enumerate()
            .map(|(w, own)| {
                let c = Captured {
                    idx: (0..n).collect(),
                    channels: rt.input_map.clone(),
                    device: rt.open.input_device.clone(),
                    sample_rate: rt.sample_rate,
                };
                let seed = seed ^ (w as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                Programme::part(
                    c,
                    Declared::Stream,
                    Arc::clone(&self.levels),
                    seed,
                    own,
                    opened,
                )
            })
            .collect();
        let workers = match stream_meters::spawn(parts, Arc::clone(&self.levels), &rt.fanout) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!("cannot start the stream meters: {e}");
                return;
            }
        };
        rt.fanout.start_levels(
            self.job_env(rt),
            rt.input_map.clone(),
            RemoteRows {
                inputs: rt.open.config.remote_inputs.clone(),
                peers: Arc::clone(&self.remote.peer_levels),
            },
            self.store.rev(),
            workers,
            Arc::clone(&self.remote.local_clock),
        );
    }

    pub(super) fn start_timing_job(&mut self) {
        // Drift belongs to the two clocks of one stream; a stream just opened has shown none,
        // whether or not it has a loopback to show one on.
        let mut t = self.store.state().timing;
        if t.drift.take().is_some() {
            self.commit(Change::Timing(t));
        }
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let Some(lb) = rt.open.config.loopback else {
            return;
        };
        let (Some(history), Some(idx)) = (rt.history.clone(), block_index(&rt.input_map, lb.input))
        else {
            return;
        };
        let a = jobs::timing::Timing::new(
            rt.sample_rate,
            lb,
            idx,
            history,
            self.s.to_self.clone(),
            rt.epoch,
            self.store.state().timing,
        );
        let fid = self.ids.fanout();
        match jobs::spawn("ac2d-timing".into(), self.job_env(rt), fid, Box::new(a)) {
            Ok((h, tx)) => {
                rt.fanout.attach(fid, tx);
                self.timing_job = Some(h);
            }
            Err(e) => tracing::error!("cannot start the timing monitor: {e}"),
        }
    }

    /// Applies `delay`. An explicit operator value drops the last finding: it no longer
    /// describes the applied delay, and a refusal must not keep showing as the reason there
    /// is no delay. The operator's insert or value resolves an ambiguous finding, so tracking
    /// resumes (decision 1c); a delay tracking moved changes neither.
    ///
    /// An insert is a new arrival: nothing is nudged from it. A nudge or a typed value moves
    /// the applied delay away from the arrival and keeps the arrival, so the view moves this
    /// curve alone: a typed value is the operator's refinement of where this measurement
    /// should sit, the same act as a run of steps, while only the finder knows an arrival.
    /// Tracking moves the arrival and keeps the operator's offset from it: its `delay`
    /// already includes that offset. A value set while no arrival was known is no offset: it
    /// stands for the arrival ([`arrival_unknown`]) until tracking finds the real one.
    pub(super) fn set_delay(
        &mut self,
        meas: MeasId,
        delay: Seconds,
        source: DelaySource,
    ) -> Result<ReplyBody, ProtoError> {
        self.transfer_delay(meas)?;
        check_delay("delay", delay)?;
        let Some(fs) = self.stream.as_ref().map(|r| f64::from(r.sample_rate)) else {
            return Err(invalid(
                "no open stream: the delay in samples depends on its sample rate",
            ));
        };
        let samples = delay_samples(delay.0, fs);
        let mut d = self.transfer_delay(meas)?.clone();
        let nudged = delay_samples(
            nudged_at(source, d.applied_samples, d.nudged_samples, samples) / fs,
            fs,
        );
        if (nudged / fs).abs() > MAX_DELAY_S {
            return Err(invalid(format!(
                "the delay may be nudged by at most ±{MAX_DELAY_S} s from the arrival"
            )));
        }
        // Only a value that moves moves the rev, to this commit's (the reply's, the first
        // commit below): frames computed under the same value still describe it.
        let moved = samples != d.applied_samples || nudged != d.nudged_samples;
        let rev = if moved {
            Rev(self.store.rev().0 + 1)
        } else {
            d.rev
        };
        let operator = !matches!(source, DelaySource::Tracking | DelaySource::Slip);
        d.rev = rev;
        d.applied = Seconds(samples / fs);
        d.applied_samples = samples;
        d.nudged = Seconds(nudged / fs);
        d.nudged_samples = nudged;
        if operator {
            d.awaiting_pick = false;
        }
        if matches!(source, DelaySource::Insert | DelaySource::Typed) {
            self.cross_resolved(meas);
        }
        // A running transfer's averages start over at a new delay: a stopped one's kept
        // result no longer describes it.
        if moved {
            self.drop_kept(meas);
        }
        if let Some(j) = self.jobs.get(&meas) {
            j.send(JobCmd::SetDelay {
                samples,
                seconds: samples / fs,
                nudged_samples: nudged,
                rev,
                resume: operator,
            });
        }
        let committed = self.commit(Change::Delay(Patch::Set(d)));
        // Not the store's rev by now: a change to a saved session has the autosave turn
        // pending in a commit of its own, right after this one.
        debug_assert!(
            !moved || committed == rev,
            "the delay's rev is its commit's"
        );
        // A typed value is no finding's arrival: the finding no longer describes the delay.
        if source == DelaySource::Typed {
            self.drop_finding(meas);
        }
        Ok(ReplyBody::Delay(self.transfer_delay(meas)?.clone()))
    }

    pub(super) fn start_find(
        &mut self,
        meas: MeasId,
        band: FinderBand,
        observation: Option<Seconds>,
    ) -> Result<u64, ProtoError> {
        self.transfer_delay(meas)?;
        let job = self.jobs.get(&meas).ok_or_else(|| {
            invalid("the measurement is not running; the finder needs live audio")
        })?;
        let fs = self
            .stream
            .as_ref()
            .map(|r| f64::from(r.sample_rate))
            .ok_or_else(|| invalid("no open stream"))?;
        let band = conv::finder_band(band);
        check_find(band, observation.map(|o| o.0), fs)?;
        let token = self.ids.token();
        job.send(JobCmd::Find {
            token,
            band,
            observation: observation.map(|o| o.0),
        });
        Ok(token)
    }

    pub(super) fn finish_find(&mut self, token: u64, result: Result<Found, String>) {
        let Some(p) = self.pending.finds.remove(&token) else {
            return;
        };
        let fs = self.stream.as_ref().map(|r| f64::from(r.sample_rate));
        let reply = match (result, fs) {
            (Err(e), _) => Err(invalid(format!("delay finder: {e}"))),
            (Ok(_), None) => Err(invalid("the stream closed")),
            // Said in the reply alone: the finder did not run, so the measurement's finding,
            // an awaited pick and tracking stay as they were.
            (
                Ok(Found::GeneratorStopped {
                    band,
                    observation_s,
                }),
                Some(_),
            ) => Ok(ReplyBody::DelayFinding(conv::generator_stopped(
                p.meas,
                band,
                observation_s,
                WallNs(wall_ns()),
            ))),
            (Ok(Found::Ran(r)), Some(fs)) => {
                let f = conv::delay_finding(p.meas, &r, fs, WallNs(wall_ns()));
                match self.transfer_delay(p.meas).cloned() {
                    Err(e) => Err(e),
                    Ok(mut d) => {
                        // The job paused tracking on an ambiguous result (1c): the delay
                        // says so first, then the finding the pick is made from.
                        d.awaiting_pick = matches!(f.outcome, DelayOutcome::Ambiguous { .. });
                        self.cross_found(p.meas, &f.outcome);
                        self.commit(Change::Delay(Patch::Set(d)));
                        self.commit_finding(f.clone());
                        Ok(ReplyBody::DelayFinding(f))
                    }
                }
            }
        };
        self.answer(&p.route, &p.client, p.id, reply, Instant::now());
    }

    pub(super) fn tracked(&mut self, meas: MeasId, epoch: StreamEpoch, samples: f64) {
        let Some(fs) = self
            .stream
            .as_ref()
            .filter(|r| r.epoch == epoch)
            .map(|r| f64::from(r.sample_rate))
        else {
            return;
        };
        let Some(d) = self.delay_of(meas) else {
            return;
        };
        // `samples` is the arrival; the operator's nudge from it stays on top. A move smaller
        // than the tracker's own scatter would only shuffle the fraction's phase rotation
        // back and forth without aligning anything better.
        let offset = if arrival_unknown(d.applied_samples, d.nudged_samples) {
            0.0
        } else {
            d.nudged_samples
        };
        if d.tracking
            && ((d.applied_samples - d.nudged_samples) - samples).abs() > TRACK_TOLERANCE_SAMPLES
            && let Err(e) = self.set_delay(
                meas,
                Seconds((samples + offset) / fs),
                DelaySource::Tracking,
            )
        {
            tracing::warn!("tracked delay not applied: {}", e.msg);
        }
    }
}

/// The operator set `d` by hand before any arrival was found: all of it is counted as offset
/// from an arrival at 0. An arrival found at exactly 0 looks the same; tracking that keeps
/// finding it there reports no move, so an offset from it stays.
fn arrival_unknown(applied: f64, nudged: f64) -> bool {
    nudged != 0.0 && applied == nudged
}

/// The offset from the arrival, samples, once a delay of `applied` with `nudged` of it as
/// offset is set to `to` by `source`.
fn nudged_at(source: DelaySource, applied: f64, nudged: f64, to: f64) -> f64 {
    match source {
        DelaySource::Insert => 0.0,
        DelaySource::Nudge | DelaySource::Typed => nudged + to - applied,
        DelaySource::Tracking if arrival_unknown(applied, nudged) => 0.0,
        DelaySource::Slip if arrival_unknown(applied, nudged) => to,
        DelaySource::Tracking | DelaySource::Slip => nudged,
    }
}

/// The measurement `m` as its job starts with it under `stamp` ([`Control::job_stamp`]), in
/// stream `epoch`.
fn job_ctx<C>(m: &Measurement, stamp: Rev, epoch: StreamEpoch, cfg: C) -> jobs::JobCtx<C> {
    jobs::JobCtx {
        meas: m.id,
        cfg,
        config_rev: stamp,
        epoch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A delay typed with no arrival known stays the stand-in for it through corrections,
    /// steps and slips, until tracking finds the arrival; an offset from a known one stays.
    #[test]
    fn a_value_with_no_arrival_known_is_no_offset() {
        let (mut applied, mut nudged) = (0.0, 0.0);
        for (source, to) in [
            (DelaySource::Typed, 150.0),
            (DelaySource::Typed, 119.0),
            (DelaySource::Nudge, 120.0),
            (DelaySource::Slip, 355.0),
        ] {
            nudged = nudged_at(source, applied, nudged, to);
            applied = to;
            assert!(arrival_unknown(applied, nudged), "{source:?}");
        }
        nudged = nudged_at(DelaySource::Tracking, applied, nudged, 355.0);
        assert_eq!(nudged, 0.0);
        for (source, to, want) in [
            (DelaySource::Typed, 360.0, 5.0),
            (DelaySource::Slip, 370.0, 5.0),
            (DelaySource::Tracking, 380.0, 5.0),
            (DelaySource::Insert, 380.0, 0.0),
        ] {
            nudged = nudged_at(source, applied, nudged, to);
            applied = to;
            assert_eq!(nudged, want, "{source:?}");
        }
    }
}
