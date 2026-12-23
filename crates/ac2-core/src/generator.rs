//! Stimulus generation: noise, periodic pink, sine, ESS; level conventions per design Q4.
//!
//! Everything here is built for an audio callback: [`Generator::new`] does all allocation,
//! planning and filter design; [`Generator::fill`] only does arithmetic and atomic loads, for
//! any block size, and the output does not depend on how the stream is cut into blocks.
//!
//! Level convention (decision 4a): the level is the signal's RMS in dBFS, where 0 dBFS RMS is
//! the RMS of a full-scale sine (1/√2 FS). A level whose RMS times the signal's crest factor
//! would exceed full scale is refused with the maximum achievable level; nothing clips
//! silently. The crest is a true-peak crest (BS.1770 Annex 2, [`crate::ppm::TruePeak`]): a
//! converter reconstructs the peaks between samples, and a signal whose samples stay inside
//! full scale can still overload the converter and read over 0 dBTP.
//! The 4× interpolator itself reads the continuous peak a few tenths of a dB low near the
//! top of the band, so "within 0 dBTP" holds by that meter: a converter can still see a
//! little more from periodic pink at its maximum level under a 0 dBFS bound.
//!
//! Every source produces a unit-RMS sequence; the output is that sequence times a gain that
//! ramps linearly over [`RAMP_SECONDS`] whenever the level or mute changes, so level changes
//! never step. The one exception is the dynamics programme ([`Signal::Programme`]): its own
//! steps, inside one constant generator level, are the stimulus a dynamics test needs.
//!
//! The programme is also the one source whose output depends on when blocks are cut: it
//! reads its [`Release`] counter once per `fill`, so a rest the analysis releases ends at the
//! first onset point after the start of the block that saw the release.

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2, TAU};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::dynamics::{Programme, Release, Rests};
use crate::ppm::{true_peak_gain_bound, true_peak_periodic};

use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

mod ess;
mod filters;
mod tone;

pub use ess::{EssInverse, EssPlan};
use filters::{Biquad, PinkFilter, band_filters};
pub use tone::ToneControl;

/// Duration of the linear gain ramp applied to every level or mute change.
pub const RAMP_SECONDS: f64 = 0.020;

/// Duration of [`LevelControl::fade_out`]; equal to the gain ramp.
pub const FADE_OUT_SECONDS: f64 = RAMP_SECONDS;

/// True-peak crest factor assumed for filtered free-running noise, whose worst-case peak is
/// far above what it ever reaches (the exact bound, used when it is lower, is the uniform
/// drive's peak √3 times the impulse response's L1 norm times
/// [`crate::ppm::true_peak_gain_bound`]).
///
/// The cap is statistical, not a bound: the noise is driven by bounded uniform samples, so
/// its tails are lighter than Gaussian, and a Gaussian exceeds 6σ with probability 2·10⁻⁹
/// per sample. The interpolated samples a true-peak meter reads are filtered noise of the
/// same RMS (the noise's power lies in the interpolator's passband), so the same holds
/// between the samples. A sample that still exceeds full scale is saturated and counted in
/// [`Generator::clipped_samples`]; an inter-sample peak over full scale is neither (only the
/// converter sees it), at the same 6σ rarity.
pub const FILTERED_NOISE_CREST: f64 = 6.0;

/// Pink noise is −3 dB/oct from this frequency up; below it the spectrum flattens so the
/// signal carries no runaway infrasonic energy.
pub const PINK_CORNER_HZ: f64 = 5.0;

/// Band over which pink noise is specified to follow −3 dB/oct within
/// [`PINK_FLATNESS_DB`].
pub const PINK_SPEC_BAND_HZ: (f64, f64) = (20.0, 20_000.0);

/// Maximum deviation (±dB) of the free-running pink filter from an ideal −3 dB/oct line
/// over [`PINK_SPEC_BAND_HZ`] (or up to 0.45·fs at rates below 44.1 kHz).
pub const PINK_FLATNESS_DB: f64 = 0.5;

const SQRT_3: f64 = 1.732_050_807_568_877_2;

/// Converts a level in dBFS RMS to an RMS value in FS units (0 dBFS → 1/√2).
pub fn dbfs_to_rms(level_dbfs: f64) -> f64 {
    10f64.powf(level_dbfs / 20.0) * FRAC_1_SQRT_2
}

/// Converts an RMS value in FS units to dBFS RMS (1/√2 → 0 dBFS).
pub fn rms_to_dbfs(rms: f64) -> f64 {
    20.0 * (rms * SQRT_2).log10()
}

/// The sample-peak limit, dB re full scale, that matches an RMS ceiling: the largest crest
/// factor any generator signal is allowed ([`FILTERED_NOISE_CREST`]) times the ceiling RMS,
/// capped at full scale. Generators refuse levels whose own (true-peak, so never below the
/// sample peak) crest would exceed it, so an output path enforcing this limit acts only on
/// a computation error upstream.
pub fn peak_limit_db(ceiling_dbfs: f64) -> f64 {
    let peak = (dbfs_to_rms(ceiling_dbfs) * FILTERED_NOISE_CREST).min(1.0);
    (20.0 * peak.max(1e-12).log10()).min(0.0)
}

/// Highest level (dBFS RMS) at which a signal with this crest factor stays within full scale.
pub fn max_level_for_crest(crest: f64) -> f64 {
    rms_to_dbfs(1.0 / crest)
}

/// Why a generator configuration or level was refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GeneratorError {
    /// The requested RMS times the crest factor would exceed full scale.
    WouldClip {
        /// Requested level, dBFS RMS.
        requested_dbfs: f64,
        /// Highest level this signal can be emitted at without clipping, dBFS RMS.
        max_dbfs: f64,
    },
    /// The requested level is above the configured global maximum.
    AboveCeiling {
        /// Requested level, dBFS RMS.
        requested_dbfs: f64,
        /// Global maximum level, dBFS RMS.
        ceiling_dbfs: f64,
    },
    /// The level is NaN or infinite.
    NonFiniteLevel,
    /// The sample rate is outside 8 kHz … 768 kHz.
    InvalidSampleRate,
    /// A frequency is not finite, not positive or not below Nyquist.
    InvalidFrequency,
    /// Band-limit corners are not ordered high-pass < low-pass.
    InvalidBand,
    /// Band-limiting only applies to noise signals.
    BandLimitNotApplicable,
    /// The periodic-noise period is not a power of two in 2^10 … 2^24.
    InvalidPeriod,
    /// ESS duration or fades are invalid, or too short for one start-frequency cycle.
    InvalidSweep,
    /// A periodic-noise period cannot satisfy the requested search width and tail.
    InvalidSearchSpan,
    /// A dynamics programme's level is not its highest burst level, where its unit-RMS
    /// normalisation is taken.
    ProgrammeLevel,
}

impl std::fmt::Display for GeneratorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WouldClip {
                requested_dbfs,
                max_dbfs,
            } => write!(
                f,
                "{requested_dbfs:.2} dBFS would clip; maximum for this signal is {max_dbfs:.2} dBFS"
            ),
            Self::AboveCeiling {
                requested_dbfs,
                ceiling_dbfs,
            } => write!(
                f,
                "{requested_dbfs:.2} dBFS is above the global maximum {ceiling_dbfs:.2} dBFS"
            ),
            Self::NonFiniteLevel => write!(f, "level is not finite"),
            Self::InvalidSampleRate => write!(f, "sample rate out of range"),
            Self::InvalidFrequency => write!(f, "frequency must be positive and below Nyquist"),
            Self::InvalidBand => write!(f, "high-pass corner must be below low-pass corner"),
            Self::BandLimitNotApplicable => write!(f, "band-limiting applies to noise only"),
            Self::InvalidPeriod => write!(f, "period must be a power of two in 2^10..=2^24"),
            Self::InvalidSweep => write!(f, "invalid sweep duration or fades"),
            Self::InvalidSearchSpan => write!(f, "search width and tail must be non-negative"),
            Self::ProgrammeLevel => {
                write!(f, "a dynamics programme plays at its highest burst level")
            }
        }
    }
}

impl std::error::Error for GeneratorError {}

/// Exponential sine sweep parameters (Farina; synchronised per Novak et al. 2015).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EssConfig {
    /// Start frequency, Hz.
    pub start_hz: f64,
    /// End frequency, Hz (≤ Nyquist).
    pub end_hz: f64,
    /// Requested duration, s. The rate constant is rounded so that `start_hz · L` is an
    /// integer, which puts every harmonic's impulse response in phase; the actual duration
    /// is [`EssPlan::duration_s`].
    pub duration_s: f64,
    /// Half-cosine fade-in, s, so the sweep starts without a step.
    pub fade_in_s: f64,
    /// Half-cosine fade-out, s.
    pub fade_out_s: f64,
}

/// Noise and tone sources.
#[derive(Debug, Clone, PartialEq)]
pub enum Signal {
    /// Uniform white noise (crest factor √3 when not band-limited).
    White,
    /// Free-running pink noise from a filtered white source.
    Pink,
    /// Pink noise that repeats exactly every `period` samples (power of two, see
    /// [`periodic_period`]); random phase, exact 1/√f magnitude per bin.
    PeriodicPink {
        /// Period in samples.
        period: usize,
    },
    /// Sine.
    Sine {
        /// Frequency, Hz.
        freq_hz: f64,
    },
    /// One exponential sine sweep, then silence.
    Ess(EssConfig),
    /// A dynamics programme (`crate::dynamics`), then silence. The generator's level is the
    /// programme's highest burst level.
    Programme {
        /// The programme.
        programme: Arc<Programme>,
        /// The analysis's release counter for adaptive rests.
        release: Release,
    },
}

/// Butterworth order of band-limit filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterOrder {
    /// 12 dB/oct.
    Second,
    /// 24 dB/oct.
    Fourth,
}

/// Optional Butterworth high-pass and low-pass applied to noise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandLimit {
    /// High-pass corner, Hz.
    pub highpass_hz: Option<f64>,
    /// Low-pass corner, Hz.
    pub lowpass_hz: Option<f64>,
    /// Slope of both filters.
    pub order: FilterOrder,
}

impl BandLimit {
    /// Full band, no filters.
    pub const NONE: BandLimit = BandLimit {
        highpass_hz: None,
        lowpass_hz: None,
        order: FilterOrder::Second,
    };

    fn is_none(&self) -> bool {
        self.highpass_hz.is_none() && self.lowpass_hz.is_none()
    }
}

/// Everything needed to build a [`Generator`].
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratorConfig {
    /// What to emit.
    pub signal: Signal,
    /// Sample rate, Hz.
    pub sample_rate: f64,
    /// RNG seed; the same seed gives the same samples.
    pub seed: u64,
    /// Band-limiting (noise only).
    pub band: BandLimit,
    /// Initial level, dBFS RMS.
    pub level_dbfs: f64,
    /// Global maximum level, dBFS RMS; requests above it are refused.
    pub ceiling_dbfs: f64,
}

/// Smallest power-of-two period P (samples) for periodic noise with P > (W + T)·fs and
/// P ≥ `min_span_samples` (PLAN §5.4).
///
/// `search_width_s` is the full width W of the delay search interval (2 s for ±1 s) and
/// `tail_s` the significant response tail T. `min_span_samples` is the largest analysis
/// stage's window span at full rate.
pub fn periodic_period(
    search_width_s: f64,
    tail_s: f64,
    sample_rate: f64,
    min_span_samples: usize,
) -> Result<usize, GeneratorError> {
    check_rate(sample_rate)?;
    if !(search_width_s.is_finite() && tail_s.is_finite()) || search_width_s < 0.0 || tail_s < 0.0 {
        return Err(GeneratorError::InvalidSearchSpan);
    }
    // P must strictly exceed the span, so the smallest admissible P is span + 1.
    let span = ((search_width_s + tail_s) * sample_rate).ceil() as usize;
    let p = (span + 1).max(min_span_samples).max(1).next_power_of_two();
    if p > MAX_PERIOD {
        return Err(GeneratorError::InvalidSearchSpan);
    }
    Ok(p.max(MIN_PERIOD))
}

/// Checks a noise or sine with its band against the sample rate `fs` without building it
/// (a periodic noise's table is up to 2^24 samples): the frequencies [`Generator::new`]
/// would refuse, refused alike. A sweep or programme is not a plain signal.
pub fn check_plain(signal: &Signal, band: &BandLimit, fs: f64) -> Result<(), GeneratorError> {
    check_rate(fs)?;
    match signal {
        Signal::White | Signal::Pink => {}
        Signal::PeriodicPink { period } => {
            if !period.is_power_of_two() || !(MIN_PERIOD..=MAX_PERIOD).contains(period) {
                return Err(GeneratorError::InvalidPeriod);
            }
        }
        Signal::Sine { freq_hz } => {
            if !band.is_none() {
                return Err(GeneratorError::BandLimitNotApplicable);
            }
            return check_freq(*freq_hz, fs);
        }
        Signal::Ess(_) => return Err(GeneratorError::InvalidSweep),
        Signal::Programme { .. } => return Err(GeneratorError::ProgrammeLevel),
    }
    band_filters(band, fs).map(|_| ())
}

const MIN_PERIOD: usize = 1 << 10;
const MAX_PERIOD: usize = 1 << 24;

fn check_rate(fs: f64) -> Result<(), GeneratorError> {
    if fs.is_finite() && (8_000.0..=768_000.0).contains(&fs) {
        Ok(())
    } else {
        Err(GeneratorError::InvalidSampleRate)
    }
}

fn check_freq(f: f64, fs: f64) -> Result<(), GeneratorError> {
    if f.is_finite() && f > 0.0 && f < fs / 2.0 {
        Ok(())
    } else {
        Err(GeneratorError::InvalidFrequency)
    }
}

// ---------------------------------------------------------------------------------------
// RNG

/// xoshiro256++ seeded through SplitMix64: small, fast, deterministic across platforms.
#[derive(Debug, Clone)]
pub(crate) struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        Self {
            s: [next(), next(), next(), next()],
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let s = &mut self.s;
        let result = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }

    /// Uniform in [0, 1).
    pub(crate) fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Uniform in [−√3, √3): zero mean, unit variance, bounded.
    pub(crate) fn uniform_unit_rms(&mut self) -> f64 {
        (2.0 * self.unit() - 1.0) * SQRT_3
    }
}

// ---------------------------------------------------------------------------------------
// Level control

#[derive(Debug)]
struct LevelShared {
    /// Target RMS (FS units) as f64 bits.
    target_rms: AtomicU64,
    muted: AtomicBool,
    crest: f64,
    ceiling_dbfs: f64,
}

/// Thread-safe handle for level and mute. Setters are lock-free atomic stores; the
/// generator picks the new value up at its next [`Generator::fill`] and ramps to it over
/// [`RAMP_SECONDS`].
#[derive(Debug, Clone)]
pub struct LevelControl {
    shared: Arc<LevelShared>,
}

impl LevelControl {
    /// Whether [`Self::set_level_dbfs`] would take `level_dbfs`, nothing changed: a caller
    /// that must change something else with the level checks first.
    pub fn check_level_dbfs(&self, level_dbfs: f64) -> Result<(), GeneratorError> {
        validate_level(level_dbfs, self.shared.crest, self.shared.ceiling_dbfs).map(|_| ())
    }

    /// Sets the level in dBFS RMS, refusing levels that would clip or exceed the ceiling.
    /// A refused request leaves the current level unchanged.
    pub fn set_level_dbfs(&self, level_dbfs: f64) -> Result<(), GeneratorError> {
        let rms = validate_level(level_dbfs, self.shared.crest, self.shared.ceiling_dbfs)?;
        self.shared
            .target_rms
            .store(rms.to_bits(), Ordering::Release);
        Ok(())
    }

    /// Current target level, dBFS RMS (ignores mute).
    pub fn level_dbfs(&self) -> f64 {
        rms_to_dbfs(f64::from_bits(
            self.shared.target_rms.load(Ordering::Acquire),
        ))
    }

    /// Mutes or unmutes with a ramp.
    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Release);
    }

    /// Whether mute is requested.
    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Acquire)
    }

    /// Ramps to silence over [`FADE_OUT_SECONDS`]; the stream may stop once
    /// [`Generator::is_silent`] is true.
    pub fn fade_out(&self) {
        self.set_muted(true);
    }

    /// Highest level this signal can be emitted at without clipping, dBFS RMS.
    pub fn max_level_dbfs(&self) -> f64 {
        max_level_for_crest(self.shared.crest)
    }
}

fn validate_level(level_dbfs: f64, crest: f64, ceiling_dbfs: f64) -> Result<f64, GeneratorError> {
    if !level_dbfs.is_finite() {
        return Err(GeneratorError::NonFiniteLevel);
    }
    if level_dbfs > ceiling_dbfs {
        return Err(GeneratorError::AboveCeiling {
            requested_dbfs: level_dbfs,
            ceiling_dbfs,
        });
    }
    let rms = dbfs_to_rms(level_dbfs);
    // Allow rounding at exactly full scale (a 0 dBFS sine peaks at 1.0).
    if rms * crest > 1.0 + 1e-9 {
        return Err(GeneratorError::WouldClip {
            requested_dbfs: level_dbfs,
            max_dbfs: max_level_for_crest(crest),
        });
    }
    Ok(rms)
}

// ---------------------------------------------------------------------------------------
// Generator

#[derive(Debug)]
enum Source {
    Noise {
        rng: Rng,
        pink: Option<PinkFilter>,
        band: Vec<Biquad>,
        /// 1 / RMS of the filter chain for unit-RMS input.
        norm: f64,
    },
    Table {
        table: Vec<f32>,
        pos: usize,
    },
    Sine {
        phase: f64,
        inc: f64,
        tone: ToneControl,
    },
    Ess {
        plan: EssPlan,
        pos: usize,
    },
    Programme(Box<ProgrammeSource>),
}

impl Source {
    /// Next unit-RMS sample.
    #[inline]
    fn next(&mut self) -> f64 {
        match self {
            Source::Noise {
                rng,
                pink,
                band,
                norm,
            } => {
                let mut x = rng.uniform_unit_rms();
                if let Some(p) = pink {
                    x = p.process(x);
                }
                for b in band.iter_mut() {
                    x = b.process(x);
                }
                x * *norm
            }
            Source::Table { table, pos } => {
                let v = table[*pos];
                *pos += 1;
                if *pos == table.len() {
                    *pos = 0;
                }
                f64::from(v)
            }
            Source::Sine { phase, inc, .. } => {
                let v = phase.sin() * SQRT_2;
                *phase += *inc;
                if *phase >= TAU {
                    *phase -= TAU;
                }
                v
            }
            Source::Ess { plan, pos } => {
                let v = plan.sample(*pos) * SQRT_2;
                if *pos < plan.len {
                    *pos += 1;
                }
                v
            }
            Source::Programme(p) => p.next(),
        }
    }
}

/// Where a programme is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Segment {
    /// The linearity check at `pilot − 6 dB`.
    CheckLow,
    /// The linearity check at `pilot`.
    CheckHigh,
    /// The burst of step `n`.
    Burst(usize),
    /// The rest after step `n`.
    Rest(usize),
    /// The closing fade, samples into it.
    Fade(u32),
    /// Silence for good.
    Done,
}

/// The programme as the audio thread plays it: one carrier period as a table, the amplitude
/// of every segment relative to the highest burst, and the segment playing. Every segment
/// boundary is a multiple of the period from the first sample, and the table starts at the
/// onset point, so each boundary is an onset point.
#[derive(Debug)]
struct ProgrammeSource {
    programme: Arc<Programme>,
    release: Release,
    /// One period, unit RMS at full amplitude, starting at the onset point.
    table: Vec<f64>,
    /// Sample within the period.
    pos: usize,
    /// Periods completed in the current segment.
    periods: u32,
    segment: Segment,
    /// Amplitude of `pilot − 6 dB`, `pilot`, and each burst level, re the highest burst.
    check_amp: f64,
    pilot_amp: f64,
    burst_amps: Vec<f64>,
    fade_len: u32,
    /// The release counter as read at the start of the current `fill`.
    released: u32,
}

impl ProgrammeSource {
    fn new(programme: Arc<Programme>, release: Release) -> Self {
        let p = programme.period as usize;
        let off = programme.onset.offset(programme.period) as usize;
        let table = (0..p)
            .map(|i| (TAU * ((i + off) % p) as f64 / p as f64).sin() * SQRT_2)
            .collect();
        let top = programme.highest_dbfs();
        let amp = |l: f64| 10f64.powf((l - top) / 20.0);
        let fade_len = ((FADE_OUT_SECONDS * programme.sample_rate).round() as u32).max(1);
        Self {
            check_amp: amp(programme.pilot_dbfs - 6.0),
            pilot_amp: amp(programme.pilot_dbfs),
            burst_amps: programme.bursts_dbfs.iter().map(|&l| amp(l)).collect(),
            programme,
            release,
            table,
            pos: 0,
            periods: 0,
            segment: Segment::CheckLow,
            fade_len,
            released: 0,
        }
    }

    fn amplitude(&self) -> f64 {
        match self.segment {
            Segment::CheckLow => self.check_amp,
            Segment::CheckHigh | Segment::Rest(_) => self.pilot_amp,
            Segment::Burst(i) => self.burst_amps[self.programme.step(i).0],
            Segment::Fade(k) => {
                self.pilot_amp * (1.0 - f64::from(k) / f64::from(self.fade_len)).max(0.0)
            }
            Segment::Done => 0.0,
        }
    }

    /// The segment after `self.periods` whole periods of the current one, at a period
    /// boundary.
    fn next_segment(&self) -> Option<Segment> {
        let p = &*self.programme;
        let e = self.periods;
        let last = p.steps() - 1;
        let after_rest = |i: usize| {
            if i == last {
                Segment::Fade(0)
            } else {
                Segment::Burst(i + 1)
            }
        };
        match self.segment {
            Segment::CheckLow => (e >= p.check_periods).then_some(Segment::CheckHigh),
            Segment::CheckHigh => (e >= p.check_periods).then_some(Segment::Burst(0)),
            Segment::Burst(i) => (e >= p.step_periods(i)).then_some(Segment::Rest(i)),
            Segment::Rest(i) => {
                let end = match &p.rests {
                    Rests::Replay(r) => e >= r[i],
                    // The source counts the longest rest itself: a stalled analysis can only
                    // leave the rest at its longest, never the carrier playing.
                    Rests::Adaptive => {
                        e >= p.rest_max_periods
                            || (e >= p.rest_min_periods && self.released as usize > i)
                    }
                };
                end.then(|| after_rest(i))
            }
            Segment::Fade(_) | Segment::Done => None,
        }
    }

    #[inline]
    fn next(&mut self) -> f64 {
        match self.segment {
            Segment::Done => return 0.0,
            Segment::Fade(k) => {
                let v = self.table[self.pos] * self.amplitude();
                self.pos = (self.pos + 1) % self.table.len();
                self.segment = if k + 1 >= self.fade_len {
                    Segment::Done
                } else {
                    Segment::Fade(k + 1)
                };
                return v;
            }
            _ => {}
        }
        // Every segment lasts at least one period, so at the first sample nothing ends.
        if self.pos == 0
            && let Some(s) = self.next_segment()
        {
            self.segment = s;
            self.periods = 0;
        }
        let v = self.table[self.pos] * self.amplitude();
        self.pos += 1;
        if self.pos == self.table.len() {
            self.pos = 0;
            self.periods += 1;
        }
        v
    }
}

/// Real-time signal generator. Build with [`Generator::new`] off the audio thread, then
/// call [`Generator::fill`] from the callback.
#[derive(Debug)]
pub struct Generator {
    source: Source,
    control: LevelControl,
    crest: f64,
    ramp_len: u32,
    gain: f64,
    gain_target: f64,
    step: f64,
    remaining: u32,
    clipped: u64,
}

impl Generator {
    /// Builds the generator. Allocates and designs filters; refuses invalid parameters and
    /// levels that would clip.
    pub fn new(cfg: &GeneratorConfig) -> Result<Self, GeneratorError> {
        let fs = cfg.sample_rate;
        check_rate(fs)?;
        // +∞ is a valid ceiling ("no global maximum"); NaN or −∞ is not.
        if cfg.ceiling_dbfs.is_nan() || cfg.ceiling_dbfs == f64::NEG_INFINITY {
            return Err(GeneratorError::NonFiniteLevel);
        }
        let noise = matches!(
            &cfg.signal,
            Signal::White | Signal::Pink | Signal::PeriodicPink { .. }
        );
        if !noise && !cfg.band.is_none() {
            return Err(GeneratorError::BandLimitNotApplicable);
        }
        let (source, crest) = match cfg.signal.clone() {
            Signal::White | Signal::Pink => {
                let pink = matches!(cfg.signal, Signal::Pink).then(|| PinkFilter::design(fs));
                let band = band_filters(&cfg.band, fs)?;
                let (l1, l2) = chain_norms(pink.clone(), &band);
                // Unit-RMS output y = (h ∗ u)/‖h‖₂ with |u| ≤ √3: every sample is within
                // √3·‖h‖₁/‖h‖₂, and every interpolated sample within that times the
                // interpolator's gain bound. White noise reaches about 1.75× its sample
                // peak between samples within seconds, so the sample bound alone overloads.
                let exact_crest = SQRT_3 * l1 / l2 * true_peak_gain_bound();
                (
                    Source::Noise {
                        rng: Rng::new(cfg.seed),
                        pink,
                        band,
                        norm: 1.0 / l2,
                    },
                    exact_crest.min(FILTERED_NOISE_CREST),
                )
            }
            Signal::PeriodicPink { period } => {
                let (table, crest) = periodic_pink_table(period, fs, cfg.seed, &cfg.band)?;
                (Source::Table { table, pos: 0 }, crest)
            }
            // A sine's (and a sweep's, a programme's tone bursts') true peak is its
            // amplitude: the band-limited reconstruction of a sine is the sine.
            Signal::Sine { freq_hz } => {
                check_freq(freq_hz, fs)?;
                (
                    Source::Sine {
                        phase: 0.0,
                        inc: TAU * freq_hz / fs,
                        tone: ToneControl::new(freq_hz, fs),
                    },
                    SQRT_2,
                )
            }
            Signal::Ess(ess) => (
                Source::Ess {
                    plan: EssPlan::new(&ess, fs)?,
                    pos: 0,
                },
                SQRT_2,
            ),
            Signal::Programme { programme, release } => {
                if programme.sample_rate.to_bits() != fs.to_bits() {
                    return Err(GeneratorError::InvalidSampleRate);
                }
                if (cfg.level_dbfs - programme.highest_dbfs()).abs() > 1e-9 {
                    return Err(GeneratorError::ProgrammeLevel);
                }
                (
                    Source::Programme(Box::new(ProgrammeSource::new(programme, release))),
                    SQRT_2,
                )
            }
        };
        let rms = validate_level(cfg.level_dbfs, crest, cfg.ceiling_dbfs)?;
        let control = LevelControl {
            shared: Arc::new(LevelShared {
                target_rms: AtomicU64::new(rms.to_bits()),
                muted: AtomicBool::new(false),
                crest,
                ceiling_dbfs: cfg.ceiling_dbfs,
            }),
        };
        let ramp_len = ((RAMP_SECONDS * fs).round() as u32).max(1);
        // A sweep carries its own fade-in and its inverse filter assumes the exact level
        // from the first sample; everything else fades in from silence.
        let start_gain = if matches!(source, Source::Ess { .. }) {
            rms
        } else {
            0.0
        };
        Ok(Self {
            source,
            control,
            crest,
            ramp_len,
            gain: start_gain,
            gain_target: start_gain,
            step: 0.0,
            remaining: 0,
            clipped: 0,
        })
    }

    /// Handle for level and mute changes from any thread.
    pub fn level_control(&self) -> LevelControl {
        self.control.clone()
    }

    /// Handle on a sine's frequency; `None` for every other signal.
    pub fn tone_control(&self) -> Option<ToneControl> {
        match &self.source {
            Source::Sine { tone, .. } => Some(tone.clone()),
            _ => None,
        }
    }

    /// True-peak crest factor (true peak / RMS) used for clip refusal.
    pub fn crest_factor(&self) -> f64 {
        self.crest
    }

    /// Highest level this signal can be emitted at without clipping, dBFS RMS.
    pub fn max_level_dbfs(&self) -> f64 {
        max_level_for_crest(self.crest)
    }

    /// Ramp length in samples ([`RAMP_SECONDS`] at the configured rate).
    pub fn ramp_samples(&self) -> u32 {
        self.ramp_len
    }

    /// Current output gain (FS RMS of the emitted signal before muting ramps finish).
    #[cfg(test)]
    pub(crate) fn current_gain(&self) -> f64 {
        self.gain
    }

    /// Samples saturated at full scale since construction. Non-zero only if filtered noise
    /// exceeded [`FILTERED_NOISE_CREST`] at a sample.
    pub fn clipped_samples(&self) -> u64 {
        self.clipped
    }

    /// Starts a 20 ms fade to silence (same as muting).
    pub fn fade_out(&self) {
        self.control.fade_out();
    }

    /// True when the output is exactly zero and will stay so until unmuted: muted with the
    /// ramp finished, or a sweep that has ended.
    pub fn is_silent(&self) -> bool {
        let ramp_done = self.remaining == 0 && self.gain == 0.0 && self.control.is_muted();
        ramp_done || self.is_finished()
    }

    /// Whether this plays a sweep: the only signal whose spectrum moves. Noise fills its band
    /// all the time; a tone and a dynamics programme's carrier keep their frequency.
    pub fn sweeps(&self) -> bool {
        matches!(self.source, Source::Ess { .. })
    }

    /// True once a one-shot sweep or a dynamics programme has played to its end.
    pub fn is_finished(&self) -> bool {
        match &self.source {
            Source::Ess { plan, pos } => *pos >= plan.len,
            Source::Programme(p) => p.segment == Segment::Done,
            _ => false,
        }
    }

    /// Renders the next `out.len()` samples. No allocation, no locks.
    pub fn fill(&mut self, out: &mut [f32]) {
        let target = if self.control.is_muted() {
            0.0
        } else {
            f64::from_bits(self.control.shared.target_rms.load(Ordering::Acquire))
        };
        match &mut self.source {
            Source::Programme(p) => p.released = p.release.released(),
            Source::Sine { inc, tone, .. } => *inc = tone.inc(),
            _ => {}
        }
        if target.to_bits() != self.gain_target.to_bits() {
            self.gain_target = target;
            self.remaining = self.ramp_len;
            self.step = (target - self.gain) / f64::from(self.ramp_len);
        }
        for o in out.iter_mut() {
            if self.remaining > 0 {
                self.remaining -= 1;
                self.gain = if self.remaining == 0 {
                    self.gain_target
                } else {
                    self.gain + self.step
                };
            }
            // Saturation is judged on the f32 that is emitted: at the maximum level the
            // peak sample is 1 within f64 rounding (the level's dB round trip), which
            // rounds to exactly 1.0 and is full scale, not over it.
            let v = (self.source.next() * self.gain) as f32;
            *o = if v.abs() > 1.0 {
                self.clipped += 1;
                v.signum()
            } else {
                v
            };
        }
    }
}

/// L1 and L2 norms of the impulse response of the noise chain (pink filter, then band
/// filters), run until the tail no longer contributes.
fn chain_norms(mut pink: Option<PinkFilter>, band: &[Biquad]) -> (f64, f64) {
    let mut band = band.to_vec();
    let (mut l1, mut e) = (0.0, 0.0);
    let mut x = 1.0;
    const BLOCK: usize = 4096;
    for _block in 0..10_000 {
        let (mut b1, mut be) = (0.0, 0.0);
        for _ in 0..BLOCK {
            let mut y = x;
            x = 0.0;
            if let Some(p) = &mut pink {
                y = p.process(y);
            }
            for b in &mut band {
                y = b.process(y);
            }
            b1 += y.abs();
            be += y * y;
        }
        l1 += b1;
        e += be;
        if be <= 1e-18 * e && b1 <= 1e-12 * l1 {
            break;
        }
    }
    (l1, e.sqrt())
}

/// One period of pink noise built in the frequency domain: magnitude 1/√max(f, corner)
/// times the band-limit response, uniform random phase, no DC or Nyquist. Returns the
/// period scaled to unit RMS and its exact true-peak crest factor.
fn periodic_pink_table(
    period: usize,
    fs: f64,
    seed: u64,
    band: &BandLimit,
) -> Result<(Vec<f32>, f64), GeneratorError> {
    if !period.is_power_of_two() || !(MIN_PERIOD..=MAX_PERIOD).contains(&period) {
        return Err(GeneratorError::InvalidPeriod);
    }
    // Filters applied as their steady-state response at each bin, which is exactly what a
    // periodic signal sees and keeps the period exact.
    let filters = band_filters(band, fs)?;
    let mut rng = Rng::new(seed);
    let mut planner = RealFftPlanner::<f64>::new();
    let inv = planner.plan_fft_inverse(period);
    let mut spec = inv.make_input_vec();
    let bin_hz = fs / period as f64;
    for (k, s) in spec.iter_mut().enumerate() {
        if k == 0 || k == period / 2 {
            *s = Complex::new(0.0, 0.0);
            continue;
        }
        let f = k as f64 * bin_hz;
        let mut h = Complex::from_polar(1.0 / f.max(PINK_CORNER_HZ).sqrt(), TAU * rng.unit());
        for b in &filters {
            h *= b.response(f, fs);
        }
        *s = h;
    }
    let mut x = inv.make_output_vec();
    let _ = inv.process(&mut spec, &mut x);
    let rms = (x.iter().map(|v| v * v).sum::<f64>() / period as f64).sqrt();
    let table: Vec<f32> = x.iter().map(|v| (v / rms) as f32).collect();
    // Peak of the stored (rounded) table as it repeats, so the clip check covers what is
    // emitted. The output is table × gain with gain the requested RMS, so the crest is the
    // table's own peak, not peak over the rounded table's RMS (which differs from 1 in the
    // f32 rounding and let the peak sample land over full scale at the maximum level). The
    // interpolator's taps do not reproduce a sample exactly, so the sample peak is kept
    // should it ever be the larger.
    let sample_peak = table.iter().fold(0.0f64, |m, &v| m.max(f64::from(v).abs()));
    let true_peak = f64::from(true_peak_periodic(&table));
    Ok((table, sample_peak.max(true_peak)))
}

#[cfg(test)]
mod tests;
