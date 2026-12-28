//! Sound level meter job (`spl` and `leq` frames). Levels are dBFS, or dB SPL when a
//! sensitivity calibration applies to the input; the input's mic curve, when on, runs as a
//! minimum-phase filter before frequency weighting (`docs/design/q7-calibration.md` §6).
//!
//! Besides the meter, every second goes into the meter's log and its rolling Leq windows
//! (`docs/design/leq.md`); a window going over its limit or recovering is reported to the
//! control thread, which keeps the `spl_log` entity. Reset is a display operation of
//! the meter: the log and the windows carry on through it.

#[cfg(test)]
mod band_history_tests;
mod bands;
pub(crate) use bands::limits_at_mic;
#[cfg(test)]
mod drift_tests;
mod frames;
#[cfg(test)]
mod gap_tests;
mod runs;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;

use ac2_core::leq::{
    Judgement, Latch, PEAK_HOLD_S, RecentPeaks, RollingLeq, Second, WindowSpec, judge, judge_window,
};
use ac2_core::spl::{SplMeter, SplMeterConfig};
use ac2_proto::frame::{BandLeqFrame, FrameData, LeqPeak, ProtectionFlags};
use ac2_proto::model::{
    AlarmSubject, CueSubject, LeqAlarm, LeqAlarmKind, LeqConfig, LeqJudgement, LogClock,
    PeakQuantity, PositionCorrection, SplConfig, SplLogRow,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{DbSpl, Dbfs, MeasId, Rev, Seconds, WallNs};

use super::{
    Analysis, Due, Emitter, Flush, JobCmd, JobCtx, LevelsMeter, Pace, StampArgs, channel_f64,
};
use crate::calstore::InputCal;
use crate::control::{ControlMsg, Judged};
use crate::conv;
use crate::fanout::Block;
use crate::hostclock::SharedHostClock;
use crate::leq_log::{self, SharedLog};

const NS: f64 = 1e9;

// The frame states the hold the job judges peaks over.
const _: () = assert!(PEAK_HOLD_S as u32 == LeqPeak::HOLD_S);

/// Most `spl` frames per second. The fastest time weighting (F, 125 ms) moves little in
/// 50 ms, and the number on screen updates every half second or slower (it holds a reading
/// for its display period), so faster frames would only cost battery. Lmax, Lmin, Lpeak and
/// Leq cover the whole interval since the meter's reset, not the time between frames, so
/// no peak falls between two frames.
pub(crate) const SPL_FPS: u32 = 20;

pub(crate) struct Spl {
    meas: MeasId,
    cfg: SplConfig,
    fs: f64,
    idx: usize,
    meter: SplMeter,
    cal: InputCal,
    /// The input's sensitivity as last known (inner `None` uncalibrated).
    in_force: Option<Option<f64>>,
    config_rev: Rev,
    applied_at: Option<u64>,
    levels: LevelsMeter,
    buf: Vec<f64>,
    end: Option<u64>,
    wall: u64,
    leq: LeqWindows,
    /// The band meter, while configured.
    band: Option<bands::BandMeter>,
    /// Advances whenever the reading may have changed: a block metered, a command.
    generation: u64,
    pace: Pace,
    /// How far the stream feeding this job has captured (the fan-out's newest block end, in
    /// the stream's sample index, which a remote input's joined blocks share): the audio
    /// clock the runs' suspend check reads ([`runs::RunIndex::drifted`]).
    captured: Arc<AtomicU64>,
}

/// The meter's one-second integration, its log and its rolling windows.
struct LeqWindows {
    ring: RollingLeq,
    cfg: LeqConfig,
    log: SharedLog,
    to_control: Sender<ControlMsg>,
    /// Sample index of the current second's first sample; `None` before the first block.
    second_start: Option<u64>,
    /// One past the newest sample integrated.
    next: u64,
    /// Wall clock of `next` (ns), from the newest block.
    next_wall: u64,
    judgements: Vec<LeqJudgement>,
    /// Per window: the judgement with hysteresis (`ac2_core::leq::Latch`).
    latches: Vec<Latch>,
    /// Per window: filling and on course to end over its limit (judged near).
    on_course: Vec<bool>,
    /// The newest seconds' LCpeak and LAFmax, which the peak limits are judged on.
    peaks: RecentPeaks,
    /// Judgement of the LCpeak and LAFmax limits ([`PeakQuantity::ALL`] order).
    peak_judgements: [LeqJudgement; 2],
    /// The log's epoch the windows and judgements belong to.
    epoch: u64,
    done: Vec<Second>,
    /// A second completed since the last `leq` frame.
    fresh: bool,
    /// Where the seconds stand in the log; set when the first block arrives.
    runs: Option<runs::RunIndex>,
    host: SharedHostClock,
}

/// A latch holding what the `spl_log` entity says a window's state is, so a restarted job
/// carries the hysteresis on rather than reporting a recovery at once.
fn latch_of(j: LeqJudgement) -> Latch {
    Latch::holding(match j {
        LeqJudgement::Ok => Some(Judgement::Ok),
        LeqJudgement::Near => Some(Judgement::Near),
        LeqJudgement::Over => Some(Judgement::Over),
        LeqJudgement::NoLimit | LeqJudgement::NotCalibrated | LeqJudgement::CantTell => None,
    })
}

fn specs(cfg: &LeqConfig) -> Vec<WindowSpec> {
    cfg.windows
        .iter()
        .map(|w| WindowSpec {
            seconds: w.seconds().unwrap_or(1),
            weighting: conv::weighting(w.weighting),
        })
        .collect()
}

fn ring_for(cfg: &LeqConfig) -> RollingLeq {
    RollingLeq::new(&specs(cfg), cfg.horizon_seconds().unwrap_or(60))
}

/// What the job needs to keep a meter's log.
pub(crate) struct LeqSetup {
    pub(crate) log: SharedLog,
    pub(crate) to_control: Sender<ControlMsg>,
    /// The windows' judgements as the `spl_log` entity holds them: a restarted job
    /// reports only what changes from there.
    pub(crate) judgements: Vec<LeqJudgement>,
    /// The peak limits' judgements likewise ([`PeakQuantity::ALL`] order).
    pub(crate) peak_judgements: [LeqJudgement; 2],
    /// The host's clocks: the runs' boot clock, the rows' clock column, the band limits'
    /// day and night.
    pub(crate) host: SharedHostClock,
}

/// Index of `q` in [`PeakQuantity::ALL`].
fn q_index(q: PeakQuantity) -> usize {
    match q {
        PeakQuantity::LcPeak => 0,
        PeakQuantity::LafMax => 1,
    }
}

impl LeqWindows {
    fn new(cfg: LeqConfig, setup: LeqSetup) -> Self {
        let n = cfg.windows.len();
        let mut judgements = setup.judgements;
        judgements.resize(n, LeqJudgement::NoLimit);
        let epoch = leq_log::lock(&setup.log).epoch();
        Self {
            ring: ring_for(&cfg),
            cfg,
            log: setup.log,
            to_control: setup.to_control,
            second_start: None,
            next: 0,
            next_wall: 0,
            on_course: vec![false; judgements.len()],
            latches: judgements.iter().map(|j| latch_of(*j)).collect(),
            judgements,
            peaks: RecentPeaks::default(),
            peak_judgements: setup.peak_judgements,
            epoch,
            done: Vec::with_capacity(4),
            fresh: false,
            runs: None,
            host: setup.host,
        }
    }

    /// The index of the second about to start (the one starting at `sample`).
    fn now_index(&self, sample: u64) -> u64 {
        self.runs.as_ref().map_or(0, |r| r.index_of(sample))
    }

    /// Wall clock of sample `s` (ns), from the newest block's.
    fn wall_of(&self, s: u64, fs: f64) -> u64 {
        let ds = (s as f64 - self.next as f64) / fs * NS;
        (self.next_wall as f64 + ds).max(0.0) as u64
    }

    /// Empties the windows and puts their states and the peak limits' back to their first:
    /// what they held is of another log, another sensitivity or another mic curve.
    fn start_over(&mut self, calibrated: bool) {
        self.ring.clear();
        self.judgements = self
            .cfg
            .windows
            .iter()
            .map(|w| leq_log::initial_judgement(w, calibrated))
            .collect();
        self.latches = vec![Latch::default(); self.judgements.len()];
        self.on_course = vec![false; self.judgements.len()];
        self.peaks.clear();
        self.peak_judgements =
            PeakQuantity::ALL.map(|q| leq_log::initial_peak_judgement(&self.cfg, q, calibrated));
        self.fresh = true;
    }

    fn set_config(&mut self, cfg: LeqConfig) {
        let old_cfg = std::mem::replace(&mut self.cfg, cfg);
        let old = std::mem::take(&mut self.judgements);
        // A window configured as before keeps its judgement, so an unchanged window
        // reports no transition.
        self.judgements = self
            .cfg
            .windows
            .iter()
            .map(|w| {
                old_cfg
                    .windows
                    .iter()
                    .position(|o| leq_log::same_window(o, w))
                    .and_then(|i| old.get(i).copied())
                    .unwrap_or(LeqJudgement::NoLimit)
            })
            .collect();
        self.latches = self.judgements.iter().map(|j| latch_of(*j)).collect();
        self.on_course = vec![false; self.judgements.len()];
        // A peak limit set as before keeps its state; a new or changed one is judged anew.
        for q in PeakQuantity::ALL {
            if !leq_log::same_peak(old_cfg.peaks.get(q), self.cfg.peaks.get(q)) {
                self.peak_judgements[q_index(q)] = LeqJudgement::NoLimit;
            }
        }
        self.ring = ring_for(&self.cfg);
        if let Some(start) = self.second_start {
            let now = self.now_index(start);
            leq_log::lock(&self.log).rebuild(&mut self.ring, &mut self.peaks, now);
        }
        self.fresh = true;
    }
}

impl Spl {
    pub(crate) fn new(
        ctx: JobCtx<SplConfig>,
        sample_rate: u32,
        idx: usize,
        cal: InputCal,
        leq: LeqSetup,
        captured: Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let JobCtx {
            meas,
            cfg,
            config_rev,
            ..
        } = ctx;
        let fs = f64::from(sample_rate);
        let mut meter = SplMeter::new(SplMeterConfig {
            fs,
            weighting: conv::weighting(cfg.weighting),
            time_weighting: conv::time_weighting(cfg.time_weighting),
            peak_weighting: conv::peak_weighting(cfg.peak_weighting),
        })
        .map_err(|e| e.to_string())?;
        let host = leq.host.clone();
        let leq = LeqWindows::new(cfg.leq.clone(), leq);
        let band = cfg.bands.clone().and_then(|b| {
            bands::BandMeter::new(
                *b,
                fs,
                cfg.leq.horizon_seconds().unwrap_or(60),
                &leq.log,
                host,
            )
        });
        if let Some(c) = &cal.correction {
            meter.set_correction(Some(&c.design_fir(fs)));
        }
        Ok(Self {
            levels: LevelsMeter::new(vec![idx], vec![cfg.input], sample_rate),
            meas,
            cfg,
            fs,
            idx,
            meter,
            in_force: cal.known.then_some(cal.sensitivity),
            cal,
            config_rev,
            applied_at: None,
            buf: Vec::new(),
            end: None,
            wall: 0,
            leq,
            band,
            generation: 0,
            pace: Pace::new(std::time::Duration::from_secs_f64(1.0 / f64::from(SPL_FPS))),
            captured,
        })
    }

    fn set_cal(&mut self, cal: InputCal) {
        // While a remote input's rig is not heard the last sensitivity and mic curve stand.
        if !cal.known {
            let (correction, curve) = (self.cal.correction.take(), self.cal.curve.take());
            self.cal = InputCal {
                correction,
                curve,
                ..cal
            };
            return;
        }
        let other_curve = cal.curve_key() != self.cal.curve_key();
        let was_known = self.in_force.is_some();
        let other_sensitivity = self
            .in_force
            .is_some_and(|old| !leq_log::same_sensitivity(old, cal.sensitivity));
        self.in_force = Some(cal.sensitivity);
        self.cal = cal;
        if other_curve {
            let taps = self.cal.correction.as_ref().map(|c| c.design_fir(self.fs));
            self.meter.set_correction(taps.as_deref());
            self.meter.restart();
            if let Some(bm) = &mut self.band {
                bm.integ.discard();
            }
        }
        // An interval or window over two sensitivities, or two curves, is a level of neither.
        if other_sensitivity {
            self.meter.reset_interval();
        }
        if other_curve || other_sensitivity {
            self.start_over(was_known);
        }
    }

    /// Empties the windows and refills them from the log, which adds nothing when the
    /// change ended it. Without a calibration known before (`was_known`: a remote input's
    /// rig is heard for the first time) nothing changed: the log goes on, and so do the
    /// windows' states read back from it; only the seconds since the start go.
    fn start_over(&mut self, was_known: bool) {
        if was_known {
            self.leq.start_over(self.cal.sensitivity.is_some());
            if let Some(bm) = &mut self.band {
                bm.start_over();
            }
        }
        let Some(start) = self.leq.second_start else {
            return;
        };
        let now = self.leq.now_index(start);
        let l = &mut self.leq;
        leq_log::lock(&l.log).rebuild(&mut l.ring, &mut l.peaks, now);
        if let Some(bm) = &mut self.band {
            bm.rebuild(&l.log, now, l.wall_of(start, self.fs));
        }
    }

    /// Feeds the block to the meter, whose weighted signal also makes the one-second
    /// integration; logs and judges every completed second.
    fn push_meter(&mut self, b: &Block) {
        let fs = self.fs;
        let l = &mut self.leq;
        let meter = &mut self.meter;
        let band = &mut self.band;
        let wall_ns = l.host.wall_of(b.wall_ns);
        let block_wall = (wall_ns as f64 - f64::from(b.frames) / fs * NS).max(0.0) as u64;
        let per = meter.seconds().samples_per_second();
        let captured = self.captured.load(Ordering::Acquire);
        let boot = crate::hostclock::boot_ms();
        match l.second_start {
            None => {
                // A run starts: the windows carry on from the log, what it holds from
                // before this job (another run of the meter, a loaded session) placed by
                // index, never across an unknown gap.
                l.second_start = Some(b.start_sample);
                l.next = b.start_sample;
                l.next_wall = block_wall;
                let mut runs = runs::RunIndex::new(self.meas, l.host.clone(), per);
                let first = {
                    let mut log = leq_log::lock(&l.log);
                    let s = runs.begin(&mut log, b.start_sample, block_wall);
                    log.rebuild(&mut l.ring, &mut l.peaks, s.first);
                    s.first
                };
                runs.journal();
                runs.drifted(boot, captured, fs);
                l.runs = Some(runs);
                if let Some(bm) = band {
                    bm.second_start = Some(b.start_sample);
                    bm.rebuild(&l.log, first, block_wall);
                }
            }
            Some(start)
                if l.runs
                    .as_mut()
                    .is_some_and(|r| r.drifted(boot, captured, fs)) =>
            {
                // The boot clock ran ahead of the audio (a suspend the backend did not
                // report): the run ends and a new one starts with the gap the boot clock
                // measured; the windows age by it.
                let wall = l.wall_of(start, fs);
                let first = {
                    let mut log = leq_log::lock(&l.log);
                    let s = l
                        .runs
                        .as_mut()
                        .map_or(0, |r| r.begin(&mut log, start, wall).first);
                    log.rebuild(&mut l.ring, &mut l.peaks, s);
                    s
                };
                if let Some(r) = l.runs.as_mut() {
                    r.journal();
                }
                if let Some(bm) = band {
                    bm.rebuild(&l.log, first, wall);
                }
                if b.start_sample > l.next {
                    let lost = b.start_sample - l.next;
                    let done = &mut l.done;
                    meter.skip(lost, |s| done.push(s));
                    if let Some(bm) = band {
                        let done = &mut bm.done;
                        bm.integ.skip(lost, |s| done.push(s));
                    }
                }
            }
            Some(_) if b.start_sample > l.next => {
                // Lost samples: the second grid moves on without energy or measured time.
                let lost = b.start_sample - l.next;
                let done = &mut l.done;
                meter.skip(lost, |s| done.push(s));
                if let Some(bm) = band {
                    let done = &mut bm.done;
                    bm.integ.skip(lost, |s| done.push(s));
                }
            }
            Some(_) => {}
        }
        l.next = b.start_sample;
        l.next_wall = block_wall;
        let done = &mut l.done;
        // A remote input's missing samples are lost samples like a local gap's: the zeros
        // standing in for them would integrate as silence and read the level low.
        let frames = self.buf.len();
        let gaps = b.marks.gaps(self.idx).iter().map(|g| {
            let (a, z) = (g.start as usize, g.end as usize);
            a.min(frames)..z.min(frames)
        });
        let mut at = 0;
        for g in gaps.chain(std::iter::once(frames..frames)) {
            let whole = &self.buf[at..g.start.max(at)];
            match band.as_mut() {
                // The band filters take the meter's mic-curve corrected signal before its
                // frequency weighting: band limits are on unweighted levels.
                Some(bm) => {
                    let (integ, bdone) = (&mut bm.integ, &mut bm.done);
                    meter.process_tapped(
                        whole,
                        |s| done.push(s),
                        |x| integ.process(x, |s| bdone.push(s)),
                    );
                }
                None => meter.process(whole, |s| done.push(s)),
            }
            let lost = g.len() as u64;
            if lost > 0 {
                meter.skip(lost, |s| done.push(s));
                if let Some(bm) = band.as_mut() {
                    let bdone = &mut bm.done;
                    bm.integ.skip(lost, |s| bdone.push(s));
                }
            }
            at = g.end.max(at);
        }
        l.next = b.end_sample();
        l.next_wall = wall_ns;
        self.push_bands();
        if self.leq.done.is_empty() {
            return;
        }
        let per = self.meter.seconds().samples_per_second();
        let seconds = std::mem::take(&mut self.leq.done);
        let curve = self.cal.curve_key();
        for s in &seconds {
            let start = self.leq.second_start.unwrap_or(0);
            let end = start + per;
            self.leq.second_start = Some(end);
            let wall = self.leq.wall_of(start, fs);
            let mut log = leq_log::lock(&self.leq.log);
            let new_log = log.epoch() != self.leq.epoch;
            if let (true, Some(runs)) = (new_log, self.leq.runs.as_mut()) {
                // `spl.log_new`: the new log's first run starts at this second.
                runs.begin(&mut log, start, wall);
            }
            let placed = self
                .leq
                .runs
                .as_mut()
                .map(|r| r.second(&mut log, start, wall));
            // Rows are logged with their input's sensitivity: while it is not known the
            // second is a gap.
            let logged = self.cal.known && log.is_at(self.cal.sensitivity, curve);
            let row = (s.measured > 0.0 && logged).then(|| SplLogRow {
                second: placed.map_or(0, |p| p.second),
                run: placed.map_or(0, |p| p.run),
                start: WallNs(wall),
                clock: placed.map_or(LogClock::NOT_STATED, |p| p.clock),
                gap: None,
                measured: Seconds(s.measured),
                laeq: Dbfs(s.level_dbfs(ac2_core::weighting::Weighting::A)),
                lceq: Dbfs(s.level_dbfs(ac2_core::weighting::Weighting::C)),
                lzeq: Dbfs(s.level_dbfs(ac2_core::weighting::Weighting::Z)),
                lcpeak: Dbfs(s.lcpeak_dbfs()),
                lafmax: Dbfs(s.lafmax_dbfs()),
                sensitivity: self.cal.sensitivity.map(ac2_proto::units::Db),
                position: self.position(),
            });
            let (epoch, first) = {
                if let Some(row) = row {
                    log.push_row(row);
                }
                (log.epoch(), row.is_some() && log.total() == 1)
            };
            drop(log);
            if let Some(r) = self.leq.runs.as_mut() {
                r.journal();
            }
            if new_log {
                // `spl.log_new` started a new log: the windows and their states start over
                // with it (the control thread reset the entity to the same states).
                self.leq.epoch = epoch;
                self.leq.start_over(self.cal.sensitivity.is_some());
            }
            self.leq.ring.push(*s);
            self.leq.peaks.push(s);
            if first {
                self.report(WallNs(self.leq.wall_of(end, fs)), Vec::new());
            }
            self.judge(WallNs(self.leq.wall_of(end, fs)));
        }
        self.leq.done = seconds;
        self.leq.done.clear();
        self.leq.fresh = true;
    }

    /// Logs and judges the band meter's completed seconds; alarms go to the control thread.
    fn push_bands(&mut self) {
        let Some(bm) = &mut self.band else {
            return;
        };
        if bm.done.is_empty() {
            return;
        }
        let per = self.meter.seconds().samples_per_second();
        let mut seconds = std::mem::take(&mut bm.done);
        let curve = self.cal.curve_key();
        let mut alarms = Vec::new();
        let (mut changed, mut at) = (false, None);
        for s in &seconds {
            let start = bm.second_start.unwrap_or(0);
            let end = start + per;
            bm.second_start = Some(end);
            let span = (
                self.leq.wall_of(start, self.fs),
                self.leq.wall_of(end, self.fs),
            );
            let stamp = bands::Stamp {
                second: self.leq.now_index(start),
                run: self.leq.runs.as_ref().map_or(0, runs::RunIndex::run),
                logged: self.cal.known,
                curve,
            };
            changed |= bm.second(
                s,
                span,
                stamp,
                &self.leq.log,
                self.cal.sensitivity,
                &mut alarms,
            );
            at = Some(WallNs(span.1));
        }
        seconds.clear();
        bm.done = seconds;
        if let (true, Some(at)) = (changed, at) {
            self.report(at, alarms);
        }
    }

    /// Takes a new band meter configuration: a meter turned on carries on from the log on
    /// the meter's second grid; a changed one rebuilds its windows from the log, unless only
    /// the correction or the warn margin changed.
    fn set_bands(&mut self, cfg: Option<ac2_proto::model::BandLeqConfig>) {
        let horizon = self.cfg.leq.horizon_seconds().unwrap_or(60);
        match (cfg, &mut self.band) {
            (None, _) => self.band = None,
            (Some(c), Some(bm)) if bm.same_windows(&c) && bm.horizon() == horizon => {
                bm.set_light(c);
            }
            (Some(c), _) => {
                let host = self.leq.host.clone();
                self.band = bands::BandMeter::new(c, self.fs, horizon, &self.leq.log, host);
                if let (Some(bm), Some(start)) = (&mut self.band, self.leq.second_start) {
                    // On the meter's second grid: the integrator starts as far into the
                    // current second as the meter is, without energy for that part.
                    let into = self.meter.seconds().position();
                    bm.integ.skip(into, |_| {});
                    bm.second_start = Some(start);
                    let now = self.leq.now_index(start);
                    bm.rebuild(&self.leq.log, now, self.leq.wall_of(start, self.fs));
                }
            }
        }
    }

    fn band_frame(&self) -> Option<BandLeqFrame> {
        let bm = self.band.as_ref()?;
        Some(bm.frame(
            self.meas,
            self.cal.sensitivity,
            self.cal.status,
            self.meter.has_correction(),
        ))
    }

    /// The measuring-position correction in force: the configured one while calibrated (a
    /// correction to dB SPL means nothing on dBFS).
    fn position(&self) -> Option<PositionCorrection> {
        self.cfg.position.filter(|_| self.cal.sensitivity.is_some())
    }

    /// What turns the dBFS energy levels into the reported unit: the sensitivity and the
    /// position correction's energy difference; `None` uncalibrated.
    fn level_offset(&self) -> Option<f64> {
        self.cal
            .sensitivity
            .map(|s| s + self.position().map_or(0.0, |p| p.level.0))
    }

    /// The same for the peak levels (the correction's peak difference).
    fn peak_offset(&self) -> Option<f64> {
        self.cal
            .sensitivity
            .map(|s| s + self.position().map_or(0.0, |p| p.peak.0))
    }

    /// The offset of peak quantity `q`.
    fn offset_of(&self, q: PeakQuantity) -> Option<f64> {
        match q {
            PeakQuantity::LcPeak => self.peak_offset(),
            PeakQuantity::LafMax => self.level_offset(),
        }
    }

    /// The correction included in `q`'s level.
    fn position_of(&self, q: PeakQuantity) -> Option<ac2_proto::units::Db> {
        self.position().map(|p| match q {
            PeakQuantity::LcPeak => p.peak,
            PeakQuantity::LafMax => p.level,
        })
    }

    /// Judges every window after a second (a filling window on its budget,
    /// [`judge_window`]) and the peak limits; transitions go to the control thread.
    fn judge(&mut self, at: WallNs) {
        let offset = self.level_offset();
        let window_position = self.position().map(|p| p.level);
        let mut alarms = Vec::new();
        let mut changed = false;
        for (i, w) in self.leq.cfg.windows.iter().enumerate() {
            let v = self.leq.ring.value(i);
            let latch = &mut self.leq.latches[i];
            let verdict = match (w.limit, offset) {
                (Some(limit), Some(o)) => latch.judge(
                    judge_window(&v, o, limit.0, w.warn_margin.0),
                    v.leq_dbfs + o,
                    limit.0,
                    w.warn_margin.0,
                ),
                _ => {
                    *latch = Latch::default();
                    None
                }
            };
            self.leq.on_course[i] = verdict.is_some_and(|v| v.on_course);
            let j = match (w.limit, offset) {
                (None, _) => LeqJudgement::NoLimit,
                (Some(_), None) => LeqJudgement::NotCalibrated,
                (Some(_), Some(_)) => match verdict.map(|v| v.judgement) {
                    None | Some(Judgement::Ok) => LeqJudgement::Ok,
                    Some(Judgement::Near) => LeqJudgement::Near,
                    Some(Judgement::Over) => LeqJudgement::Over,
                },
            };
            let prev = self.leq.judgements[i];
            if j == prev {
                continue;
            }
            changed = true;
            self.leq.judgements[i] = j;
            let kind = match (prev, j) {
                (p, LeqJudgement::Over) if p != LeqJudgement::Over => Some(LeqAlarmKind::Over),
                (LeqJudgement::Over, LeqJudgement::Ok | LeqJudgement::Near) => {
                    Some(LeqAlarmKind::Recovered)
                }
                _ => None,
            };
            if let (Some(kind), Some(limit), Some(o)) = (kind, w.limit, offset) {
                alarms.push(LeqAlarm {
                    at,
                    subject: AlarmSubject::Window {
                        duration: w.duration,
                        weighting: w.weighting,
                    },
                    kind,
                    level: DbSpl(v.leq_dbfs + o),
                    limit,
                    position: window_position,
                });
            }
        }
        let held = self.leq.peaks.max_dbfs();
        for q in PeakQuantity::ALL {
            let i = q_index(q);
            let limit = self.leq.cfg.peaks.get(q);
            let o = self.offset_of(q);
            let level = held[i] + o.unwrap_or(0.0);
            // The hold is the dwell: a second over stays in the level judged for
            // PEAK_HOLD_S seconds, so no latch is needed on top.
            let j = match (limit, o) {
                (None, _) => LeqJudgement::NoLimit,
                (Some(_), None) => LeqJudgement::NotCalibrated,
                (Some(l), Some(_)) => match judge(level, l.limit.0, l.warn_margin.0) {
                    None | Some(Judgement::Ok) => LeqJudgement::Ok,
                    Some(Judgement::Near) => LeqJudgement::Near,
                    Some(Judgement::Over) => LeqJudgement::Over,
                },
            };
            let prev = self.leq.peak_judgements[i];
            if j == prev {
                continue;
            }
            changed = true;
            self.leq.peak_judgements[i] = j;
            let kind = match (prev, j) {
                (p, LeqJudgement::Over) if p != LeqJudgement::Over => Some(LeqAlarmKind::Over),
                (LeqJudgement::Over, LeqJudgement::Ok | LeqJudgement::Near) => {
                    Some(LeqAlarmKind::Recovered)
                }
                _ => None,
            };
            if let (Some(kind), Some(l)) = (kind, limit) {
                alarms.push(LeqAlarm {
                    at,
                    subject: AlarmSubject::Peak { quantity: q },
                    kind,
                    level: DbSpl(level),
                    limit: l.limit,
                    position: self.position_of(q),
                });
            }
        }
        // A cued meter reports every second: the levels a cue appends move on between
        // the changes.
        if changed || crate::control::has_cue(&self.cfg) {
            self.report(at, alarms);
        }
    }

    fn report(&self, at: WallNs, alarms: Vec<LeqAlarm>) {
        let _ = self.leq.to_control.send(ControlMsg::Leq {
            meas: self.meas,
            epoch: self.leq.epoch,
            config_rev: self.config_rev,
            at,
            judgements: self.leq.judgements.clone(),
            peak_judgements: self.leq.peak_judgements,
            alarms,
            judged: self.judged(),
        });
    }

    /// Every subject's judgement and level (dB SPL), for the OSC cues.
    fn judged(&self) -> Vec<Judged> {
        let offset = self.level_offset();
        let mut out = Vec::new();
        for (i, w) in self.leq.cfg.windows.iter().enumerate() {
            let level = offset.map_or(f64::NAN, |o| self.leq.ring.value(i).leq_dbfs + o);
            out.push(Judged::new(
                CueSubject::Window {
                    duration: w.duration,
                    weighting: w.weighting,
                },
                self.leq.judgements[i],
                level,
            ));
        }
        let held = self.leq.peaks.max_dbfs();
        for q in PeakQuantity::ALL {
            let level = self.offset_of(q).map_or(f64::NAN, |o| held[q_index(q)] + o);
            out.push(Judged::new(
                CueSubject::Peak { quantity: q },
                self.leq.peak_judgements[q_index(q)],
                level,
            ));
        }
        if let Some(bm) = &self.band {
            bm.judged(self.cal.sensitivity, &mut out);
        }
        out
    }
}

impl Analysis for Spl {
    fn freshness(&self) -> Option<super::fresh::Freshness> {
        // No curve result to capture.
        None
    }

    fn result_generation(&self) -> Option<u64> {
        // Not an operand of math traces.
        None
    }

    fn push(&mut self, b: &Block) {
        self.applied_at.get_or_insert(b.start_sample);
        channel_f64(b, self.idx, &mut self.buf);
        self.push_meter(b);
        self.generation += 1;
        self.levels.push(b);
        self.end = Some(b.end_sample());
        self.wall = self.leq.host.wall_of(b.wall_ns);
    }

    fn command(&mut self, c: JobCmd) {
        self.generation += 1;
        match c {
            JobCmd::Reset => self.meter.reset_interval(),
            JobCmd::Cal(cal) => self.set_cal(*cal),
            JobCmd::Spl { config, rev } => {
                self.config_rev = rev;
                self.meter.select(
                    conv::weighting(config.weighting),
                    conv::time_weighting(config.time_weighting),
                    conv::peak_weighting(config.peak_weighting),
                );
                // A cue edit leaves the windows as they are: it only changes what the
                // control thread sends about their states.
                let leq_changed = !leq_log::same_judging(&config.leq, &self.cfg.leq);
                let position_changed = config.position != self.cfg.position;
                let bands_changed = config.bands != self.cfg.bands;
                self.cfg = *config;
                let at = if self.wall > 0 {
                    self.wall
                } else {
                    self.leq.host.wall_ns()
                };
                if bands_changed || leq_changed {
                    // The horizon is the Leq configuration's.
                    self.set_bands(self.cfg.bands.as_deref().cloned());
                    let mut alarms = Vec::new();
                    let changed = self
                        .band
                        .as_mut()
                        .is_some_and(|bm| bm.judge(WallNs(at), self.cal.sensitivity, &mut alarms));
                    if changed {
                        self.report(WallNs(at), alarms);
                    }
                }
                if !leq_changed && !position_changed {
                    return;
                }
                if leq_changed {
                    self.leq.set_config(self.cfg.leq.clone());
                } else {
                    self.leq.fresh = true;
                }
                // The rebuilt windows are judged at once: a new limit below the level is
                // an alarm now, not a second later, and the next frame carries the state.
                self.judge(WallNs(at));
            }
            JobCmd::SetDelay { .. }
            | JobCmd::Find { .. }
            | JobCmd::Track { .. }
            | JobCmd::GeneratorEdge(_)
            | JobCmd::Stimulus
            | JobCmd::Tone(_)
            | JobCmd::Smoothing { .. }
            | JobCmd::Clocks(_)
            | JobCmd::LevelStep(_) => {}
        }
    }

    fn emit(&mut self, e: &Emitter) -> Flush {
        let Some(end) = self.end else {
            return Flush::Done;
        };
        let stamp = StampArgs {
            audio_sample: end.saturating_sub(1),
            config_rev: self.config_rev,
            applied_at: self.applied_at.unwrap_or(0),
            wall_ns: self.wall,
            grid_id: None,
            protection: if self.levels.any_clip_held() {
                ProtectionFlags::CLIP
            } else {
                ProtectionFlags::NONE
            },
        };
        let topic = Topic::Data {
            meas: self.meas,
            stream: Stream::Spl,
        };
        let due = self
            .pace
            .due(e, topic, self.generation, &stamp, std::time::Instant::now());
        if due == Due::Send && !e.send(stamp, FrameData::Spl(self.spl_frame())) {
            self.pace.unsent();
        }
        let leq_topic = Topic::Data {
            meas: self.meas,
            stream: Stream::Leq,
        };
        // A second not sent stays fresh, so a new subscriber gets the windows at once.
        if self.leq.fresh && e.wants(leq_topic) {
            self.leq.fresh = !e.send(stamp, FrameData::Leq(Box::new(self.leq_frame())));
        }
        let band_topic = Topic::Data {
            meas: self.meas,
            stream: Stream::BandLeq,
        };
        if self.band.as_ref().is_some_and(|b| b.fresh)
            && e.wants(band_topic)
            && let Some(f) = self.band_frame()
        {
            let sent = e.send(stamp, FrameData::BandLeq(Box::new(f)));
            if let Some(b) = &mut self.band {
                b.fresh = !sent;
            }
        }
        self.levels.send(e, self.meas, stamp);
        Flush::from_due(due)
    }

    fn capture(&mut self) -> Option<(StampArgs, FrameData)> {
        None
    }
}
