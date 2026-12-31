//! Transfer-function job: protection → MTW ladder → optional smoothing → `tf` frames, plus
//! the live IR ([`super::live_ir`]; formed only for a subscriber or a capture) and input meters. The measurement
//! input's mic curve, when on, is subtracted from the displayed magnitude (never the phase,
//! the IR or the delay finder: decision 7c).

use ac2_core::grid::LogGrid;
use ac2_core::mic_curve::Correction;
use ac2_core::mtw::{Mtw, MtwConfig, MtwFrame, SampleGate, Validity};
use ac2_core::protection::{BlockDecision, BlockLevels, Guard, ProtectionConfig};
use ac2_core::smoothing::{Smoother, SmoothingMode};
use ac2_proto::frame::{
    BinsFrame, FrameData, IrFrame, ProtectionFlags, TfFrame, TfMeta, ValidityMask,
};
use ac2_proto::grid::GridId;
use ac2_proto::model::{Delay, FreqRange, TransferConfig, TransferResolution};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{Hz, MeasId, Rev, Seconds};
use num_complex::Complex64;

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ac2_proto::units::{StreamEpoch, WallNs};

use super::bins::{Shared, StageStreams, send_final};
use super::cross_rig::{ClockGate, CrossEvent, CrossRig, Snapshot};
use super::finder::{Finder, RelockSeen};
use super::fresh::{self, Freshness, Renewal};
use super::live_ir::IrStage;
use super::routing::{Routing, RoutingCheck, RoutingLatch};
use super::stale::{self, At, Dates};
use super::tf_smooth::smoother;
use super::{
    Analysis, Due, Emitter, Flush, JobCmd, JobCtx, LevelsMeter, Pace, SmoothingChange, StampArgs,
};
use crate::control::ControlMsg;
use crate::conv;
use crate::fanout::Block;

pub(crate) struct Transfer {
    meas: MeasId,
    cfg: TransferConfig,
    fs: f64,
    ref_idx: usize,
    meas_idx: usize,
    mtw: Mtw,
    guard: Guard,
    smoother: Option<(Smoother, SmoothingMode)>,
    grid_id: GridId,
    /// Where the grid is finer than the stage serving it, with that stage's bin width;
    /// fixed by the layout and grid.
    unresolved: Vec<ac2_proto::model::BinRange>,
    /// Per column, the frequency its estimate belongs to; fixed by the layout and grid.
    column_hz: Arc<[f64]>,
    /// Each analysis stage's own bins, at the `bins` resolution only.
    bins: Option<StageStreams>,
    /// Span of the applied mic curve's points, if one is applied.
    mic_range: Option<FreqRange>,
    delay_s: f64,
    /// Applied delay in samples, fractions included.
    delay_samples: f64,
    /// The part of the applied delay the operator's nudges added to the arrival, samples.
    nudged_samples: f64,
    config_rev: Rev,
    applied_at: u64,
    apply_pending: bool,
    levels: LevelsMeter,
    routing: RoutingCheck,
    check_routing: RoutingLatch,
    rbuf: Vec<f32>,
    mbuf: Vec<f32>,
    end: Option<u64>,
    wall: u64,
    discontinuity_until: u64,
    weak_until: u64,
    finder: Finder,
    epoch: StreamEpoch,
    to_control: Sender<ControlMsg>,
    grid: LogGrid,
    /// Mic-curve correction per column.
    corr: Option<ColumnCorrection>,
    /// Advances whenever the result may have changed: a block averaged, a restart, a
    /// command.
    generation: u64,
    tf_pace: Pace,
    ir_pace: Pace,
    /// The newest MTW frame; its buffers are reused from frame to frame.
    frame: MtwFrame,
    /// Scratch for the smoother's corrected H1.
    hbuf: Vec<Complex64>,
    /// The live IR's own averages: it takes every block, delay and restart `mtw` takes.
    ir: IrStage,
    /// Protection flags of the newest emit, for a capture's stamp.
    last_prot: ProtectionFlags,
    /// Its channels are on two rigs: it averages only while their clocks agree.
    cross: Option<CrossRig>,
    /// When the averages last took in audio, and why not since.
    renewal: Renewal,
    dates: Dates,
}

/// The mic-curve correction at each column, in dB (subtracted from `mag`) and as the linear
/// gain that does the same to H1 before smoothing; both fixed until the curve changes.
struct ColumnCorrection {
    db: Vec<f64>,
    gain: Vec<f64>,
}

fn column_correction(grid: &LogGrid, c: &Correction) -> ColumnCorrection {
    let db: Vec<f64> = grid.frequencies().into_iter().map(|f| c.db(f)).collect();
    let gain = db.iter().map(|d| 10f64.powf(-d / 20.0)).collect();
    ColumnCorrection { db, gain }
}

/// The delay tracking compares its whole-sample estimates with: the arrival (the applied
/// delay less the operator's nudges, which are a deliberate offset from it and stay when the
/// arrival moves) to the nearest sample (tracking moves in whole samples; a fraction the
/// operator set stays until the arrival moves by a sample or more).
fn held(delay_samples: f64, nudged_samples: f64) -> i64 {
    (delay_samples - nudged_samples).round() as i64
}

/// How long the deepest MTW stage takes to fill from a restart, s: the span within which
/// late remote audio keeps the measurement from ever settling.
fn settle_s(mtw: &Mtw) -> f64 {
    mtw.layout()
        .stages
        .iter()
        .zip(mtw.stage_averaging())
        .map(|(s, a)| s.first_block_s() + s.hop_s() * a.full_blocks())
        .fold(0.0, f64::max)
}

/// Why a transfer job cannot start.
pub(crate) type StartError = String;

impl Transfer {
    pub(crate) fn new(
        ctx: JobCtx<TransferConfig>,
        sample_rate: u32,
        (ref_idx, meas_idx): (usize, usize),
        delay: &Delay,
        to_control: Sender<ControlMsg>,
        correction: Option<&Correction>,
        cross_rig: bool,
    ) -> Result<Self, StartError> {
        let JobCtx {
            meas,
            cfg,
            config_rev,
            epoch,
        } = ctx;
        let (delay_samples, delay_s, nudged_samples) =
            (delay.applied_samples, delay.applied.0, delay.nudged_samples);
        let fs = f64::from(sample_rate);
        let grid = LogGrid {
            ppo: cfg.grid().ppo,
            k_min: cfg.grid().k_min,
            k_max: cfg.grid().k_max,
        };
        let averaging = conv::tf_averaging(cfg.averaging).ok_or("invalid averaging")?;
        let mut mtw = Mtw::new(MtwConfig {
            sample_rate_hz: fs,
            ladder: conv::ladder(cfg.lf_window),
            depth: conv::depth(cfg.depth).ok_or("invalid depth policy")?,
            averaging,
            grid,
            delay_samples,
        })
        .map_err(|e| e.to_string())?;
        let smoother = smoother(grid, cfg.smoothing);
        let grid_id = ac2_proto::grid::GridDef::Log {
            ppo: grid.ppo,
            k_min: grid.k_min,
            k_max: grid.k_max,
        }
        .id();
        let mut finder = Finder::new(fs);
        finder.track(delay.tracking, held(delay_samples, nudged_samples));
        finder.set_paused(delay.awaiting_pick);
        let cross = cross_rig.then(|| {
            finder.clock_hold(true, false);
            CrossRig::new(fs, settle_s(&mtw))
        });
        let frame = mtw.frame();
        let unresolved = mtw
            .layout()
            .unresolved_bins(&grid)
            .into_iter()
            .map(|(lo, hi, bin)| ac2_proto::model::BinRange {
                lo_hz: Hz(lo),
                hi_hz: Hz(hi),
                bin_hz: Hz(bin),
            })
            .collect();
        let bins = (cfg.resolution == TransferResolution::Bins)
            .then(|| StageStreams::new(meas, &mtw, correction));
        // Every stage takes a block within its hop while fed, so the slowest hop bounds how
        // long a fed result goes without renewing; its averages span the settle time.
        let hop = mtw
            .layout()
            .stages
            .iter()
            .map(|s| s.hop_s())
            .fold(0.0, f64::max);
        let samples = |s: f64| (s * fs).ceil() as u64;
        // One bound for every stage: a shallow stage's own span (0.4 s at 48 kHz) is shorter
        // than the gaps between words, and a mark on it would come and go with them.
        let bound = fresh::bound(samples(hop), samples(settle_s(&mtw)));
        mtw.set_stale_after(bound);
        let stage = &mtw.layout().stages[0];
        let ir = IrStage::new(fs, averaging, stage, delay_samples, bound)?;
        Ok(Self {
            renewal: Renewal::new(bound),
            dates: Dates::default(),
            unresolved,
            column_hz: mtw.column_hz().into(),
            bins,
            corr: correction.map(|c| column_correction(&grid, c)),
            mic_range: correction.map(crate::conv::mic_range),
            generation: 0,
            tf_pace: Pace::new(Duration::ZERO),
            ir_pace: Pace::new(Duration::ZERO),
            frame,
            hbuf: Vec::new(),
            ir,
            last_prot: ProtectionFlags::NONE,
            grid,
            finder,
            epoch,
            to_control,
            levels: LevelsMeter::new(
                vec![ref_idx, meas_idx],
                vec![cfg.reference_input, cfg.measurement_input],
                sample_rate,
            ),
            meas,
            cfg,
            fs,
            ref_idx,
            meas_idx,
            mtw,
            guard: Guard::new(ProtectionConfig::default()),
            smoother,
            grid_id,
            delay_s,
            delay_samples,
            nudged_samples,
            config_rev,
            applied_at: 0,
            apply_pending: true,
            routing: RoutingCheck::default(),
            check_routing: RoutingLatch::default(),
            rbuf: Vec::new(),
            mbuf: Vec::new(),
            end: None,
            wall: 0,
            discontinuity_until: 0,
            weak_until: 0,
            cross,
        })
    }

    fn tell(&self, event: CrossEvent) {
        let _ = self.to_control.send(ControlMsg::CrossRig {
            meas: self.meas,
            epoch: self.epoch,
            event,
        });
    }

    /// The arrival: the applied delay less the operator's nudges, samples.
    fn arrival(&self) -> f64 {
        self.delay_samples - self.nudged_samples
    }

    /// The clocks between the rigs judged anew.
    fn set_gate(&mut self, gate: ClockGate) {
        let (end, arrival) = (self.end.unwrap_or(0), self.arrival());
        let Some(x) = &mut self.cross else {
            return;
        };
        match x.set_gate(gate, end, arrival) {
            Some(true) => {
                let held = x.held().is_some();
                // The fit spans the delay before the stop; a cue left on would outlive it.
                let drift_off = x.drift.clear();
                self.finder.clock_hold(true, false);
                self.tell(CrossEvent::Stopped { held });
                if drift_off {
                    self.tell(CrossEvent::Drift(None));
                }
            }
            Some(false) => {
                // Averages taken across the stop would mix two alignments; the framing
                // restarts too, as the blocks of the stop never reached the ladder.
                self.mtw.restart();
                self.ir.restart();
                self.renewal.start_over();
                let relock = x.relock();
                let tracking = self.finder.tracking();
                self.finder.clock_hold(false, relock && tracking);
                if relock && !tracking {
                    self.tell(CrossEvent::FindAgain);
                }
            }
            None => {}
        }
        self.watch_delay();
    }

    /// Between rigs whose clocks are judged the arrival is watched while tracking is off: a
    /// rate too small for the clocks' own bounds shows only in it.
    fn watch_delay(&mut self) {
        match self.cross.as_ref().map(CrossRig::gate) {
            Some(ClockGate::Run) => self.finder.watch(true),
            Some(ClockGate::RunStated) => self.finder.watch(false),
            Some(ClockGate::Stop { .. }) | None => {}
        }
    }

    /// The remote input slipped: the arrival moves by exactly the slip, without waiting for
    /// tracking to find it.
    fn slipped(&mut self, by: i64) {
        self.delay_samples += by as f64;
        self.delay_s = self.delay_samples / self.fs;
        self.ir.set_delay(self.delay_samples);
        if self.mtw.set_delay(self.delay_samples).restarted {
            self.renewal.start_over();
        }
        // The history straddles the slip: nothing before it lines up with what follows.
        self.finder.restart();
        self.finder
            .set_held(held(self.delay_samples, self.nudged_samples));
        self.finder.watch_slipped(by);
        if let Some(x) = &mut self.cross {
            x.slipped(by);
        }
        self.tell(CrossEvent::Slipped { by });
    }

    /// What a block means for a cross-rig job beyond its averages: late remote audio, its
    /// gaps, the kept results and the delay's drift.
    fn cross_block(&mut self, b: &Block, late: bool) {
        let end = b.end_sample();
        // Tracked, the arrival is the delay's; else where the watch sees it, once it does.
        let arrival = if self.finder.tracking() {
            Some(self.arrival())
        } else {
            self.finder.watched()
        };
        let filled = self.mtw.fill() > 0.0;
        let cols = [self.ref_idx, self.meas_idx];
        let Some(x) = &mut self.cross else {
            return;
        };
        let mut events = Vec::new();
        if late && let Some(on) = x.late.seen(b.start_sample) {
            events.push(CrossEvent::Late(on));
        }
        if let Some(on) = x.late.tick(end) {
            events.push(CrossEvent::Late(on));
        }
        for (i, &c) in cols.iter().enumerate() {
            for r in b.marks.gaps(c) {
                x.gaps.add(
                    i,
                    b.start_sample + u64::from(r.start),
                    u64::from(r.end - r.start),
                );
            }
        }
        if let Some(g) = x.gaps.tick(end) {
            events.push(CrossEvent::Gaps(g));
        }
        let t = end as f64 / self.fs;
        match arrival {
            Some(a) if x.running() && x.drift.due(t) => {
                if let Some(c) = x.drift.add(t, a / self.fs) {
                    events.push(CrossEvent::Drift(c));
                }
            }
            None if x.drift.clear() => events.push(CrossEvent::Drift(None)),
            _ => {}
        }
        let due = x.snapshot_due(end) && filled;
        for e in events {
            self.tell(e);
        }
        if due {
            let (shown, raw) = (self.tf_frame(true), self.tf_frame(false));
            let stamp = self.stamp(end, self.last_prot);
            if let Some(x) = &mut self.cross {
                x.keep(end, stamp, shown, raw);
            }
        }
    }

    /// Starts the drift's fit over, a cue it gave said off.
    fn forget_drift(&mut self) {
        if self.cross.as_mut().is_some_and(|x| x.drift.clear()) {
            self.tell(CrossEvent::Drift(None));
        }
    }

    /// A frame of a stopped cross-rig job: the held result, as old as its audio, else no
    /// curve at all.
    fn stopped_frame(&self) -> Option<TfFrame> {
        let x = self.cross.as_ref().filter(|x| !x.running())?;
        Some(match x.held() {
            Some(h) => self.held_frame(h, &h.shown),
            None => self.blank_frame(),
        })
    }

    /// `f`, one of the held result `h`'s frames, saying how old it is.
    fn held_frame(&self, h: &Snapshot, f: &TfFrame) -> TfFrame {
        let mut f = f.clone();
        let hz = self.grid.frequencies();
        f.meta.stale = stale::held(&f.meta.stale, &hz, WallNs(h.stamp.wall_ns));
        f
    }

    /// A frame without a curve: every column settling.
    fn blank_frame(&self) -> TfFrame {
        let n = self.grid.frequencies().len();
        TfFrame {
            phase_turns: None,
            range: None,
            group_delay: None,
            meas: self.meas,
            meta: TfMeta {
                coherence: None,
                peaks: None,
                delay: Seconds(self.delay_s),
                nudged: Seconds(self.nudged_samples / self.fs),
                smoothing: self.cfg.smoothing,
                mic_curve: self.corr.is_some(),
                mic_range: self.mic_range,
                math: None,
                unresolved: Some(self.unresolved.clone()),
                bins: self.bins.as_ref().map(StageStreams::layout),
                settling: self.settling(),
                filled: 0.0,
                stale: Vec::new(),
            },
            mag: vec![f32::NAN; n],
            phase: vec![f32::NAN; n],
            coh: vec![f32::NAN; n],
            validity: vec![ValidityMask::SETTLING; n],
            align: None,
        }
    }

    fn set_correction(&mut self, c: Option<&Correction>) {
        self.corr = c.map(|c| column_correction(&self.grid, c));
        self.mic_range = c.map(crate::conv::mic_range);
        if let Some(b) = &mut self.bins {
            b.set_correction(c);
        }
    }

    /// What every stage frame repeats from the `tf` formed beside it.
    fn shared(&self) -> Shared {
        Shared {
            delay: Seconds(self.delay_s),
            nudged: Seconds(self.nudged_samples / self.fs),
            mic_range: self.mic_range,
            stopped: self.cross.as_ref().is_some_and(|x| !x.running()),
        }
    }

    /// Where the averages are still filling, within the grid.
    fn settling(&self) -> Option<FreqRange> {
        let (lo, hi) = self.mtw.settling_hz()?;
        let top = self.grid.frequency(self.grid.len() - 1);
        Some(FreqRange {
            lo_hz: Hz(lo.max(self.grid.frequency(0))),
            hi_hz: Hz(hi.min(top)),
        })
    }

    fn mark_discontinuity(&mut self, at: u64) {
        // The flag stays up for a second so a client sees the restart.
        self.discontinuity_until = at + self.fs as u64;
    }

    /// The current transfer function from the newest MTW frame: the measured curve with the
    /// mic curve taken off, display-smoothed when `smooth` and smoothing is on.
    fn tf_frame(&mut self, smooth: bool) -> TfFrame {
        self.mtw.frame_into(&mut self.frame);
        let stale = self.dates.ranges(&self.mtw, self.at());
        let f = &self.frame;
        let validity: Vec<ValidityMask> = f
            .columns
            .iter()
            .map(|c| match c.validity {
                Validity::Valid => ValidityMask::NONE,
                Validity::Thinned => ValidityMask::THINNED,
                Validity::OutOfBand => ValidityMask::OUT_OF_BAND,
                Validity::Settling => ValidityMask::SETTLING,
                Validity::NoReference => ValidityMask::NO_REFERENCE,
                Validity::NoMeasurement => ValidityMask::NO_MEASUREMENT,
            })
            .collect();
        let smoother = self.smoother.as_ref().filter(|_| smooth);
        let (mag, phase) = match smoother {
            None => {
                let mut mag: Vec<f32> = f.magnitude_db.iter().map(|v| *v as f32).collect();
                if let Some(c) = &self.corr {
                    for (m, d) in mag.iter_mut().zip(&c.db) {
                        *m -= *d as f32;
                    }
                }
                (mag, f.phase_deg.iter().map(|v| *v as f32).collect())
            }
            // Display smoothing averages the corrected curve, so a capture re-smoothed at
            // this setting reads the same as this frame.
            Some((sm, mode)) => {
                let h: &[Complex64] = match &self.corr {
                    None => &f.h1,
                    Some(c) => {
                        self.hbuf.clear();
                        self.hbuf
                            .extend(f.h1.iter().zip(&c.gain).map(|(h, g)| h * g));
                        &self.hbuf
                    }
                };
                super::tf_smooth::smoothed((sm, *mode), h, &f.coherence, &validity)
            }
        };
        TfFrame {
            phase_turns: None,
            range: None,
            group_delay: None,
            meas: self.meas,
            meta: TfMeta {
                coherence: None,
                peaks: None,
                delay: Seconds(self.delay_s),
                nudged: Seconds(self.nudged_samples / self.fs),
                smoothing: self.cfg.smoothing,
                mic_curve: self.corr.is_some(),
                mic_range: self.mic_range,
                math: None,
                unresolved: Some(self.unresolved.clone()),
                bins: self.bins.as_ref().map(StageStreams::layout),
                settling: self.settling(),
                filled: self.mtw.fill() as f32,
                stale,
            },
            mag,
            phase,
            coh: f.coherence.iter().map(|v| *v as f32).collect(),
            validity,
            align: None,
        }
    }

    fn at(&self) -> At {
        At {
            end: self.end.unwrap_or(0),
            wall_ns: self.wall,
            fs: self.fs,
        }
    }

    fn stamp(&self, end: u64, protection: ProtectionFlags) -> StampArgs {
        StampArgs {
            audio_sample: end.saturating_sub(1),
            config_rev: self.config_rev,
            applied_at: self.applied_at,
            wall_ns: self.wall,
            grid_id: Some(self.grid_id),
            protection,
        }
    }
}

impl Analysis for Transfer {
    fn result_generation(&self) -> Option<u64> {
        Some(self.generation)
    }

    fn freshness(&self) -> Option<Freshness> {
        let newest = self.end?;
        let f = match self.cross.as_ref().filter(|x| !x.running()) {
            // What a stopped job shows is held from before the clocks parted.
            Some(x) => {
                self.renewal
                    .held(x.held().map(|h| h.stamp.audio_sample + 1), newest, self.fs)
            }
            // Its frame says which columns are old.
            None => Freshness {
                marked: true,
                ..self.renewal.freshness(newest, self.fs)
            },
        };
        Some(Freshness {
            reference_silent: self.guard.banners().no_reference,
            ..f
        })
    }

    fn push(&mut self, b: &Block) {
        let contiguous = self.end == Some(b.start_sample);
        let stream_break = !contiguous || b.restarts_averages(&[]);
        let cols = [self.ref_idx, self.meas_idx];
        // A column placed by count while its rig is tracked holds no relation across the
        // rigs: the averages restart at every such block, which neither averages nor feeds
        // the finder. Two columns of one rig both placed by count at one k are exact to the
        // sample against each other (two drains of the link may slip them apart). A change between the count path and the servo
        // moves the remote side by the drift over the counted stretch: the finder's history
        // does not line up across.
        let by = |c: usize| {
            b.marks
                .get(c)
                .filter(|m| m.count_placed)
                .map(|m| m.counted_by)
        };
        let counted = match (by(cols[0]), by(cols[1])) {
            (None, None) => false,
            (Some(a), Some(b)) => a != b,
            _ => true,
        };
        let switched = cols
            .iter()
            .any(|&c| b.marks.get(c).is_some_and(|m| m.switched));
        let remote_break = counted || cols.iter().any(|&c| b.marks.breaks(c));
        // A slip moves the remote side's map: on the measurement side the arrival moves
        // with it, on the reference side against it.
        let slip = b.marks.get(self.meas_idx).map_or(0, |m| m.slip)
            - b.marks.get(self.ref_idx).map_or(0, |m| m.slip);
        // Only audio that came after it was needed says the link offset is too small; lost
        // packets and a dropped link leave gaps too, which a larger offset would not fill.
        let late = cols.iter().any(|&c| b.marks.get(c).is_some_and(|m| m.late));
        if self.end.is_some() && (stream_break || remote_break) {
            if contiguous {
                // An xrun, an overflow or missing remote samples can leave the counter
                // contiguous while audio was lost; the block grid must restart all the same.
                self.mtw.restart();
                self.ir.restart();
                self.renewal.start_over();
            }
            self.mark_discontinuity(b.start_sample);
            // Missing remote samples leave the map where it was, and so the delay: the
            // finder keeps its history and its held delay.
            if stream_break || switched {
                self.finder.restart();
                self.finder
                    .set_held(held(self.delay_samples, self.nudged_samples));
            }
        }
        if self.end.is_some() && slip != 0 {
            self.slipped(slip);
        }
        if self.apply_pending {
            self.applied_at = b.start_sample;
            self.apply_pending = false;
        }
        b.channel_into(self.ref_idx, &mut self.rbuf);
        b.channel_into(self.meas_idx, &mut self.mbuf);
        if self.cross.as_ref().is_some_and(|x| !x.running()) {
            // Stopped: no average, no tracking; the finder's history and the meters go on.
            if !counted {
                self.finder.push(b.start_sample, &self.rbuf, &self.mbuf);
            }
            self.levels.push(b);
            self.end = Some(b.end_sample());
            self.wall = b.wall_ns;
            self.cross_block(b, late);
            return;
        }
        let lv = BlockLevels::from_samples(&self.rbuf, &self.mbuf, self.fs);
        let gate = match self.guard.process(&lv) {
            BlockDecision::Accept => SampleGate::Accept,
            BlockDecision::HoldWeakReference => {
                self.weak_until = b.end_sample() + (self.fs / 2.0) as u64;
                SampleGate::Reject
            }
            BlockDecision::RejectClip | BlockDecision::PauseNoReference => SampleGate::Reject,
        };
        let gate = if counted { SampleGate::Reject } else { gate };
        let mut took = false;
        match self.mtw.push(b.start_sample, &self.rbuf, &self.mbuf, gate) {
            Ok(o) if o.blocks_accumulated > 0 || o.restarted || o.stale_changed => {
                self.generation += 1;
                took = o.blocks_accumulated > 0;
                if o.restarted && !took {
                    self.renewal.start_over();
                }
            }
            Ok(_) => {}
            Err(e) => tracing::error!("transfer {}: {e}", self.meas),
        }
        self.ir.push(b.start_sample, &self.rbuf, &self.mbuf, gate);
        self.renewal.block(b.end_sample(), took);
        let pushed = if counted {
            Default::default()
        } else {
            self.finder.push(b.start_sample, &self.rbuf, &self.mbuf)
        };
        if let Some(d) = pushed.moved {
            tracing::info!(
                "measurement {}: tracking moves the delay to {d:.3} samples",
                self.meas.0
            );
            let _ = self.to_control.send(ControlMsg::DelayTracked {
                meas: self.meas,
                epoch: self.epoch,
                samples: d,
            });
        }
        match pushed.relock {
            Some(RelockSeen::Agreed) => {
                let was = self.cross.as_ref().map_or(0.0, CrossRig::was);
                let now = pushed.moved.unwrap_or_else(|| self.arrival());
                self.tell(CrossEvent::Relocked { was, now });
            }
            Some(RelockSeen::Ambiguous(r)) => self.tell(CrossEvent::RelockAmbiguous(r)),
            None => {}
        }
        self.routing.push(&self.rbuf, &self.mbuf);
        self.levels.push(b);
        self.end = Some(b.end_sample());
        self.wall = b.wall_ns;
        if self.cross.is_some() {
            self.cross_block(b, late);
        }
    }

    fn command(&mut self, c: JobCmd) {
        self.generation += 1;
        self.ir.touch();
        match c {
            JobCmd::SetDelay {
                samples,
                seconds,
                nudged_samples,
                rev,
                resume,
            } => {
                self.delay_samples = samples;
                self.nudged_samples = nudged_samples;
                self.delay_s = seconds;
                self.config_rev = rev;
                self.apply_pending = true;
                self.ir.set_delay(samples);
                let change = self.mtw.set_delay(samples);
                if change.restarted {
                    self.renewal.start_over();
                }
                tracing::debug!(
                    "measurement {}: delay {samples} samples ({})",
                    self.meas.0,
                    if change.restarted {
                        "restarted".to_owned()
                    } else {
                        format!("stages kept {:#b}", change.kept)
                    }
                );
                self.finder.set_held(held(samples, nudged_samples));
                if resume {
                    self.finder.set_paused(false);
                    // A tracked arrival starts over from the delay set; a watched one is
                    // where the audio arrives, whatever delay is set.
                    if self.finder.tracking() {
                        self.forget_drift();
                    }
                }
            }
            JobCmd::Find {
                token,
                band,
                observation,
            } => {
                let mut result = self.finder.find(
                    band,
                    observation,
                    held(self.delay_samples, self.nudged_samples),
                );
                if self.guard.banners().no_reference {
                    super::finder::name_silent_reference(&mut result);
                }
                let _ = self.to_control.send(ControlMsg::DelayFound {
                    token,
                    result: Box::new(result),
                });
            }
            JobCmd::GeneratorEdge(e) => self.finder.generator_edge(e),
            JobCmd::Track { enabled } => {
                self.finder
                    .track(enabled, held(self.delay_samples, self.nudged_samples));
                self.forget_drift();
                self.watch_delay();
            }
            // Averages over blocks of two stimuli describe neither, so a new stimulus
            // starts them over as a reset does, and their fill counts from it.
            JobCmd::Reset | JobCmd::Stimulus => {
                self.mtw.reset_averages();
                self.ir.reset_averages();
                self.renewal.start_over();
            }
            JobCmd::Cal(cal) => self.set_correction(cal.correction.as_deref()),
            JobCmd::Clocks(gate) => self.set_gate(gate),
            JobCmd::LevelStep(_) => {}
            JobCmd::Smoothing {
                change: SmoothingChange::Transfer(smoothing),
                rev,
            } => {
                self.cfg.smoothing = smoothing;
                self.smoother = smoother(self.grid, smoothing);
                self.config_rev = rev;
                self.apply_pending = true;
            }
            JobCmd::Smoothing { .. } | JobCmd::Spl { .. } | JobCmd::Tone(_) => {}
        }
    }

    fn emit(&mut self, e: &Emitter) -> Flush {
        let Some(end) = self.end else {
            return Flush::Done;
        };
        let (routing, n) = self.routing.take(self.guard.config().reference_floor_dbfs);
        let banners = self.guard.banners();
        // With NO REFERENCE up, a silent reference is already reported; only identical inputs
        // add something then. Without it, a silent reference beside a live measurement input
        // still points at swapped inputs.
        let finding = match routing {
            Routing::Identical => true,
            Routing::ReferenceSilent => !banners.no_reference,
            Routing::Clean => false,
        };
        let check_routing = self.check_routing.step(finding, n as f64 / self.fs);
        let mut prot = ProtectionFlags::NONE;
        if banners.no_reference {
            prot = prot.with(ProtectionFlags::NO_REFERENCE);
        }
        if banners.no_signal {
            prot = prot.with(ProtectionFlags::NO_SIGNAL);
        }
        if banners.clip || self.levels.any_clip_held() {
            prot = prot.with(ProtectionFlags::CLIP);
        }
        if self.weak_until > end {
            prot = prot.with(ProtectionFlags::WEAK_REFERENCE);
        }
        if self.discontinuity_until > end {
            prot = prot.with(ProtectionFlags::DISCONTINUITY);
        }
        if check_routing {
            prot = prot.with(ProtectionFlags::CHECK_ROUTING);
        }
        self.last_prot = prot;
        let stamp = self.stamp(end, prot);
        let now = Instant::now();

        let tf_topic = Topic::Data {
            meas: self.meas,
            stream: Stream::Tf,
        };
        let tf_due = self.tf_pace.due(e, tf_topic, self.generation, &stamp, now);
        if e.curve(tf_due, self.generation, || self.curve()) == Some(false) {
            self.tf_pace.unsent();
        }
        let shared = self.shared();
        let bins_flush = match &mut self.bins {
            Some(b) => b.emit(e, &self.mtw, stamp, &shared, now),
            None => Flush::Done,
        };

        let ir_topic = Topic::Data {
            meas: self.meas,
            stream: Stream::Ir,
        };
        let ir_due = self
            .ir_pace
            .due(e, ir_topic, self.ir.generation(), &stamp, now);
        let stopped = self.cross.as_ref().is_some_and(|x| !x.running());
        let at = self.at();
        if ir_due == Due::Send
            && !stopped
            && let Some(ir) = self.ir.frame(self.meas, self.delay_s, at)
        {
            let sent = e.send(
                StampArgs {
                    grid_id: None,
                    ..stamp
                },
                FrameData::Ir(ir),
            );
            if !sent {
                self.ir_pace.unsent();
            }
        }
        self.levels.send(e, self.meas, stamp);
        Flush::from_due(tf_due)
            .and(Flush::from_due(ir_due))
            .and(bins_flush)
    }

    fn final_frames(&mut self, e: &Emitter) -> Vec<ac2_proto::Frame> {
        let mut kept = Vec::new();
        let Some(end) = self.end else {
            return kept;
        };
        let stamp = self.stamp(end, self.last_prot);
        if let Some((stamp, tf)) = self.curve() {
            send_final(e, stamp, tf, &mut kept);
        }
        let shared = self.shared();
        if let Some(b) = &mut self.bins {
            b.final_frames(e, &self.mtw, stamp, &shared, &mut kept);
        }
        if let Some(ir) = self.capture_ir() {
            let stamp = StampArgs {
                grid_id: None,
                ..stamp
            };
            send_final(e, stamp, FrameData::Ir(ir), &mut kept);
        }
        kept
    }

    fn curve(&mut self) -> Option<(StampArgs, FrameData)> {
        let stamp = self.stamp(self.end?, self.last_prot);
        let f = match self.stopped_frame() {
            Some(f) => f,
            None => self.tf_frame(true),
        };
        Some((stamp, FrameData::Tf(f)))
    }

    fn capture(&mut self) -> Option<(StampArgs, FrameData)> {
        let end = self.end?;
        if let Some(x) = self.cross.as_ref().filter(|x| !x.running()) {
            // Stopped: only a result from before the clocks parted is one, dated by its own
            // audio.
            return x.held().map(|h| (h.stamp, FrameData::Tf(h.raw.clone())));
        }
        let stamp = self.stamp(end, self.last_prot);
        Some((stamp, FrameData::Tf(self.tf_frame(false))))
    }

    fn operand(&mut self) -> Option<(StampArgs, FrameData)> {
        match self.cross.as_ref().filter(|x| !x.running()) {
            Some(x) => x
                .held()
                .map(|h| (h.stamp, FrameData::Tf(self.held_frame(h, &h.raw)))),
            None => self.capture(),
        }
    }

    fn column_hz(&self) -> Option<Arc<[f64]>> {
        Some(Arc::clone(&self.column_hz))
    }

    fn stage_bins(&mut self) -> Option<Vec<BinsFrame>> {
        let shared = self.shared();
        let b = self.bins.as_mut()?;
        Some(b.all_frames(&self.mtw, &shared))
    }

    fn capture_ir(&mut self) -> Option<IrFrame> {
        if self.cross.as_ref().is_some_and(|x| !x.running()) {
            return None;
        }
        self.ir.frame(self.meas, self.delay_s, self.at())
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "transfer_ir_tests.rs"]
mod ir_tests;

#[cfg(test)]
#[path = "transfer_cross_tests.rs"]
mod cross_tests;
