use thiserror::Error;

use crate::backend::{Direction, StaticLatency};

use super::{FAKE_DEVICE_ID, FAKE_INPUT_ID, FAKE_OUTPUT_ID};

/// How the fake lists its inputs and outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakeEndpoints {
    /// One device with both directions, like a JACK server or a Core Audio interface.
    #[default]
    Duplex,
    /// An input-only device ([`FAKE_INPUT_ID`]) and an output-only one
    /// ([`FAKE_OUTPUT_ID`]) under one name, like one interface listed once per
    /// direction: a session must name a different output device than its input device to
    /// play anything.
    Split,
}

impl FakeEndpoints {
    /// The id of the device carrying `direction`.
    pub(super) fn id(self, direction: Direction) -> &'static str {
        match (self, direction) {
            (Self::Duplex, _) => FAKE_DEVICE_ID,
            (Self::Split, Direction::Input) => FAKE_INPUT_ID,
            (Self::Split, Direction::Output) => FAKE_OUTPUT_ID,
        }
    }
}

/// How the simulated callback is driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakeDrive {
    /// A test calls [`FakeDriver::step`](super::FakeDriver::step). [`Backend::open`](crate::backend::Backend::open) parks the driver for
    /// [`FakeBackend::take_driver`](super::FakeBackend::take_driver); [`FakeBackend::open_manual`](super::FakeBackend::open_manual) returns it directly.
    Manual,
    /// A background thread steps the device.
    Thread(Pace),
}

/// Speed of a [`FakeDrive::Thread`] device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Each block delivered when its last frame has been captured in wall-clock time, the
    /// device's own clock ([`FakeConfig::audio_clock_ppm`] and every
    /// [`FakeFault::ClockStep`]) against the wall clock: a device +7 ppm fast delivers 7 ppm
    /// more samples a second, as its stamps say.
    Realtime,
    /// As fast as possible (stresses the transport; the consumer will overflow).
    Unpaced,
}

/// Content of the device inputs before loopback paths and noise are added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputContent {
    /// Zeros.
    Silence,
    /// [`signature`] values, unique per (device channel, sample index), for routing tests.
    /// Not audio-like.
    Signature,
    /// One continuous signal of true time, the same on every input of every fake device in
    /// every process ([`TrueTimeNoise`](super::TrueTimeNoise)), sampled at each sample's
    /// true capture time `delay_ns` late: two devices on different clocks sample the same
    /// signal, as two interfaces hearing one source do.
    TrueTimeNoise {
        /// The device hears the signal this much late, ns (an integer: the config is `Eq`).
        delay_ns: i64,
    },
    /// One sine per input, each its own frequency and level ([`tone_hz`](super::tone_hz),
    /// [`tone_dbfs`](super::tone_dbfs)): audio-like content that tells the inputs apart.
    /// The rate must be above twice [`TONE_MAX_HZ`](super::TONE_MAX_HZ), the inputs at most
    /// [`TONE_INPUTS`](super::TONE_INPUTS).
    Tones,
}

/// Deterministic per-channel content of [`InputContent::Signature`].
pub fn signature(device_channel: u16, sample: u64) -> f32 {
    (f32::from(device_channel) + 1.0) * 1000.0 + (sample % 1000) as f32
}

/// An analog path from a device output to a device input: delay, an optional memoryless
/// nonlinearity, then a short FIR, plus independent Gaussian noise. A cable loopback is
/// `fir = [1.0]`, noise 0; an acoustic measurement path is a room/speaker impulse response
/// plus ambient noise, and a distorting driver in front of it is the nonlinearity (a
/// Hammerstein model, whose harmonic levels are known analytically).
#[derive(Clone, Debug, PartialEq)]
pub struct FakePath {
    /// Device output channel.
    pub output: u16,
    /// Device input channel.
    pub input: u16,
    /// Whole-sample delay, output→input.
    pub delay_frames: u32,
    /// Impulse response applied after the delay.
    pub fir: Vec<f32>,
    /// RMS of noise added to the input by this path.
    pub noise_rms: f32,
    /// Coefficients `[c2, c3, …]` of `y = x + c2·x² + c3·x³ + …`, applied to each output
    /// sample before the FIR; empty = linear. A sine of peak `A` then has a second harmonic of
    /// `c2·A²/2` and a third of `c3·A³/4` (with `¾·c3·A³` added to the fundamental).
    pub nonlinearity: Vec<f64>,
    /// A diffuse room tail added after the FIR; `None` = none.
    pub reverb: Option<FakeReverb>,
    /// A compressor whose gain takes time to follow the level; `None` = none. Its gain is on
    /// what the FIR leaves, so the nonlinearity's harmonics keep their level re the
    /// fundamental.
    pub compressor: Option<FakeCompressor>,
}

/// A feed-forward compressor whose attack, release, overshoot and thump on a sine follow from
/// these numbers in closed form.
///
/// The detector reads the output's peak level from three samples of a sine of `detector_hz`,
/// `ω = 2π·detector_hz/fs` and `n` the sample that arrives at the input:
/// `level² = x[n]² + ((x[n+1] − x[n−1]) / (2·sin ω))²`, exact on a steady sine and
/// free of ripple, so it adds no distortion; only the samples right before and at a step mix the
/// two sides of it. It asks for
/// `G = (1 − 1/ratio)·max(0, level − threshold)` dB of gain reduction, and the reduction
/// follows that by one pole in dB: `gr[n] = gr[n−1] + (G − gr[n−1])·(1 − e^{−1/(τ·fs)})`, with
/// `τ` the attack while `G` is above it and the release otherwise. From a step on,
/// `gr(t) = G·(1 − e^{−t/attack})`; after a burst that ended at `g`, `gr(t) = g·e^{−t/release}`.
///
/// The thump is `thump_per_db` of DC for each dB of `gr`, through a coupling capacitor of time
/// constant `thump_decay_s` (a one-pole high-pass).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FakeCompressor {
    /// Where it sets in: the level of a sine, 0 dBFS peaking at full scale at the output.
    pub threshold_dbfs: f64,
    /// Input dB per output dB above the threshold, 1 or more.
    pub ratio: f64,
    /// Attack time constant, seconds.
    pub attack_s: f64,
    /// Release time constant, seconds.
    pub release_s: f64,
    /// Frequency of the sine the detector reads, Hz.
    pub detector_hz: f64,
    /// DC added per dB of gain reduction, full scale 1; 0 = no thump.
    pub thump_per_db: f64,
    /// Time constant the DC decays with, seconds.
    pub thump_decay_s: f64,
}

impl FakeCompressor {
    fn valid(&self, sample_rate: u32) -> bool {
        let positive = |x: f64| x.is_finite() && x > 0.0;
        self.threshold_dbfs.is_finite()
            && self.ratio >= 1.0
            && positive(self.attack_s)
            && positive(self.release_s)
            && positive(self.detector_hz)
            && 2.0 * self.detector_hz < f64::from(sample_rate)
            && self.thump_per_db.is_finite()
            && positive(self.thump_decay_s)
    }
}

/// A diffuse room tail: a Schroeder reverberator (eight parallel feedback combs, then four
/// series all-passes). Every comb's loop gain is set so its energy falls 60 dB in `t60_s`,
/// at every frequency, and the all-passes change no level: the tail decays with exactly
/// that reverberation time, which a room measurement can be checked against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FakeReverb {
    /// Reverberation time, seconds.
    pub t60_s: f32,
    /// Gain of the tail re the path's direct sound.
    pub level: f32,
}

impl FakePath {
    /// A clean cable: delay only.
    pub fn loopback(output: u16, input: u16, delay_frames: u32) -> Self {
        Self {
            output,
            input,
            delay_frames,
            fir: vec![1.0],
            noise_rms: 0.0,
            nonlinearity: Vec::new(),
            reverb: None,
            compressor: None,
        }
    }

    /// An acoustic path: delay, impulse response `fir`, additive noise.
    pub fn acoustic(
        output: u16,
        input: u16,
        delay_frames: u32,
        fir: Vec<f32>,
        noise_rms: f32,
    ) -> Self {
        Self {
            output,
            input,
            delay_frames,
            fir,
            noise_rms,
            nonlinearity: Vec::new(),
            reverb: None,
            compressor: None,
        }
    }

    /// This path with the memoryless nonlinearity `[c2, c3, …]` (see
    /// [`FakePath::nonlinearity`]).
    pub fn distorting(mut self, coefficients: Vec<f64>) -> Self {
        self.nonlinearity = coefficients;
        self
    }

    /// This path with a diffuse room tail ([`FakeReverb`]).
    pub fn reverberant(mut self, reverb: FakeReverb) -> Self {
        self.reverb = Some(reverb);
        self
    }
}

/// A scripted fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakeFault {
    /// Output frames `at_output_sample .. +frames` never reach the DAC (a silent render
    /// glitch). No flag is raised: only the loopback can see it.
    DropOutputFrames {
        /// First output index dropped.
        at_output_sample: u64,
        /// Frames dropped.
        frames: u32,
    },
    /// Output frames `at_output_sample .. +frames` are played twice. No flag is raised.
    RepeatOutputFrames {
        /// First output index repeated.
        at_output_sample: u64,
        /// Frames repeated.
        frames: u32,
    },
    /// Output frames `at_output_sample .. +frames` are played as silence, in their place:
    /// programme that pauses. No flag is raised.
    MuteOutput {
        /// First output index muted.
        at_output_sample: u64,
        /// Frames muted.
        frames: u32,
    },
    /// The host reports an xrun before block `at_block`, but the frame counter stays
    /// contiguous (a late JACK cycle).
    XrunFlag {
        /// Callback number (0-based).
        at_block: u64,
    },
    /// The device loses `lost_frames` frames before block `at_block`: the counter jumps, the
    /// DAC plays silence and the captured frames are discarded; an xrun is reported.
    Xrun {
        /// Callback number (0-based).
        at_block: u64,
        /// Frames lost.
        lost_frames: u32,
    },
    /// The host reports a configuration change before block `at_block`.
    ConfigChange {
        /// Callback number (0-based).
        at_block: u64,
    },
    /// From the first frame of block `at_block` the device's clock runs `ppb` faster (an
    /// interface relocking or falling back to its crystal): its samples, its stamps and, in
    /// [`Pace::Realtime`], its pacing follow. Steps add up.
    ClockStep {
        /// Callback number (0-based).
        at_block: u64,
        /// The change of rate, parts per billion (an integer: the config is `Eq`).
        ppb: i64,
    },
    /// Blocks `at_block .. at_block + blocks` carry no capture stamp, as from a backend
    /// whose stamp source stopped.
    NoCaptureStamps {
        /// Callback number (0-based) of the first block without a stamp.
        at_block: u64,
        /// Blocks without a stamp.
        blocks: u64,
    },
    /// From the first frame of block `at_block` the host's system clock reads `ns` later (an
    /// NTP step, a PTP re-lock that steps): the stamp clock and the samples run on. Steps
    /// add up.
    SystemTimeStep {
        /// Callback number (0-based).
        at_block: u64,
        /// The step, ns (positive: the system clock jumps ahead).
        ns: i64,
    },
    /// From the first frame of block `at_block` the capture stamps read `ns` later against
    /// the frame count, with no flag and no gap in the index: an audio server that lost
    /// whole periods without saying so, or a step of the host's stamp clock. Steps add up.
    CaptureStampStep {
        /// Callback number (0-based).
        at_block: u64,
        /// The move, ns (positive: the stamps later).
        ns: i64,
    },
}

/// Fake device settings.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeConfig {
    /// Rate, Hz. The device runs only at this rate.
    pub sample_rate: u32,
    /// Frames per callback. The device runs only at this size.
    pub block_frames: u32,
    /// Device input channels.
    pub inputs: u16,
    /// Device output channels.
    pub outputs: u16,
    /// Who steps the device.
    pub drive: FakeDrive,
    /// Seed for all noise.
    pub seed: u64,
    /// Base input content.
    pub input_content: InputContent,
    /// Gaussian noise RMS on every input.
    pub input_noise_rms: f32,
    /// Analog paths from outputs to inputs.
    pub paths: Vec<FakePath>,
    /// DAC clock error relative to the ADC, ppm; positive = DAC fast.
    pub drift_ppm: f64,
    /// Device clock error against true time (what the host's disciplined clock keeps),
    /// ppm; positive = the device fast: a frame takes `1e9 / (rate · (1 + ppm·1e-6))` ns of
    /// true time. Host stamps, [`InputContent::TrueTimeNoise`] and [`Pace::Realtime`]
    /// follow it; [`FakeFault::ClockStep`] changes it from a block on.
    pub audio_clock_ppm: f64,
    /// Error of the clock the host stamps blocks on (its undisciplined crystal) against true
    /// time, ppm; positive = the crystal fast. Block and output-tick stamps are on it; the
    /// stream's [`StampClock`](crate::StampClock) pairs it with the simulated disciplined
    /// clock, which keeps true time.
    pub host_crystal_ppm: f64,
    /// Error of the host's system clock against true time, ns; positive = ahead. Two fake
    /// rigs with different offsets are two hosts whose disciplined clocks disagree.
    pub system_offset_ns: i64,
    /// Error of the block capture stamps over the stream's first seconds; `None`: every
    /// stamp exact from the first block.
    pub start_stamp_error: Option<StartStampError>,
    /// Scripted faults.
    pub faults: Vec<FakeFault>,
    /// Raw frame counter of the first block (to exercise the 32-bit wrap).
    pub counter_origin: u32,
    /// A [`FakeDrive::Thread`] device stops producing after this many blocks.
    pub stop_after_blocks: Option<u64>,
    /// How far ahead DAC history is kept for drift, in seconds of run time.
    pub drift_horizon_seconds: f64,
    /// What the device states its latency is. Stated only: the audio's delay is the
    /// [`Self::paths`]'.
    pub latency: StaticLatency,
    /// Names of the input channels as listed (one per input); `None`: unnamed, like a device
    /// whose driver names no channels.
    pub input_names: Option<Vec<String>>,
    /// Names of the output channels as listed (one per output).
    pub output_names: Option<Vec<String>>,
    /// One device or one per direction.
    pub endpoints: FakeEndpoints,
    /// A [`Pace::Realtime`] device that makes a block more than a period late counts an xrun
    /// and goes on from then (no catch-up burst), so a load measured on it cannot pass for
    /// real time when it was not. Off: it catches up unreported, which keeps a test on a
    /// loaded host free of xruns no real device made.
    pub late_xruns: bool,
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            block_frames: 256,
            inputs: 4,
            outputs: 2,
            drive: FakeDrive::Manual,
            seed: 1,
            input_content: InputContent::Silence,
            input_noise_rms: 0.0,
            paths: Vec::new(),
            drift_ppm: 0.0,
            audio_clock_ppm: 0.0,
            host_crystal_ppm: 0.0,
            system_offset_ns: 0,
            start_stamp_error: None,
            faults: Vec::new(),
            counter_origin: 0,
            stop_after_blocks: None,
            drift_horizon_seconds: 1800.0,
            latency: StaticLatency::Unknown,
            input_names: None,
            output_names: None,
            endpoints: FakeEndpoints::Duplex,
            late_xruns: false,
        }
    }
}

/// A stamp error at the stream's start that decays away, as a device's stamps do while
/// the filter that derives them from interrupt times (JACK's DLL, a driver's own) settles
/// on the period: each block's capture stamp is off by `offset_ns · e^(−t / decay_s)`, `t`
/// the block's time since the stream's first frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StartStampError {
    /// The first block's stamp is this late, ns; negative: early.
    pub offset_ns: f64,
    /// Time constant of the decay, s.
    pub decay_s: f64,
}

/// A [`FakeConfig`] that cannot be simulated.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum FakeConfigError {
    /// Rate, block size or input count is zero.
    #[error("{0} must be non-zero")]
    Zero(&'static str),
    /// A path names a channel the device does not have.
    #[error("path {path}: {direction:?} channel {channel} does not exist")]
    PathChannel {
        /// Index into `paths`.
        path: usize,
        /// Which end.
        direction: Direction,
        /// The channel.
        channel: u16,
    },
    /// A path has an empty impulse response.
    #[error("path {0}: empty FIR")]
    EmptyFir(usize),
    /// A noise level, drift or horizon is not finite, or a noise level is negative.
    #[error("{0} must be finite and non-negative (drift: finite, |ppm| < 10^5)")]
    BadNumber(&'static str),
    /// An [`FakeFault::Xrun`] before block 0.
    #[error("an xrun with lost frames cannot precede the first block")]
    XrunAtFirstBlock,
    /// Two output faults overlap, or one has zero frames.
    #[error("output faults overlap or are empty")]
    OutputFaults,
    /// [`InputContent::Tones`] at a rate that cannot carry its highest tone.
    #[error("tones need a rate above {} Hz", 2 * super::TONE_MAX_HZ)]
    TonesAboveNyquist,
    /// [`InputContent::Tones`] on more inputs than have distinct tones.
    #[error("tones are distinct on at most {} inputs", super::TONE_INPUTS)]
    TooManyTones,
    /// Channel names given, but not one per channel.
    #[error("channel names must name every channel of their direction")]
    ChannelNames,
}

impl FakeConfig {
    pub(super) fn validate(&self) -> Result<(), FakeConfigError> {
        if self.sample_rate == 0 {
            return Err(FakeConfigError::Zero("sample_rate"));
        }
        if self.block_frames == 0 {
            return Err(FakeConfigError::Zero("block_frames"));
        }
        if self.inputs == 0 {
            return Err(FakeConfigError::Zero("inputs"));
        }
        if self.input_content == InputContent::Tones && self.sample_rate <= 2 * super::TONE_MAX_HZ {
            return Err(FakeConfigError::TonesAboveNyquist);
        }
        if self.input_content == InputContent::Tones && self.inputs > super::TONE_INPUTS {
            return Err(FakeConfigError::TooManyTones);
        }
        if self
            .input_names
            .as_ref()
            .is_some_and(|n| n.len() != usize::from(self.inputs))
            || self
                .output_names
                .as_ref()
                .is_some_and(|n| n.len() != usize::from(self.outputs))
        {
            return Err(FakeConfigError::ChannelNames);
        }
        let ok = |x: f64| x.is_finite() && x >= 0.0;
        if !ok(f64::from(self.input_noise_rms)) {
            return Err(FakeConfigError::BadNumber("input_noise_rms"));
        }
        if !(self.drift_ppm.is_finite() && self.drift_ppm.abs() < 1e5) {
            return Err(FakeConfigError::BadNumber("drift_ppm"));
        }
        let stepped = self.faults.iter().try_fold(0i64, |sum, f| match *f {
            FakeFault::ClockStep { ppb, .. } => sum.checked_add(ppb),
            _ => Some(sum),
        });
        let worst = stepped.map(|ppb| self.audio_clock_ppm + ppb as f64 * 1e-3);
        if !(self.audio_clock_ppm.is_finite()
            && self.audio_clock_ppm.abs() < 1e5
            && worst.is_some_and(|w| w.abs() < 1e5))
        {
            return Err(FakeConfigError::BadNumber("audio_clock_ppm"));
        }
        if !(self.host_crystal_ppm.is_finite() && self.host_crystal_ppm.abs() < 1e5) {
            return Err(FakeConfigError::BadNumber("host_crystal_ppm"));
        }
        if self.start_stamp_error.is_some_and(|e| {
            !(e.offset_ns.is_finite()
                && e.offset_ns.abs() < 1e9
                && e.decay_s.is_finite()
                && e.decay_s > 0.0)
        }) {
            return Err(FakeConfigError::BadNumber("start_stamp_error"));
        }
        if !ok(self.drift_horizon_seconds) {
            return Err(FakeConfigError::BadNumber("drift_horizon_seconds"));
        }
        for (i, p) in self.paths.iter().enumerate() {
            if p.output >= self.outputs {
                return Err(FakeConfigError::PathChannel {
                    path: i,
                    direction: Direction::Output,
                    channel: p.output,
                });
            }
            if p.input >= self.inputs {
                return Err(FakeConfigError::PathChannel {
                    path: i,
                    direction: Direction::Input,
                    channel: p.input,
                });
            }
            if p.fir.is_empty() {
                return Err(FakeConfigError::EmptyFir(i));
            }
            if !ok(f64::from(p.noise_rms))
                || p.reverb
                    .is_some_and(|r| !(r.t60_s.is_finite() && r.t60_s > 0.0 && r.level.is_finite()))
                || p.fir.iter().any(|c| !c.is_finite())
                || p.nonlinearity.iter().any(|c| !c.is_finite())
            {
                return Err(FakeConfigError::BadNumber("path noise_rms / fir"));
            }
            // The detector reads one sample ahead of the path.
            if p.compressor
                .is_some_and(|c| p.delay_frames == 0 || !c.valid(self.sample_rate))
            {
                return Err(FakeConfigError::BadNumber("path compressor"));
            }
        }
        if self
            .faults
            .iter()
            .any(|f| matches!(f, FakeFault::Xrun { at_block: 0, .. }))
        {
            // Frames lost before the first block would be invisible: the first block is
            // index 0 by definition.
            return Err(FakeConfigError::XrunAtFirstBlock);
        }
        let spans = output_faults(&self.faults);
        if spans.iter().any(|s| s.frames == 0)
            || spans
                .windows(2)
                .any(|w| w[0].at + u64::from(w[0].frames) > w[1].at)
        {
            return Err(FakeConfigError::OutputFaults);
        }
        Ok(())
    }

    pub(super) fn ns(&self, frames: u64) -> u64 {
        (u128::from(frames) * 1_000_000_000 / u128::from(self.sample_rate)) as u64
    }

    /// True time `frames` after the stream's start: the device runs
    /// [`Self::audio_clock_ppm`] fast against it, and from each [`FakeFault::ClockStep`]'s
    /// block on faster by its step.
    pub(super) fn true_ns(&self, frames: u64) -> u64 {
        if self.audio_clock_ppm == 0.0 && !self.has_clock_steps() {
            return self.ns(frames);
        }
        self.true_time_ns(frames) as u64
    }

    fn has_clock_steps(&self) -> bool {
        self.faults
            .iter()
            .any(|f| matches!(f, FakeFault::ClockStep { .. }))
    }

    /// [`Self::true_ns`] unrounded: the device's clock integrated over its segments, each
    /// at the rate in force from its first frame. A pure function of the config, so the
    /// stamp clock and the pacing read the clock the samples were made on.
    pub(super) fn true_time_ns(&self, frames: u64) -> f64 {
        let fs = f64::from(self.sample_rate);
        let ns = |n: u64, ppm: f64| n as f64 / (fs * (1.0 + ppm * 1e-6)) * 1e9;
        let mut ppm = self.audio_clock_ppm;
        let (mut from, mut t) = (0u64, 0.0);
        let mut done: Option<u64> = None;
        // Steps in block order; a handful at most, so a scan per step allocates nothing.
        while let Some(block) = self
            .clock_step_blocks()
            .filter(|&b| done.is_none_or(|d| b > d))
            .min()
        {
            let at = self.block_frame(block);
            if at >= frames {
                break;
            }
            t += ns(at - from, ppm);
            ppm = self.clock_ppm(block);
            from = at;
            done = Some(block);
        }
        t + ns(frames - from, ppm)
    }

    fn clock_step_blocks(&self) -> impl Iterator<Item = u64> + '_ {
        self.faults.iter().filter_map(|f| match *f {
            FakeFault::ClockStep { at_block, .. } => Some(at_block),
            _ => None,
        })
    }

    /// The device's clock error in block `block`, ppm.
    pub(super) fn clock_ppm(&self, block: u64) -> f64 {
        let ppb: i64 = self
            .faults
            .iter()
            .map(|f| match *f {
                FakeFault::ClockStep { at_block, ppb } if at_block <= block => ppb,
                _ => 0,
            })
            .sum();
        self.audio_clock_ppm + ppb as f64 * 1e-3
    }

    /// The first frame of block `block`: the blocks before it and the frames every
    /// [`FakeFault::Xrun`] up to it lost.
    pub(super) fn block_frame(&self, block: u64) -> u64 {
        let lost: u64 = self
            .faults
            .iter()
            .map(|f| match *f {
                FakeFault::Xrun {
                    at_block,
                    lost_frames,
                } if at_block <= block => u64::from(lost_frames),
                _ => 0,
            })
            .sum();
        block * u64::from(self.block_frames) + lost
    }

    /// What every [`FakeFault::SystemTimeStep`] up to `frames` after the stream's start
    /// adds to the host's system time, ns.
    pub(super) fn system_step_ns(&self, frames: u64) -> i64 {
        self.faults
            .iter()
            .map(|f| match *f {
                FakeFault::SystemTimeStep { at_block, ns }
                    if self.block_frame(at_block) <= frames =>
                {
                    ns
                }
                _ => 0,
            })
            .sum()
    }

    /// Whether block `block` carries a capture stamp.
    pub(super) fn stamps_block(&self, block: u64) -> bool {
        !self.faults.iter().any(|f| {
            matches!(*f, FakeFault::NoCaptureStamps { at_block, blocks }
                if (at_block..at_block.saturating_add(blocks)).contains(&block))
        })
    }

    /// Host stamp-clock time `frames` after the stream's start: true time on a crystal
    /// [`Self::host_crystal_ppm`] fast.
    pub(super) fn host_ns(&self, frames: u64) -> u64 {
        if self.host_crystal_ppm == 0.0 {
            return self.true_ns(frames);
        }
        (self.true_ns(frames) as f64 * (1.0 + self.host_crystal_ppm * 1e-6)) as u64
    }

    /// The capture stamp of the block whose first frame is `frames` after the stream's
    /// start: host time, moved by every [`FakeFault::CaptureStampStep`] so far, off by the
    /// start-up error while it lasts.
    pub(super) fn capture_ns(&self, frames: u64) -> u64 {
        let moved: i64 = self
            .faults
            .iter()
            .map(|f| match *f {
                FakeFault::CaptureStampStep { at_block, ns }
                    if self.block_frame(at_block) <= frames =>
                {
                    ns
                }
                _ => 0,
            })
            .sum();
        let host = self.host_ns(frames).saturating_add_signed(moved);
        let Some(e) = self.start_stamp_error else {
            return host;
        };
        let t = frames as f64 / f64::from(self.sample_rate);
        host.saturating_add_signed((e.offset_ns * (-t / e.decay_s).exp()).round() as i64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OutputFault {
    pub(super) at: u64,
    pub(super) frames: u32,
    pub(super) kind: OutputFaultKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutputFaultKind {
    Drop,
    Repeat,
    Mute,
}

pub(super) fn output_faults(faults: &[FakeFault]) -> Vec<OutputFault> {
    let mut v: Vec<OutputFault> = faults
        .iter()
        .filter_map(|f| match *f {
            FakeFault::DropOutputFrames {
                at_output_sample,
                frames,
            } => Some(OutputFault {
                at: at_output_sample,
                frames,
                kind: OutputFaultKind::Drop,
            }),
            FakeFault::RepeatOutputFrames {
                at_output_sample,
                frames,
            } => Some(OutputFault {
                at: at_output_sample,
                frames,
                kind: OutputFaultKind::Repeat,
            }),
            FakeFault::MuteOutput {
                at_output_sample,
                frames,
            } => Some(OutputFault {
                at: at_output_sample,
                frames,
                kind: OutputFaultKind::Mute,
            }),
            _ => None,
        })
        .collect();
    v.sort_by_key(|f| f.at);
    v
}
