//! THD+N of a steady sine at any frequency: the sine fitted and subtracted
//! ([`crate::sine_fit`]), the residual's power read from its own spectrum within the band.
//!
//! # Why a fit
//! A power spectrum of a sine between bins holds the window's skirt around it: with Hann
//! the energy outside the main lobe is ≈ −31 dB of the tone at a third of a bin off
//! centre, and a sum of everything outside the lobe cannot read below that. Subtracting a
//! least-squares fit of the sine leaves no dominant tone, so the residual's leakage no
//! longer matters and its spectrum gives its power per bin (Parseval, the N·S₂ scale of
//! [`crate::harmonics`]). That spectrum gives the band limit (a slice of bins) and a mic
//! curve (a gain per bin; the fundamental takes the curve's value at its frequency).
//!
//! # Evidence
//! A figure is shown only when successive fits agree that the sine is steady
//! ([`ThdnUnreadable`]): the second of two fits is compared with the first's prediction
//! f₁ + ρ₁·Δt, within the larger of their statistical spread and the move the measured
//! residual itself allows; their amplitudes within their spread; the frequency's rate of
//! change between them within [`CHIRP_MAX`] beyond their spread; the frequency within
//! [`START_PPM`] of the nominal. Every one of these bounds also admits the bias the
//! residual's tones can leave in each fit ([`SineFit::leakage`]), which matters only where
//! few cycles fill the block. Each fit that passes joins a duration-weighted power
//! average of three scalars (band residual, fundamental, residual beside the sine), so
//! nothing per bin is kept between fits.

use std::f64::consts::TAU;
use std::fmt;

use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

use crate::power_average::PowerAverager;
use crate::sine_fit::{
    self, CHIRP_MAX, FitError, FitStart, MIN_CYCLES, START_PPM, SineFit, cold_start,
};
use crate::spectrum::Averaging;
use crate::window::{Window, WindowGains};
use num_complex::Complex64;

#[cfg(test)]
pub(crate) mod tests;

/// Lower edge of the THD and THD+N band, Hz.
pub const BAND_LO_HZ: f64 = 20.0;

/// Upper edge of the band, Hz, where fs/2 allows it.
pub const BAND_HI_HZ: f64 = 20_000.0;

/// Residual within this many bins of the sine is counted as lying beside it (phase noise,
/// modulation, a level ramp), not as harmonics or broadband noise.
pub const CLOSE_IN_BINS: f64 = 4.0;

/// A sine within this many bins of fs/2 has its own image too near for a fit.
const NYQUIST_GUARD_BINS: f64 = 2.0;

/// Relative arithmetic allowance of a frequency comparison: what the fit's f64 phase
/// leaves at the arithmetic floor.
const FREQ_ARITHMETIC: f64 = 1e-11;

/// A move of the frequency between fits is refused by the comparison with the prediction
/// only when it would leave more than this many times the residual measured, had it
/// happened inside one block ((2π δf T)²/12 of the tone). A source's own wander makes such
/// moves: random-walk frequency noise, whose slow part the chirp fits out of each block,
/// moves between fits by a median of ~20 and a 99th percentile of ~500 times what the
/// block's residual shows (300 fits of a 1 kHz sine at 96 kHz / 65 536). The allowance
/// grows with the residual: √(12·1000·r)/(2πT) is 8·10⁻⁵ Hz at −110 dBc but 0.03 Hz at
/// −60 dBc and 0.1 Hz at about −78 dBc (T = 0.68 s). Above that a retune of 0.1 Hz passes
/// this comparison, and the rate between fits ([`CHIRP_MAX`]) is what refuses it.
const MOVE_RESIDUAL_FACTOR: f64 = 1000.0;

/// Fits skipped after one that did not converge. A block the fit cannot settle on (a tone
/// beside the sine stronger than it) takes the iteration limit, 32 passes against a warm
/// fit's 3–5, and the next block most likely holds the same: skipping five keeps such an
/// input within about 1.6 times a steady sine's cost, and tries again within 2 s.
const BACKOFF_FITS: usize = 5;

/// Amplitudes of successive fits may differ by this much beyond their spread, dB.
const LEVEL_MARGIN_DB: f64 = 0.01;

/// The band a THD or THD+N reading covers at `fs`: [`BAND_LO_HZ`] to the lower of
/// [`BAND_HI_HZ`] and fs/2.
pub fn band(fs: f64) -> (f64, f64) {
    (BAND_LO_HZ, BAND_HI_HZ.min(0.5 * fs))
}

/// The bins of an `n`-point transform at `fs` a THD or THD+N reading sums: those whose
/// centre lies in [`band`]. Both readings take this one rule, so a harmonic whose lobe
/// straddles a band edge (the 2nd of 10 kHz on 20 kHz) counts in each by the same share,
/// and the harmonics never add up to more than the residual holding them.
pub fn band_bins(fs: f64, n: usize) -> std::ops::RangeInclusive<usize> {
    let df = fs / n as f64;
    let (lo, hi) = band(fs);
    (lo / df).ceil() as usize..=(hi / df).floor() as usize
}

/// Why a fitted sine is not steady.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsteady {
    /// Successive fits' frequencies differ by more than the evidence allows.
    FrequencyMoving,
    /// Successive fits' amplitudes differ by more than their spread.
    LevelMoving,
    /// The frequency changes faster than any clock drifts ([`CHIRP_MAX`]).
    Sweeping,
}

/// Why there is no THD+N figure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThdnUnreadable {
    /// A sine was fitted at `f_fit` Hz, but it is not steady.
    NotSteady { f_fit: f64, why: Unsteady },
    /// A steady sine at `f_fit` Hz, further than [`START_PPM`] from the nominal: not the
    /// generator's.
    OffNominal { f_fit: f64 },
    /// No fit has counted since the tone changed (or the input restarted).
    Settling,
    /// No sine near the nominal frequency.
    NoSine,
    /// Fewer than [`MIN_CYCLES`] cycles of the sine in a block.
    TooFewCycles,
    /// The nominal frequency is outside the band, or too near fs/2.
    OutOfBand,
}

impl fmt::Display for ThdnUnreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThdnUnreadable::NotSteady { f_fit, why } => write!(f, "sine at {f_fit} Hz {why:?}"),
            ThdnUnreadable::OffNominal { f_fit } => write!(f, "sine at {f_fit} Hz off nominal"),
            ThdnUnreadable::Settling => f.write_str("settling"),
            ThdnUnreadable::NoSine => f.write_str("no sine"),
            ThdnUnreadable::TooFewCycles => f.write_str("too few cycles"),
            ThdnUnreadable::OutOfBand => f.write_str("out of band"),
        }
    }
}

/// A THD+N reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thdn {
    /// Residual power in the band / fundamental power, averaged.
    pub ratio: f64,
    /// The latest fit's frequency, Hz.
    pub f_fit: f64,
    /// Its standard deviation, Hz.
    pub f_fit_sigma: f64,
    /// An estimate of how far the residual's tones biased it, Hz
    /// ([`crate::sine_fit::SineFit::leakage`]): a bound for harmonics, an estimate for
    /// other lines such as hum near the sine; the white-noise σ covers neither.
    pub f_fit_leak: f64,
    /// Fits read so far by this analyzer: a new value tells a new fit from the same one
    /// read again.
    pub fits: u64,
    /// Share of the band residual within [`CLOSE_IN_BINS`] of the sine, averaged.
    pub close_in: f64,
    /// Fundamental power (mean square, the gain at its frequency applied), averaged.
    pub fundamental: f64,
}

/// The analyzer's configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThdnConfig {
    /// Sample rate, Hz.
    pub fs: f64,
    /// Block (FFT) length N.
    pub n: usize,
    /// Samples between the frames handed to [`ThdnAnalyzer::frame`].
    pub hop: usize,
    /// A fit every `every` frames.
    pub every: usize,
    /// The spectrum's averaging, applied to fits: a FIFO of F frames holds
    /// max(1, ⌈F / every⌉) fits, each weighted by its duration; an exponential keeps its
    /// time constant.
    pub averaging: Averaging,
}

/// Invalid configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InvalidConfig;

impl fmt::Display for InvalidConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid THD+N configuration")
    }
}

impl std::error::Error for InvalidConfig {}

/// A fit kept for the next one to be compared with.
#[derive(Debug, Clone, Copy)]
struct Fitted {
    fit: SineFit,
    /// Mean square of the block less the fit.
    residual: f64,
}

/// What the latest fitted frame said.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Verdict {
    Read {
        f_fit: f64,
        f_fit_sigma: f64,
        f_fit_leak: f64,
    },
    Unreadable(ThdnUnreadable),
}

/// Reads THD+N of the generator's sine from frames of a spectrum (module documentation).
/// Every buffer is allocated at construction.
pub struct ThdnAnalyzer {
    cfg: ThdnConfig,
    fft: Arc<dyn RealToComplex<f64>>,
    window: Vec<f64>,
    /// 1 / (N·S₂) of the Hann window: folded power to mean square.
    scale: f64,
    block: Vec<f64>,
    fft_in: Vec<f64>,
    fft_out: Vec<Complex64>,
    fft_scratch: Vec<Complex64>,
    /// Folded power of the block or residual through the Hann window.
    power: Vec<f64>,
    median: Vec<f64>,
    /// Power factor per bin (a mic curve), 1 without one.
    gain: Vec<f64>,
    /// Band residual, fundamental, close-in residual.
    avg: PowerAverager,
    nominal: Option<f64>,
    /// Samples that must pass since the tone changed before a frame is fitted.
    wait: u64,
    frames_since: u64,
    until_fit: usize,
    previous: Option<Fitted>,
    warm: Option<FitStart>,
    verdict: Verdict,
    /// Fits read so far.
    fits: u64,
}

impl fmt::Debug for ThdnAnalyzer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThdnAnalyzer")
            .field("cfg", &self.cfg)
            .field("nominal", &self.nominal)
            .field("verdict", &self.verdict)
            .finish_non_exhaustive()
    }
}

impl ThdnAnalyzer {
    /// An analyzer for frames of `cfg.n` samples, with no tone yet.
    pub fn new(cfg: ThdnConfig) -> Result<Self, InvalidConfig> {
        if cfg.n < 16 || cfg.hop == 0 || cfg.every == 0 || !(cfg.fs.is_finite() && cfg.fs > 0.0) {
            return Err(InvalidConfig);
        }
        let averaging = match cfg.averaging {
            Averaging::Fifo { frames } => Averaging::Fifo {
                frames: frames.div_ceil(cfg.every).max(1),
            },
            a => a,
        };
        let avg = PowerAverager::new(averaging, 3).map_err(|_| InvalidConfig)?;
        let n = cfg.n;
        let bins = n / 2 + 1;
        let window = Window::Hann.coefficients(n);
        let gains = WindowGains::of(&window);
        let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
        let fft_in = fft.make_input_vec();
        let fft_out = fft.make_output_vec();
        let fft_scratch = fft.make_scratch_vec();
        Ok(Self {
            scale: 1.0 / (n as f64 * gains.sum_sq),
            window,
            fft,
            block: vec![0.0; n],
            fft_in,
            fft_out,
            fft_scratch,
            power: vec![0.0; bins],
            median: Vec::with_capacity(bins),
            gain: vec![1.0; bins],
            avg,
            nominal: None,
            wait: 0,
            frames_since: 0,
            until_fit: 0,
            previous: None,
            warm: None,
            verdict: Verdict::Unreadable(ThdnUnreadable::Settling),
            fits: 0,
            cfg,
        })
    }

    /// The configuration.
    pub fn config(&self) -> &ThdnConfig {
        &self.cfg
    }

    /// Sets the power factor `gain(f)` applied at each bin's frequency (a mic curve's
    /// correction); the fundamental takes it at its own frequency. Constant factors cancel
    /// in the ratio.
    pub fn set_gain(&mut self, gain: impl Fn(f64) -> f64) {
        let df = self.cfg.fs / self.cfg.n as f64;
        for (k, g) in self.gain.iter_mut().enumerate() {
            *g = gain(k as f64 * df);
        }
    }

    /// The sine the generator fires now at `nominal` Hz (`None`: none), and the round-trip
    /// latency in samples after which it reaches the input. Everything averaged is
    /// forgotten, and the reading is *settling* until a block holding only the new tone
    /// has been fitted and a second fit has agreed with it.
    pub fn set_tone(&mut self, nominal: Option<f64>, latency: u64) {
        self.nominal = nominal;
        self.restart(latency);
        if let Some(f) = nominal {
            let (fs, n) = (self.cfg.fs, self.cfg.n as f64);
            let df = fs / n;
            let (lo, hi) = band(fs);
            if !(f.is_finite() && f > 0.0) || f * n / fs < MIN_CYCLES {
                self.verdict = Verdict::Unreadable(ThdnUnreadable::TooFewCycles);
            } else if f < lo || f > hi || f > 0.5 * fs - NYQUIST_GUARD_BINS * df {
                self.verdict = Verdict::Unreadable(ThdnUnreadable::OutOfBand);
            }
        }
    }

    /// The input restarted (a gap, a discontinuity): the blocks holding it are not fitted,
    /// and the average starts again.
    pub fn restart_input(&mut self) {
        if matches!(
            self.verdict,
            Verdict::Unreadable(ThdnUnreadable::TooFewCycles)
        ) || matches!(self.verdict, Verdict::Unreadable(ThdnUnreadable::OutOfBand))
        {
            return;
        }
        self.restart(0);
    }

    fn restart(&mut self, latency: u64) {
        self.wait = self.cfg.n as u64 + latency;
        self.frames_since = 0;
        self.until_fit = 0;
        self.previous = None;
        self.warm = None;
        self.avg.reset();
        self.verdict = Verdict::Unreadable(ThdnUnreadable::Settling);
    }

    /// The reading; `None` without a tone.
    pub fn reading(&self) -> Option<Result<Thdn, ThdnUnreadable>> {
        self.nominal?;
        Some(match self.verdict {
            Verdict::Unreadable(u) => Err(u),
            Verdict::Read {
                f_fit,
                f_fit_sigma,
                f_fit_leak,
            } => match self.avg.average() {
                Some(&[band, fundamental, close]) if fundamental > 0.0 => Ok(Thdn {
                    ratio: band / fundamental,
                    f_fit,
                    f_fit_sigma,
                    f_fit_leak,
                    fits: self.fits,
                    close_in: if band > 0.0 { close / band } else { 0.0 },
                    fundamental,
                }),
                _ => Err(ThdnUnreadable::Settling),
            },
        })
    }

    /// A frame of the spectrum: its N samples as the ring's two halves in time order
    /// ([`crate::spectrum::SpectrumAnalyzer::push_with`]). Every `every`-th frame once the
    /// tone has settled is fitted. No allocation.
    pub fn frame(&mut self, (older, newer): (&[f64], &[f64])) {
        let Some(nominal) = self.nominal else {
            return;
        };
        if matches!(
            self.verdict,
            Verdict::Unreadable(ThdnUnreadable::TooFewCycles | ThdnUnreadable::OutOfBand)
        ) {
            return;
        }
        if older.len() + newer.len() != self.cfg.n {
            return;
        }
        self.frames_since += 1;
        // The first frame after the change ends up to a hop after it: counting one hop
        // less than the frames seen never overstates the time passed.
        if (self.frames_since - 1) * (self.cfg.hop as u64) < self.wait {
            return;
        }
        if self.until_fit > 0 {
            self.until_fit -= 1;
            return;
        }
        self.until_fit = self.cfg.every - 1;
        self.block[..older.len()].copy_from_slice(older);
        self.block[older.len()..].copy_from_slice(newer);
        self.fit_block(nominal);
    }

    /// Folded Hann power of `fft_in` (already holding the samples) into `power`.
    fn spectrum_of_input(&mut self) {
        for (x, w) in self.fft_in.iter_mut().zip(&self.window) {
            *x *= w;
        }
        // realfft only fails on wrong buffer lengths, which are fixed at construction.
        if self
            .fft
            .process_with_scratch(&mut self.fft_in, &mut self.fft_out, &mut self.fft_scratch)
            .is_err()
        {
            unreachable!("FFT buffers are sized by the planner");
        }
        let last = self.power.len() - 1;
        for (k, (p, x)) in self.power.iter_mut().zip(&self.fft_out).enumerate() {
            let fold = if k == 0 || (k == last && self.cfg.n.is_multiple_of(2)) {
                1.0
            } else {
                2.0
            };
            *p = fold * x.norm_sqr();
        }
    }

    fn cold(&mut self, nominal: f64) -> Option<FitStart> {
        self.fft_in.copy_from_slice(&self.block);
        self.spectrum_of_input();
        cold_start(
            &self.power,
            self.cfg.n,
            self.cfg.fs,
            nominal,
            &mut self.median,
        )
    }

    fn fail(&mut self, u: ThdnUnreadable) {
        self.verdict = Verdict::Unreadable(u);
        self.warm = None;
        self.avg.reset();
    }

    fn fit_block(&mut self, nominal: f64) {
        let fs = self.cfg.fs;
        let mut fitted = None;
        if let Some(start) = self.warm {
            fitted = sine_fit::fit(&self.block, fs, start).ok();
        }
        let fit = match fitted {
            Some(fit) => fit,
            None => {
                let Some(start) = self.cold(nominal) else {
                    self.previous = None;
                    return self.fail(ThdnUnreadable::NoSine);
                };
                match sine_fit::fit(&self.block, fs, start) {
                    Ok(fit) => fit,
                    Err(e) => {
                        self.previous = None;
                        if e == FitError::NotConverged {
                            self.until_fit += BACKOFF_FITS * self.cfg.every;
                            // A peak stood where the sine should be, but the block holds no
                            // one steady sine there: it moves, or another tone beside it
                            // pulls the fit.
                            return self.fail(ThdnUnreadable::NotSteady {
                                f_fit: start.f,
                                why: Unsteady::FrequencyMoving,
                            });
                        }
                        return self.fail(ThdnUnreadable::NoSine);
                    }
                }
            }
        };
        let residual = fit.subtract_into(&self.block, &mut self.fft_in);
        self.spectrum_of_input();
        let here = Fitted { fit, residual };
        let previous = self.previous.replace(here);
        let f_fit = fit.f;

        let Some(previous) = previous else {
            // One fit alone cannot show the sine steady.
            return self.fail(ThdnUnreadable::Settling);
        };
        let dt = (self.cfg.every * self.cfg.hop) as f64 / fs;
        // A step or a level change inside a block also bends the fit's chirp, so the
        // comparison with the previous fit names it first.
        if let Some(why) = unsteady(&previous, &here, dt) {
            return self.fail(ThdnUnreadable::NotSteady { f_fit, why });
        }
        // The rate is taken between fits rather than from one fit's chirp: a short block
        // states its chirp poorly, and a harmonic's leakage into the chirp's column (of
        // order its level over 2π·cycles) can exceed a clock's whole drift there.
        let rate = (fit.f - previous.fit.f).abs() / dt;
        let leak = fit.leakage(residual);
        let spread = (3.0
            * (fit.sigma_f(residual).powi(2) + previous.fit.sigma_f(previous.residual).powi(2))
                .sqrt()
            + leak.f
            + previous.fit.leakage(previous.residual).f)
            / dt;
        if rate > CHIRP_MAX * fit.f + spread {
            return self.fail(ThdnUnreadable::NotSteady {
                f_fit,
                why: Unsteady::Sweeping,
            });
        }
        if (f_fit - nominal).abs() > START_PPM * nominal + leak.f {
            return self.fail(ThdnUnreadable::OffNominal { f_fit });
        }

        // Band residual and the part beside the sine, the gain applied per bin.
        let df = fs / self.cfg.n as f64;
        let bins = band_bins(fs, self.cfg.n);
        let (first, last) = (*bins.start(), (*bins.end()).min(self.power.len() - 1));
        let c = f_fit / df;
        let (mut band_power, mut close) = (0.0, 0.0);
        for k in first..=last {
            let p = self.power[k] * self.gain[k];
            band_power += p;
            if (k as f64 - c).abs() <= CLOSE_IN_BINS {
                close += p;
            }
        }
        let at = (c.round() as usize).min(self.gain.len() - 1);
        let fundamental = fit.power() * self.gain[at];
        self.avg.push(
            &[band_power * self.scale, fundamental, close * self.scale],
            dt,
        );
        self.verdict = Verdict::Read {
            f_fit,
            f_fit_sigma: fit.sigma_f(residual),
            f_fit_leak: leak.f,
        };
        self.fits += 1;
        self.warm = Some(FitStart {
            f: fit.f + fit.rho * dt,
            rho: fit.rho,
        });
    }
}

/// Why `here` is not the same steady sine as `previous`, fitted `dt` seconds before it;
/// `None` when it is (module documentation, *Evidence*).
fn unsteady(previous: &Fitted, here: &Fitted, dt: f64) -> Option<Unsteady> {
    let (p, h) = (&previous.fit, &here.fit);
    let predicted = p.f + p.rho * dt;
    let statistical = 3.0
        * (p.sigma_f(previous.residual).powi(2)
            + h.sigma_f(here.residual).powi(2)
            + (p.sigma_rho(previous.residual) * dt).powi(2))
        .sqrt();
    // A step δf inside a block leaves (2π δf T)²/12 of the tone as residual; a move that
    // would leave far more than the residual measured is not the source's own wander.
    let r = if h.power() > 0.0 {
        here.residual / h.power()
    } else {
        f64::INFINITY
    };
    let physical = (12.0 * MOVE_RESIDUAL_FACTOR * r).sqrt() / (TAU * h.duration_s());
    // Each fit's frequency, and the prediction through the earlier one's chirp, may be
    // pulled by the harmonics' leakage, differently in each block.
    let (lp, lh) = (p.leakage(previous.residual), h.leakage(here.residual));
    let leakage = lp.f + lp.rho * dt + lh.f;
    let bound = statistical.max(physical) + leakage + FREQ_ARITHMETIC * h.f;
    if (h.f - predicted).abs() > bound {
        return Some(Unsteady::FrequencyMoving);
    }
    let level = 3.0 * std::f64::consts::SQRT_2 * h.sigma_amplitude(here.residual)
        + lp.amplitude
        + lh.amplitude
        + h.amplitude * (10f64.powf(LEVEL_MARGIN_DB / 20.0) - 1.0);
    if (h.amplitude - p.amplitude).abs() > level {
        return Some(Unsteady::LevelMoving);
    }
    None
}
