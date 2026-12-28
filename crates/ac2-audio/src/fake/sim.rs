use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::backend::DuplexRequest;
use crate::block::{BlockProducer, BlockStamp};
use crate::clock::FrameCounterClock;
use crate::events::{BackendEvents, EventLatch};
use crate::load::LoadTimer;
use crate::output::{OutputRenderer, OutputStamp};
use crate::rng::Rng;

use super::analog::{Compressor, Reverb, SINC_HALF, SINC_PHASES, shape, sinc_table};
use super::config::OutputFaultKind;
use super::config::{FakeConfig, FakeFault, InputContent, OutputFault, output_faults, signature};
use super::noise::TrueTimeNoise;
use super::tones::Tones;

/// Counters of the simulated device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FakeStats {
    /// Callbacks run.
    pub blocks: u64,
    /// Analog frames simulated (including frames lost to xruns).
    pub device_frames: u64,
    /// Frames the DAC received.
    pub dac_frames: u64,
    /// Output frames dropped by faults.
    pub output_frames_dropped: u64,
    /// Output frames played twice by faults.
    pub output_frames_repeated: u64,
    /// Reads of DAC samples that were not (yet / any more) available and read as zero. Non
    /// zero means a path delay is too short for the scripted drops or drift.
    pub dac_underreads: u64,
}

/// Steps a fake device; the stand-in for the audio callback.
#[derive(Debug)]
pub struct FakeDriver {
    pub(super) sim: Box<Sim>,
}

impl FakeDriver {
    /// Runs one callback.
    pub fn step(&mut self) {
        self.sim.step();
    }

    /// Runs `blocks` callbacks.
    pub fn run_blocks(&mut self, blocks: u64) {
        for _ in 0..blocks {
            self.sim.step();
        }
    }

    /// Runs enough callbacks to cover `seconds` of device time.
    pub fn run_seconds(&mut self, seconds: f64) {
        let frames = (seconds * f64::from(self.sim.cfg.sample_rate))
            .ceil()
            .max(0.0) as u64;
        self.run_blocks(frames.div_ceil(u64::from(self.sim.cfg.block_frames)));
    }

    /// Captured blocks the stream's reader has not taken yet. A test that steps the
    /// device faster than real time waits for this to reach zero between steps: a real
    /// device cannot outrun its reader, it would overflow, and a loaded machine must not
    /// turn into lost audio a test never asked for.
    pub fn capture_queued(&self) -> usize {
        self.sim.producer.blocks_queued()
    }

    /// Callbacks run so far.
    pub fn blocks(&self) -> u64 {
        self.sim.stats.blocks
    }

    /// Device counters.
    pub fn stats(&self) -> FakeStats {
        self.sim.stats
    }

    /// True time the frames simulated so far took on the device's clock: when a real
    /// device would have captured them.
    pub(super) fn true_elapsed(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.sim.cfg.true_ns(self.sim.stats.device_frames))
    }
}

struct PathRt {
    output: usize,
    input: usize,
    delay: f64,
    fir: Box<[f32]>,
    noise_rms: f64,
    /// `[c2, c3, …]`; empty = linear.
    poly: Box<[f64]>,
    rng: Rng,
    reverb: Option<Reverb>,
    compressor: Option<Compressor>,
}

pub(super) struct Sim {
    cfg: FakeConfig,
    producer: BlockProducer,
    renderer: OutputRenderer,
    clock: FrameCounterClock,
    latch: EventLatch,
    load: LoadTimer,
    pub(super) events: Arc<BackendEvents>,
    input_map: Box<[usize]>,
    stream_outputs: usize,
    device_inputs: usize,
    device_outputs: usize,
    raw_counter: u32,
    block_faults: Box<[FakeFault]>,
    output_faults: Box<[OutputFault]>,
    output_fault_cursor: usize,
    /// DAC history, `device_outputs` interleaved channels.
    dac: Box<[f32]>,
    dac_mask: u64,
    out_buf: Box<[f32]>,
    in_buf: Box<[f32]>,
    paths: Box<[PathRt]>,
    input_rngs: Box<[Rng]>,
    drift_ratio: Option<f64>,
    sinc: Box<[f32]>,
    stats: FakeStats,
    /// [`InputContent::TrueTimeNoise`]'s signal and where the current block reads it.
    noise: Option<NoiseRead>,
    /// [`InputContent::Tones`]' phasors.
    tones: Option<Tones>,
    /// Device frames simulated so far, for the stream's stamp clock.
    now_frames: Arc<AtomicU64>,
    /// The system time at frame 0, ns since the Unix epoch.
    system_origin_ns: u64,
    /// The instant `system_origin_ns` was read at: where a real-time stream's pacing starts.
    origin: std::time::Instant,
}

/// The shared signal and the current block's place on its grid: the block's first frame at
/// `index + offset`, each frame `step` grid samples on (the device's clock against true time).
struct NoiseRead {
    signal: TrueTimeNoise,
    delay_ns: i64,
    index: u64,
    offset: f64,
    step: f64,
}

impl std::fmt::Debug for Sim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sim")
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Sim {
    pub(super) fn new(
        cfg: FakeConfig,
        req: &DuplexRequest,
        producer: BlockProducer,
        renderer: OutputRenderer,
        events: Arc<BackendEvents>,
    ) -> Self {
        let block = cfg.block_frames as usize;
        let device_inputs = usize::from(cfg.inputs);
        let device_outputs = usize::from(cfg.outputs).max(1);
        let output_faults = output_faults(&cfg.faults);
        let repeats: u64 = output_faults
            .iter()
            .filter(|f| f.kind == OutputFaultKind::Repeat)
            .map(|f| u64::from(f.frames))
            .sum();
        let max_delay = cfg.paths.iter().map(|p| p.delay_frames).max().unwrap_or(0);
        let max_fir = cfg.paths.iter().map(|p| p.fir.len()).max().unwrap_or(1);
        let drift_margin =
            (cfg.drift_ppm.abs() * 1e-6 * cfg.drift_horizon_seconds * f64::from(cfg.sample_rate))
                .ceil() as u64;
        let dac_frames = (u64::from(max_delay)
            + max_fir as u64
            + 2 * SINC_HALF as u64
            + 4 * block as u64
            + repeats
            + drift_margin)
            .next_power_of_two();
        let mut seeds = Rng::new(cfg.seed);
        let paths = cfg
            .paths
            .iter()
            .map(|p| PathRt {
                output: usize::from(p.output),
                input: usize::from(p.input),
                delay: f64::from(p.delay_frames),
                fir: p.fir.clone().into_boxed_slice(),
                noise_rms: f64::from(p.noise_rms),
                poly: p.nonlinearity.clone().into_boxed_slice(),
                rng: Rng::new(seeds.next_u64()),
                reverb: p.reverb.map(|r| Reverb::new(r, f64::from(cfg.sample_rate))),
                compressor: p
                    .compressor
                    .map(|c| Compressor::new(c, f64::from(cfg.sample_rate))),
            })
            .collect();
        let input_rngs = (0..device_inputs)
            .map(|_| Rng::new(seeds.next_u64()))
            .collect();
        let block_faults = cfg
            .faults
            .iter()
            .copied()
            .filter(|f| {
                !matches!(
                    f,
                    FakeFault::DropOutputFrames { .. }
                        | FakeFault::RepeatOutputFrames { .. }
                        | FakeFault::MuteOutput { .. }
                )
            })
            .collect();
        let drift_ratio = (cfg.drift_ppm != 0.0).then_some(1.0 + cfg.drift_ppm * 1e-6);
        let latch = EventLatch::new(Arc::clone(&events));
        Self {
            producer,
            renderer,
            clock: FrameCounterClock::new(),
            latch,
            load: LoadTimer::new(Arc::clone(&events), cfg.sample_rate),
            events,
            input_map: req.input_map.iter().map(|&c| usize::from(c)).collect(),
            stream_outputs: usize::from(req.output_channels),
            device_inputs,
            device_outputs,
            raw_counter: cfg.counter_origin,
            block_faults,
            output_faults: output_faults.into_boxed_slice(),
            output_fault_cursor: 0,
            dac: vec![0.0; dac_frames as usize * device_outputs].into_boxed_slice(),
            dac_mask: dac_frames - 1,
            out_buf: vec![0.0; block * usize::from(req.output_channels).max(1)].into_boxed_slice(),
            in_buf: vec![0.0; block * device_inputs].into_boxed_slice(),
            paths,
            input_rngs,
            drift_ratio,
            sinc: if cfg.drift_ppm != 0.0 {
                sinc_table()
            } else {
                Box::new([])
            },
            stats: FakeStats::default(),
            noise: match cfg.input_content {
                InputContent::TrueTimeNoise { delay_ns } => Some(NoiseRead {
                    signal: TrueTimeNoise::new(cfg.sample_rate),
                    delay_ns,
                    index: 0,
                    offset: 0.0,
                    step: 1.0,
                }),
                InputContent::Silence | InputContent::Signature | InputContent::Tones => None,
            },
            tones: (cfg.input_content == InputContent::Tones)
                .then(|| Tones::new(device_inputs, cfg.sample_rate)),
            now_frames: Arc::new(AtomicU64::new(0)),
            system_origin_ns: system_now_ns(),
            origin: std::time::Instant::now(),
            cfg,
        }
    }

    /// The instant of frame 0. Frames are stamped from the system time read here, so a
    /// stream paced from any later instant delivers every frame that much after its stamp
    /// for good: on a host slow to start the pacing thread, audio that reads older than
    /// its stamps by a fixed amount, which no real device's stamps do.
    pub(super) fn origin(&self) -> std::time::Instant {
        self.origin
    }

    /// One callback. Allocation-free.
    fn step(&mut self) {
        let started = self.load.start();
        let block_no = self.stats.blocks;
        let frames = self.cfg.block_frames;
        for i in 0..self.block_faults.len() {
            match self.block_faults[i] {
                FakeFault::XrunFlag { at_block } if at_block == block_no => self.events.xrun(),
                FakeFault::ConfigChange { at_block } if at_block == block_no => {
                    self.events.config_change();
                }
                FakeFault::Xrun {
                    at_block,
                    lost_frames,
                } if at_block == block_no => {
                    self.events.xrun();
                    self.lose_frames(lost_frames);
                }
                _ => {}
            }
        }

        let (start, mut flags) = self.clock.advance(self.raw_counter, frames);
        debug_assert_eq!(
            start, self.stats.device_frames,
            "output index is device time"
        );
        flags |= self.latch.take();
        let capture_ns = self.cfg.capture_ns(start);
        let callback_ns = self.cfg.host_ns(start + u64::from(frames));
        let playback_ns = callback_ns + self.cfg.host_ns(u64::from(frames));

        let out_ch = self.stream_outputs;
        let out_buf = &mut self.out_buf;
        self.renderer.render(
            OutputStamp {
                start_sample: start,
                frames,
                flags,
                callback_ns,
                playback_ns: Some(playback_ns),
            },
            out_ch,
            |f, c, v| out_buf[f * out_ch + c] = v,
        );
        for f in 0..frames as usize {
            self.dac_push(start + f as u64, Some(f));
        }
        self.place_noise(block_no, start);
        self.capture(start, frames as usize, true);

        let (map, inputs, buf) = (&self.input_map, self.device_inputs, &self.in_buf);
        self.renderer.taps().push_capture(
            &mut self.producer,
            BlockStamp {
                start_sample: start,
                frames,
                flags,
                callback_ns,
                capture_ns: self.cfg.stamps_block(block_no).then_some(capture_ns),
            },
            map.len(),
            // A spare input (past the device's channels) has nothing routed into it.
            |f, c| {
                let ch = map[c];
                if ch < inputs {
                    buf[f * inputs + ch]
                } else {
                    0.0
                }
            },
        );
        self.raw_counter = self.raw_counter.wrapping_add(frames);
        self.stats.blocks += 1;
        self.now_frames
            .store(self.stats.device_frames, Ordering::Release);
        self.load.finish(started, frames);
    }

    /// Places block `block_no`, first frame `start`, on the shared signal's grid: its
    /// first frame's true time (the system clock's origin plus the device's clock
    /// integrated, before the system clock's stated offset), less the delay.
    fn place_noise(&mut self, block_no: u64, start: u64) {
        let Some(n) = self.noise.as_mut() else {
            return;
        };
        let t = self.cfg.true_time_ns(start);
        let whole = t.floor();
        let ns = self
            .system_origin_ns
            .saturating_add(whole as u64)
            .saturating_add_signed(n.delay_ns.saturating_neg());
        (n.index, n.offset) = n.signal.grid(ns, t - whole);
        // The grid runs at the nominal rate; a device fast by ε takes 1/(1 + ε) of a grid
        // sample per frame.
        n.step = 1.0 / (1.0 + self.cfg.clock_ppm(block_no) * 1e-6);
    }

    /// The stream's stamp clock: the host crystal and the disciplined clock at the newest
    /// simulated frame.
    pub(super) fn stamp_clock(&self) -> FakeStampClock {
        FakeStampClock {
            cfg: self.cfg.clone(),
            now_frames: Arc::clone(&self.now_frames),
            system_origin_ns: self.system_origin_ns,
        }
    }

    /// Frames that pass while no callback runs: the DAC plays silence, the ADC's samples
    /// are lost, the counter moves on.
    fn lose_frames(&mut self, lost: u32) {
        let start = self.stats.device_frames;
        for i in 0..u64::from(lost) {
            self.dac_push(start + i, None);
            self.capture(start + i, 1, false);
        }
        self.raw_counter = self.raw_counter.wrapping_add(lost);
    }

    /// Hands output frame `index` to the DAC: frame `frame` of `out_buf`, or silence.
    fn dac_push(&mut self, index: u64, frame: Option<usize>) {
        while let Some(f) = self.output_faults.get(self.output_fault_cursor) {
            if f.at + u64::from(f.frames) <= index {
                self.output_fault_cursor += 1;
            } else {
                break;
            }
        }
        let fault = self.output_faults.get(self.output_fault_cursor).copied();
        let inside = fault.filter(|f| index >= f.at).map(|f| f.kind);
        if inside == Some(OutputFaultKind::Drop) {
            self.stats.output_frames_dropped += 1;
            return;
        }
        let frame = frame.filter(|_| inside != Some(OutputFaultKind::Mute));
        let w = self.stats.dac_frames;
        let base = ((w & self.dac_mask) as usize) * self.device_outputs;
        for c in 0..self.device_outputs {
            self.dac[base + c] = match frame {
                Some(f) if c < self.stream_outputs => self.out_buf[f * self.stream_outputs + c],
                _ => 0.0,
            };
        }
        self.stats.dac_frames += 1;
        if let Some(f) = fault
            && f.kind == OutputFaultKind::Repeat
            && index == f.at + u64::from(f.frames) - 1
        {
            // Replay the last `frames` DAC frames once more.
            let k = u64::from(f.frames);
            for _ in 0..k {
                let w = self.stats.dac_frames;
                let dst = ((w & self.dac_mask) as usize) * self.device_outputs;
                let src = (((w - k) & self.dac_mask) as usize) * self.device_outputs;
                for c in 0..self.device_outputs {
                    self.dac[dst + c] = self.dac[src + c];
                }
                self.stats.dac_frames += 1;
            }
            self.stats.output_frames_repeated += k;
        }
    }

    /// One DAC sample at integer position `pos` (zero before the stream started).
    #[inline]
    fn dac_at(&mut self, channel: usize, pos: i64) -> f32 {
        if pos < 0 {
            return 0.0;
        }
        let pos = pos as u64;
        let written = self.stats.dac_frames;
        if pos >= written || written - pos > self.dac_mask + 1 {
            self.stats.dac_underreads += 1;
            return 0.0;
        }
        self.dac[((pos & self.dac_mask) as usize) * self.device_outputs + channel]
    }

    /// DAC signal at fractional position `pos` (band-limited interpolation).
    #[inline]
    fn dac_interp(&mut self, channel: usize, pos: f64) -> f32 {
        let base = pos.floor();
        let mut phase = ((pos - base) * SINC_PHASES as f64).round() as usize;
        let mut i0 = base as i64;
        if phase == SINC_PHASES {
            phase = 0;
            i0 += 1;
        }
        let taps = 2 * SINC_HALF;
        let mut acc = 0.0f32;
        for k in 0..taps {
            let coef = self.sinc[phase * taps + k];
            acc += coef * self.dac_at(channel, i0 - (SINC_HALF as i64 - 1) + k as i64);
        }
        acc
    }

    /// Simulates `frames` ADC frames starting at device index `start`; writes them into
    /// `in_buf` when `keep`.
    fn capture(&mut self, start: u64, frames: usize, keep: bool) {
        let inputs = self.device_inputs;
        if let Some(t) = self.tones.as_mut() {
            t.begin(start, frames as u64);
        }
        for f in 0..frames {
            let n = start + f as u64;
            // The shared signal is one value per frame on every input; frames a callback
            // never sees are not computed.
            let shared = match self.noise.as_mut() {
                Some(r) if keep => r.signal.at_grid(r.index, r.offset + f as f64 * r.step),
                _ => 0.0,
            };
            for i in 0..inputs {
                let base = match self.cfg.input_content {
                    InputContent::Silence | InputContent::TrueTimeNoise { .. } => shared,
                    InputContent::Signature => signature(i as u16, n),
                    InputContent::Tones => self.tones.as_mut().map_or(0.0, |t| t.next(i)),
                };
                let noise = if self.cfg.input_noise_rms > 0.0 {
                    (f64::from(self.cfg.input_noise_rms) * self.input_rngs[i].gaussian()) as f32
                } else {
                    0.0
                };
                if keep {
                    self.in_buf[f * inputs + i] = base + noise;
                }
            }
            for p in 0..self.paths.len() {
                let v = self.path_sample(p, n);
                if keep {
                    let input = self.paths[p].input;
                    self.in_buf[f * inputs + input] += v;
                }
            }
        }
        self.stats.device_frames = self.stats.device_frames.max(start + frames as u64);
    }

    fn path_sample(&mut self, p: usize, n: u64) -> f32 {
        let (output, delay, fir_len, noise_rms) = {
            let path = &self.paths[p];
            (path.output, path.delay, path.fir.len(), path.noise_rms)
        };
        let mut acc = 0.0f32;
        match self.drift_ratio {
            None => {
                let pos = n as i64 - delay as i64;
                for t in 0..fir_len {
                    let coef = self.paths[p].fir[t];
                    let x = self.dac_at(output, pos - t as i64);
                    acc += coef * shape(&self.paths[p].poly, x);
                }
            }
            Some(ratio) => {
                let pos = n as f64 * ratio - delay;
                for t in 0..fir_len {
                    let coef = self.paths[p].fir[t];
                    let x = self.dac_interp(output, pos - t as f64);
                    acc += coef * shape(&self.paths[p].poly, x);
                }
            }
        }
        if self.paths[p].compressor.is_some() {
            let x = [-1, 0, 1].map(|k: i64| match self.drift_ratio {
                None => self.dac_at(output, n as i64 - delay as i64 + k),
                Some(ratio) => self.dac_interp(output, n as f64 * ratio - delay + k as f64),
            });
            if let Some(c) = self.paths[p].compressor.as_mut() {
                acc = c.tick(x, acc);
            }
        }
        if let Some(r) = self.paths[p].reverb.as_mut() {
            acc += r.tick(acc);
        }
        if noise_rms > 0.0 {
            acc += (noise_rms * self.paths[p].rng.gaussian()) as f32;
        }
        acc
    }
}

/// A fake stream's stamp clock: simulated time is the device's frame count, the crystal
/// and the disciplined clock read at it.
pub(super) struct FakeStampClock {
    cfg: FakeConfig,
    now_frames: Arc<AtomicU64>,
    /// The host's system time at the stream's first frame, ns since the Unix epoch.
    system_origin_ns: u64,
}

/// The real system time, ns since the Unix epoch: where a fake stream's simulated system
/// clock starts, so two fake rigs started together read about the same time.
fn system_now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

impl std::fmt::Debug for FakeStampClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeStampClock")
            .field("audio_clock_ppm", &self.cfg.audio_clock_ppm)
            .field("host_crystal_ppm", &self.cfg.host_crystal_ppm)
            .finish_non_exhaustive()
    }
}

impl crate::stamp::StampClock for FakeStampClock {
    fn pair(&self) -> Option<crate::stamp::ClockPair> {
        let frames = self.now_frames.load(Ordering::Acquire);
        Some(crate::stamp::ClockPair {
            stamp_ns: self.cfg.host_ns(frames),
            disciplined_ns: self.cfg.true_ns(frames),
        })
    }

    fn now_ns(&self) -> Option<u64> {
        Some(self.cfg.host_ns(self.now_frames.load(Ordering::Acquire)))
    }

    fn system_pair(&self) -> crate::stamp::SystemRead {
        let frames = self.now_frames.load(Ordering::Acquire);
        // The simulated system clock keeps true time, offset by the host's stated error.
        let system = self
            .system_origin_ns
            .saturating_add(self.cfg.true_ns(frames))
            .saturating_add_signed(self.cfg.system_offset_ns)
            .saturating_add_signed(self.cfg.system_step_ns(frames));
        crate::stamp::SystemRead::Pair(crate::stamp::SystemPair {
            stamp_ns: self.cfg.host_ns(frames),
            system_ns: system,
        })
    }

    /// Simulated reads are exact: none is ever late, so none is refused.
    fn refuses_late_reads(&self) -> bool {
        false
    }
}
