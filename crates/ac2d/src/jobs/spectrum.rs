//! Narrowband spectrum job: tone level or power spectral density per FFT bin
//! ([`SpecLevel`]) and input meters. A calibrated input reads dB SPL (dB SPL/Hz); its mic
//! curve, when on, is subtracted per bin. Display smoothing, when set, power-averages the
//! bins over a fractional-octave kernel: of a density, the density. The generator's sine
//! and its resolved harmonics are kept out of it and, in tone level, drawn at the level
//! their reading gives them (`spectrum_tones.rs`).
//!
//! The live `spec` frame gathers the bins into display columns ([`GridDef::LogBins`]), so a
//! 65 536-point spectrum is under a thousand columns on the wire. A tone-level column is
//! the highest level among its bins, so a single-bin tone keeps its level; a density column
//! is the mean of its bins, so a noise reads its density however many bins the column
//! spans. A capture takes every bin, unsmoothed, on the FFT's own grid.
//!
//! A multi-resolution spectrum ([`SpecResolution::Multi`], `ac2_core::multires`) has
//! log-spaced columns on the live frame and in a capture alike, each the tone level or the
//! density its bands give; the frame names the bands, how old each one's newest spectrum is
//! and where the columns are finer than the band behind them resolves.

use ac2_core::grid::LogGrid;
use ac2_core::harmonics::{harmonic_lobe, is_on_bin, read_harmonics};
use ac2_core::multires::{MultiResAnalyzer, MultiResConfig, MultiResLadder};
use ac2_core::noise;
use ac2_core::smoothing::{LinearSmoother, Smoother, SmoothingMode, TfColumns};
use ac2_core::spectrum::{
    Averaging, PowerSpectrum, SpectrumAnalyzer, SpectrumConfig, column_max, column_mean,
};
use ac2_core::thdn::band;
use ac2_proto::frame::{
    FrameData, NOISE_DB_MIN, NoTone, NoiseReading, ProtectionFlags, SpecBand, SpecBands, SpecFrame,
    SpecHarmonics, SpecMeta, SpecNoise,
};
use ac2_proto::grid::{BinColumns, GridDef, GridId};
use ac2_proto::model::{
    FreqRange, LevelScale, Resolution, SmoothingFraction, SpecLevel, SpecResolution,
    SpectrumConfig as WireConfig, Unresolved,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{Hz, MeasId, Rev, Seconds};
use num_complex::Complex64;

use super::{
    Analysis, Emitter, Flush, JobCmd, LevelsMeter, Pace, SineTone, SmoothingChange, StampArgs,
    channel_f64,
};
use crate::calstore::InputCal;
use crate::conv;
use crate::fanout::Block;

/// Display columns per octave above the single-bin columns. The default 20 Hz – 20 kHz view
/// spans 10 octaves over roughly 1000–2000 pixels: 96 columns per octave is one every one
/// or two pixels, so the drawn line is the one every bin would give (the plot keeps the
/// highest point per pixel either way). Zoomed in further, or for an exact bin, a capture
/// has every bin.
pub(crate) const DISPLAY_PPO: u32 = 96;

/// Highest harmonic read of the generator's sine. The reading is listed as text, a row per
/// harmonic: nine rows are what a plate over the plot can hold. A THD figure is a sum up to
/// a stated order, so the order is fixed rather than following the FFT length; the wire
/// documents it.
pub(crate) const HARMONIC_MAX_ORDER: u32 = 10;

/// What a spectrum is told it reads as the generator's sine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ToneFeed {
    /// This sine: its harmonics and THD+N are read.
    Sine(SineTone),
    /// No sine fires that the spectrum could read: its level over the band is read.
    Quiet,
    /// Several sines fire and none is the spectrum's to read: neither is read.
    Several,
}

pub(crate) struct Spectrum {
    meas: MeasId,
    cfg: WireConfig,
    idx: usize,
    engine: Engine,
    grid_id: GridId,
    capture_grid_id: GridId,
    cal: InputCal,
    /// Advances whenever there is something new to show: a spectrum, or a setting.
    generation: u64,
    /// When a `spec` frame goes out: on something new, and repeated while nothing changes
    /// (a long hop) well inside the second after which a client calls it stale.
    pace: Pace,
    config_rev: Rev,
    applied_at: Option<u64>,
    levels: LevelsMeter,
    buf: Vec<f64>,
    end: Option<u64>,
    wall: u64,
    /// End (exclusive) and wall clock of the newest analysed frame. A new result is
    /// stamped here rather than at the newest block: audio is handed on in batches whose
    /// period beats against the hop, so the newest block lands anywhere up to a hand-off
    /// after the frame, and a stamp there would make evenly spaced spectra look unevenly
    /// spaced in time to whatever places them by it (a spectrograph, a display glide).
    result: Option<(u64, u64)>,
    /// `result` has not gone out in a frame yet.
    fresh: bool,
    /// Samples a frame advances by ([`WireConfig::frame_hop`]): a result counts once the
    /// audio pushed reaches a multiple of it and a spectrum ends exactly there, so frames
    /// carry evenly spaced audio. `None`: every new spectrum is a result.
    frame_hop: Option<u64>,
    /// Samples pushed into the analysis since it started, from a multiple of `frame_hop`
    /// in device samples.
    pushed: u64,
    /// The sine the generator is firing: its harmonics and THD+N are read from every
    /// frame.
    sine: Option<Sine>,
    /// Why no sine is read although sines fire; told in every live frame.
    no_tone: Option<NoTone>,
    /// The folded powers with the mic curve applied, for the harmonics to be read from the
    /// spectrum the frame shows.
    corrected: Vec<f64>,
    /// Where a fit that reads the sine off the frequency played is reported: the bin lock
    /// in control holds it.
    to_control: Option<std::sync::mpsc::Sender<crate::control::ControlMsg>>,
}

/// The analysis behind a spectrum.
enum Engine {
    Fixed(Box<Fixed>),
    Multi(Box<Multi>),
}

/// One FFT on linear bins.
struct Fixed {
    analyzer: SpectrumAnalyzer,
    /// First bin of each display column, then the bin count.
    first_bin: Vec<u32>,
    /// Lower edge of each display column, then the last one's upper edge, Hz.
    edges: Vec<f64>,
    /// Per bin: folded power → tone power or density in the frame's scale (window gain or
    /// noise bandwidth, sensitivity and mic-curve correction as one factor).
    gain: Vec<f64>,
    /// Display smoothing kernel for `cfg.smoothing`, built for the spectrum's bin count.
    smoother: Option<LinearSmoother>,
    /// Tone power or density per bin.
    power: Vec<f64>,
    /// Smoothed `power` (smoothing on).
    smoothed: Vec<f64>,
    /// Per bin: smoothed (not in a tone's lobe).
    keep: Vec<bool>,
}

/// The multi-resolution bands on log columns.
struct Multi {
    analyzer: MultiResAnalyzer,
    grid: LogGrid,
    resolution: Resolution,
    /// Display smoothing on the columns (power, the kernel stored traces are smoothed with).
    smoother: Option<Smoother>,
    /// Tone power or density per column.
    power: Vec<f64>,
    /// Where the columns are finer than the band behind them resolves.
    unresolved: Vec<FreqRange>,
}

impl Engine {
    /// Pushes samples, each frame of the FFT harmonics are read from on to the sine's
    /// fitter; whether a spectrum was formed.
    fn push(&mut self, x: &[f64], sine: &mut Option<Sine>) -> bool {
        let mut frame = |ring: (&[f64], &[f64])| {
            if let Some(s) = sine.as_mut() {
                s.frame(ring);
            }
        };
        match self {
            Engine::Fixed(e) => e.analyzer.push_with(x, &mut frame) > 0,
            Engine::Multi(e) => e.analyzer.push_with(x, &mut frame) != 0,
        }
    }

    /// The FFT the generator's sine is read from: the one FFT, or a multi-resolution
    /// spectrum's longest (its finest bins; the columns blend bands and hold no lobe).
    fn finest(&self) -> &SpectrumAnalyzer {
        match self {
            Engine::Fixed(e) => &e.analyzer,
            Engine::Multi(e) => e.analyzer.longest(),
        }
    }

    /// Samples pushed after the end of the newest spectrum; `None` before the first.
    fn samples_since_newest(&self) -> Option<u64> {
        match self {
            Engine::Fixed(e) => e.analyzer.samples_since_frame(),
            Engine::Multi(e) => e.analyzer.samples_since_newest(),
        }
    }
}

impl Multi {
    fn set_smoothing(&mut self, f: Option<SmoothingFraction>) {
        self.smoother = f.map(|f| Smoother::new(self.grid, conv::smoothing_fraction(f)));
    }

    /// `power` power-smoothed on the columns; gaps stay gaps, and a column `keep` leaves
    /// out passes through as it is.
    fn smoothed(&self, sm: &Smoother, keep: &[bool]) -> Vec<f64> {
        let h: Vec<Complex64> = self
            .power
            .iter()
            .map(|p| Complex64::new(p.sqrt(), 0.0))
            .collect();
        let valid: Vec<bool> = self
            .power
            .iter()
            .zip(keep)
            .map(|(p, k)| *k && p.is_finite() && *p > 0.0)
            .collect();
        let coherence = vec![0.0; h.len()];
        let out = sm.smooth(
            TfColumns {
                h: &h,
                coherence: &coherence,
                valid: &valid,
            },
            SmoothingMode::Magnitude,
        );
        out.h
            .iter()
            .zip(&out.valid)
            .zip(keep.iter().zip(&self.power))
            .map(|((z, ok), (k, p))| match (*ok, *k) {
                (true, _) => z.norm_sqr(),
                (false, false) => *p,
                (false, true) => f64::NAN,
            })
            .collect()
    }
}

/// The multi-resolution bands at `fs` on a device delivering `period` samples at a time
/// (each framed at the spectrum's display hop for its length).
pub(crate) fn ladder(fs: u32, period: u32) -> Result<MultiResLadder, String> {
    MultiResLadder::new(f64::from(fs), |n| {
        WireConfig::display_hop(u32::try_from(n).unwrap_or(u32::MAX), fs, period) as usize
    })
    .map_err(|e| e.to_string())
}

/// The frame grid of hops `hops` at `fs` and `period`: [`WireConfig::frame_hop`] when every
/// hop divides it or is a multiple of it, so every spectrum ends on the grid or between
/// two of its points; `None` otherwise (a device period without a divisor in range).
fn frame_grid(fs: u32, period: u32, hops: impl IntoIterator<Item = usize>) -> Option<u64> {
    let f = u64::from(WireConfig::frame_hop(fs, period));
    hops.into_iter()
        .map(|h| h as u64)
        .all(|h| h > 0 && (h.is_multiple_of(f) || f.is_multiple_of(h)))
        .then_some(f)
}

fn multi_grid(grid: Resolution, fs: u32) -> GridDef {
    let g = MultiResLadder::grid(f64::from(fs), grid.ppo());
    GridDef::Log {
        ppo: g.ppo,
        k_min: g.k_min,
        k_max: g.k_max,
    }
}

/// The live (display) grid of a spectrum at `fs`.
pub(crate) fn grid(cfg: &WireConfig, fs: u32) -> GridDef {
    match cfg.resolution {
        SpecResolution::Fixed { fft_len } => GridDef::LogBins {
            fs: Hz(f64::from(fs)),
            n: fft_len,
            ppo: DISPLAY_PPO,
        },
        SpecResolution::Multi { grid } => multi_grid(grid, fs),
    }
}

/// The grid of a spectrum's capture: every FFT bin; a multi-resolution spectrum's columns.
pub(crate) fn capture_grid(cfg: &WireConfig, fs: u32) -> GridDef {
    match cfg.resolution {
        SpecResolution::Fixed { fft_len } => GridDef::Linear {
            fs: Hz(f64::from(fs)),
            n: fft_len,
        },
        SpecResolution::Multi { grid } => multi_grid(grid, fs),
    }
}

impl Spectrum {
    pub(crate) fn new(
        meas: MeasId,
        cfg: WireConfig,
        sample_rate: u32,
        period: u32,
        idx: usize,
        cal: InputCal,
        config_rev: Rev,
    ) -> Result<Self, String> {
        let fs = f64::from(sample_rate);
        let window = conv::window(cfg.window);
        let averaging = conv::spec_averaging(cfg.averaging).ok_or("invalid averaging")?;
        let engine = match cfg.resolution {
            SpecResolution::Fixed { fft_len } => {
                let analyzer = SpectrumAnalyzer::new(SpectrumConfig {
                    fs,
                    n: fft_len as usize,
                    hop: WireConfig::display_hop(fft_len, sample_rate, period) as usize,
                    window,
                    averaging,
                    peak_hold: None,
                })
                .map_err(|e| e.to_string())?;
                let bins = analyzer.bins();
                let smoother = cfg
                    .smoothing
                    .map(|f| LinearSmoother::new(bins, conv::smoothing_fraction(f)));
                let columns = BinColumns::new(fs, fft_len, DISPLAY_PPO);
                Engine::Fixed(Box::new(Fixed {
                    first_bin: columns.first_bin,
                    edges: columns.edges,
                    analyzer,
                    gain: Vec::new(),
                    smoother,
                    power: vec![0.0; bins],
                    smoothed: Vec::new(),
                    keep: Vec::new(),
                }))
            }
            SpecResolution::Multi { grid: resolution } => {
                let ladder = ladder(sample_rate, period)?;
                let grid = MultiResLadder::grid(fs, resolution.ppo());
                let unresolved = ladder
                    .unresolved_ranges(&grid)
                    .into_iter()
                    .map(|(lo, hi)| FreqRange {
                        lo_hz: Hz(lo),
                        hi_hz: Hz(hi),
                    })
                    .collect();
                let analyzer = MultiResAnalyzer::new(
                    ladder,
                    MultiResConfig {
                        window,
                        averaging,
                        grid,
                        level: conv::spec_level(cfg.level),
                    },
                )
                .map_err(|e| e.to_string())?;
                let mut m = Multi {
                    power: vec![0.0; analyzer.columns()],
                    analyzer,
                    grid,
                    resolution,
                    smoother: None,
                    unresolved,
                };
                m.set_smoothing(cfg.smoothing);
                Engine::Multi(Box::new(m))
            }
        };
        let hops: Vec<usize> = match &engine {
            Engine::Fixed(e) => vec![e.analyzer.config().hop],
            Engine::Multi(e) => e.analyzer.ladder().bands.iter().map(|b| b.hop).collect(),
        };
        Ok(Self {
            frame_hop: frame_grid(sample_rate, period, hops),
            pushed: 0,
            grid_id: grid(&cfg, sample_rate).id(),
            capture_grid_id: capture_grid(&cfg, sample_rate).id(),
            levels: LevelsMeter::new(vec![idx], vec![cfg.input], sample_rate),
            meas,
            cfg,
            idx,
            engine,
            generation: 0,
            pace: Pace::new(std::time::Duration::ZERO),
            cal: InputCal::none(),
            config_rev,
            applied_at: None,
            buf: Vec::new(),
            end: None,
            wall: 0,
            result: None,
            fresh: false,
            sine: None,
            no_tone: None,
            corrected: Vec::new(),
            to_control: None,
        }
        .with_cal(cal))
    }

    /// Reports a fit off the frequency played to control ([`Sine::off_played`]).
    pub(crate) fn report_to(&mut self, to: std::sync::mpsc::Sender<crate::control::ControlMsg>) {
        self.to_control = Some(to);
    }

    fn with_cal(mut self, cal: InputCal) -> Self {
        self.set_cal(cal);
        self
    }

    fn set_cal(&mut self, cal: InputCal) {
        let off = cal.sensitivity.unwrap_or(0.0);
        let gain_at = |f: f64| {
            let c = cal.correction.as_ref().map_or(0.0, |c| c.db(f));
            10f64.powf((off - c) / 10.0)
        };
        match &mut self.engine {
            Engine::Fixed(e) => {
                let df = e.analyzer.config().fs / e.analyzer.config().n as f64;
                let scale = e.analyzer.power_factor(conv::spec_level(self.cfg.level));
                e.gain = (0..e.analyzer.bins())
                    .map(|k| scale * gain_at(k as f64 * df))
                    .collect();
            }
            Engine::Multi(e) => e.analyzer.set_gain(gain_at),
        }
        if let Some(s) = &mut self.sine {
            s.set_cal(&cal);
        }
        self.cal = cal;
        self.generation += 1;
    }

    /// The sine the spectrum reads, or why none. The spectrum's average still holds what
    /// came before the change and settles as any change of the input does; the harmonics
    /// read from it say *settling* until it has turned over, and THD+N starts over.
    pub(crate) fn set_tone(&mut self, feed: ToneFeed) {
        let fresh = self.pushed == 0;
        let tone = match feed {
            ToneFeed::Sine(t) => Some(t),
            ToneFeed::Quiet | ToneFeed::Several => None,
        };
        self.no_tone = (feed == ToneFeed::Several).then_some(NoTone::SeveralTones);
        self.sine = tone.and_then(|t| Sine::new(t, self.engine.finest(), &self.cal, fresh));
        self.generation += 1;
    }

    fn fs(&self) -> f64 {
        match &self.engine {
            Engine::Fixed(e) => e.analyzer.config().fs,
            Engine::Multi(e) => e.analyzer.ladder().fs,
        }
    }

    fn reset_average(&mut self) {
        match &mut self.engine {
            Engine::Fixed(e) => e.analyzer.reset_average(),
            Engine::Multi(e) => e.analyzer.reset_average(),
        }
        if let Some(s) = &mut self.sine {
            s.restart_input();
        }
    }
}

impl Spectrum {
    /// The stamp of the newest block, `end` exclusive.
    fn stamp(&self, end: u64) -> StampArgs {
        self.stamp_at(end, self.wall)
    }

    /// The stamp of a frame carrying the newest analysed spectrum: at its own end when it
    /// has not gone out yet, else (a setting changed, or a refresh) at the newest block.
    fn result_stamp(&self, end: u64) -> StampArgs {
        match self.result.filter(|_| self.fresh) {
            Some((r_end, r_wall)) => self.stamp_at(r_end, r_wall),
            None => self.stamp(end),
        }
    }

    fn stamp_at(&self, end: u64, wall: u64) -> StampArgs {
        StampArgs {
            audio_sample: end.saturating_sub(1),
            config_rev: self.config_rev,
            applied_at: self.applied_at.unwrap_or(0),
            wall_ns: wall,
            grid_id: Some(self.grid_id),
            protection: if self.levels.any_clip_held() {
                ProtectionFlags::CLIP
            } else {
                ProtectionFlags::NONE
            },
        }
    }

    /// The generator's sine: its harmonics read from the averaged spectrum of
    /// [`Engine::finest`], its THD+N from the fitter. `None` without a sine, and before
    /// that FFT's first spectrum.
    ///
    /// Read before the display's smoothing and level scaling. The mic curve is applied
    /// per bin first, as the frame applies it, so the fundamental reads what the frame
    /// shows for it, each harmonic carries the curve's difference between k·f0 and f0,
    /// and the distortion figures agree with the harmonics they sum.
    fn harmonics(&mut self) -> Option<Box<SpecHarmonics>> {
        let sine = self.sine.as_ref()?;
        let f0 = sine.tone.hz;
        let window = conv::window(self.cfg.window);
        let curve = self.cal.correction.is_some();
        let spectrum = self.engine.finest().average()?;
        let on_bin = is_on_bin(f0, spectrum.fs(), spectrum.n());
        let thd_n = sine.thd_n();
        let band = band(spectrum.fs());
        let reading = if sine.harmonics_settling() {
            None
        } else if curve {
            fill_corrected(
                &self.engine,
                &self.cfg,
                &self.cal,
                &spectrum,
                &mut self.corrected,
            );
            Some(read_harmonics(
                &spectrum.with_folded(&self.corrected),
                window,
                f0,
                HARMONIC_MAX_ORDER,
            ))
        } else {
            Some(read_harmonics(&spectrum, window, f0, HARMONIC_MAX_ORDER))
        };
        let mut h = conv::spec_harmonics(
            f0,
            on_bin,
            band,
            reading,
            thd_n,
            self.cal.sensitivity.unwrap_or(0.0),
        );
        h.lobe_kept = self.lobe_kept(&h);
        h.louder = self.louder(&h);
        Some(Box::new(h))
    }

    /// Whether a tone `h` reads has bins (columns, multi-resolution) of its own to keep out
    /// of the smoothing, as [`Self::live_levels`] and [`captured_tones`] do.
    fn lobe_kept(&self, h: &SpecHarmonics) -> bool {
        let window = conv::window(self.cfg.window);
        let (fs, n) = (self.fs(), self.engine.finest().config().n);
        tones::tone_lines(Some(h), self.cfg.level)
            .iter()
            .any(|l| match &self.engine {
                Engine::Fixed(_) => harmonic_lobe(h.f0.0, l.order, fs, n, window).is_some(),
                Engine::Multi(_) => true,
            })
    }

    /// The spectrum's level over the audio band; `None` while the generator fires a sine at it (the harmonics are read instead).
    ///
    /// Read from the averaged power of [`Engine::finest`] (the multi-resolution columns
    /// blend bands and their bins overlap), with the mic curve applied per bin as the
    /// frame applies it, before smoothing and the display's level scaling. Settling until
    /// the average holds as much as its setting asks for since it last restarted: `n`
    /// frames of a FIFO of `n`, five time constants of an exponential mean (its weight on
    /// what came before is then e⁻⁵, below 1 %), one frame without averaging.
    fn noise(&mut self) -> Option<Box<SpecNoise>> {
        // With several sines firing the input holds one of them or more: its level over
        // the band is no reading of what plays when nothing does.
        if self.sine.is_some() || self.no_tone.is_some() {
            return None;
        }
        let finest = self.engine.finest();
        let cfg = finest.config();
        let band = noise::band(cfg.fs, cfg.n, cfg.window);
        let needed = match cfg.averaging {
            Averaging::Off => 1,
            Averaging::Fifo { frames } => frames as u64,
            Averaging::Exponential { time_constant_s } => {
                (5.0 * time_constant_s * cfg.fs / cfg.hop as f64).ceil() as u64
            }
        };
        let reading = match finest.average() {
            Some(spectrum) if finest.frames() >= needed.max(1) => {
                let spectrum = if self.cal.correction.is_some() {
                    fill_corrected(
                        &self.engine,
                        &self.cfg,
                        &self.cal,
                        &spectrum,
                        &mut self.corrected,
                    );
                    spectrum.with_folded(&self.corrected)
                } else {
                    spectrum
                };
                let off = self.cal.sensitivity.unwrap_or(0.0);
                NoiseReading::Read {
                    level: (noise::band_level(&spectrum, band) + off).max(NOISE_DB_MIN),
                }
            }
            _ => NoiseReading::Settling,
        };
        Some(Box::new(SpecNoise {
            band: FreqRange {
                lo_hz: Hz(band.0),
                hi_hz: Hz(band.1),
            },
            reading,
        }))
    }

    /// Metadata of a frame whose audio ends at `end` (exclusive).
    fn meta(
        &self,
        end: u64,
        harmonics: Option<Box<SpecHarmonics>>,
        noise: Option<Box<SpecNoise>>,
    ) -> SpecMeta {
        SpecMeta {
            peaks: None,
            window: self.cfg.window,
            scale: if self.cal.sensitivity.is_some() {
                LevelScale::DbSpl
            } else {
                LevelScale::Dbfs
            },
            cal: self.cal.status,
            level: self.cfg.level,
            mic_curve: self.cal.correction.is_some(),
            mic_range: self.cal.correction.as_deref().map(crate::conv::mic_range),
            smoothing: self.cfg.smoothing,
            math: None,
            bands: self.bands(end),
            harmonics,
            no_tone: self.no_tone,
            noise,
        }
    }

    /// The multi-resolution bands as of audio ending at `end`; `None` for one FFT.
    fn bands(&self, end: u64) -> Option<Box<SpecBands>> {
        let Engine::Multi(e) = &self.engine else {
            return None;
        };
        let fs = self.fs();
        let now = self.end.unwrap_or(0);
        let bands = e
            .analyzer
            .ladder()
            .bands
            .iter()
            .enumerate()
            .map(|(b, band)| SpecBand {
                window: Seconds(band.window_s(fs)),
                hop: Seconds(band.hop_s(fs)),
                sole: Hz(band.anchor_hz),
                age: e.analyzer.samples_since_frame(b).map(|since| {
                    let band_end = now.saturating_sub(since);
                    Seconds(end.saturating_sub(band_end) as f64 / fs)
                }),
            })
            .collect();
        Some(Box::new(SpecBands {
            bands,
            unresolved: Unresolved {
                resolution: e.resolution,
                ranges: e.unresolved.clone(),
            },
        }))
    }

    /// Fills the engine's `power` with the averaged tone power or density per bin (per
    /// column, multi-resolution); `false` before the first spectrum. A bin without power is a gap
    /// (−∞ dB has no place on a dB axis), as it is in a captured trace; smoothing never
    /// crosses a gap, so a capture re-smoothed at this setting reads the same as the live
    /// frame away from the sine's tones (a capture keeps no reading of them).
    fn fill_power(&mut self) -> bool {
        match &mut self.engine {
            Engine::Fixed(e) => {
                let Some(ps) = e.analyzer.average() else {
                    return false;
                };
                for ((p, f), g) in e.power.iter_mut().zip(ps.folded()).zip(&e.gain) {
                    let x = f * g;
                    *p = if x > 0.0 { x } else { f64::NAN };
                }
                true
            }
            Engine::Multi(e) => {
                if !e.analyzer.column_power(&mut e.power) {
                    return false;
                }
                for p in &mut e.power {
                    // No power (or none yet) is no level, as for a fixed spectrum's bin.
                    if (*p).partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                        *p = f64::NAN;
                    }
                }
                true
            }
        }
    }

    /// The live frame's levels from a filled `power`: display columns (smoothed when on),
    /// the tones of the sine `h` reads kept out of the smoothing and drawn at their reading.
    fn live_levels(&mut self, h: Option<&SpecHarmonics>) -> Vec<f32> {
        let lines = tones::tone_lines(h, self.cfg.level);
        let f0 = h.map_or(0.0, |h| h.f0.0);
        let window = conv::window(self.cfg.window);
        let (fs, n) = (self.fs(), self.engine.finest().config().n);
        match &mut self.engine {
            Engine::Fixed(e) => {
                let bins = e.power.len();
                let shown = match e.smoother.as_mut().filter(|s| s.bins() == bins) {
                    Some(sm) => {
                        tones::keep_off_lobes(&mut e.keep, bins, &lines, f0, fs, n, window);
                        e.smoothed.resize(bins, 0.0);
                        sm.smooth_valid_into(&e.power, &e.keep, &mut e.smoothed);
                        &e.smoothed
                    }
                    None => &e.power,
                };
                let mut levels: Vec<f32> = match self.cfg.level {
                    SpecLevel::Tone => column_max(shown, &e.first_bin).map(db).collect(),
                    SpecLevel::Density => column_mean(shown, &e.first_bin).map(db).collect(),
                };
                let raw: Vec<f32> = column_max(&e.power, &e.first_bin).map(db).collect();
                let column = |hz| tones::bin_column(&e.edges, hz);
                tones::draw_lines(&mut levels, &raw, &lines, column);
                levels
            }
            Engine::Multi(e) => {
                let mut levels: Vec<f32> = match &e.smoother {
                    Some(sm) => {
                        let mut keep = Vec::new();
                        let ladder = e.analyzer.ladder();
                        tones::keep_off_lobe_columns(&mut keep, &e.grid, ladder, &lines, window);
                        e.smoothed(sm, &keep).into_iter().map(db).collect()
                    }
                    None => e.power.iter().copied().map(db).collect(),
                };
                let raw: Vec<f32> = e.power.iter().copied().map(db).collect();
                let column = |hz| tones::log_column(&e.grid, hz);
                tones::draw_lines(&mut levels, &raw, &lines, column);
                levels
            }
        }
    }

    /// The capture's levels from a filled `power`: every bin (every column), unsmoothed.
    fn capture_levels(&self) -> Vec<f32> {
        let power = match &self.engine {
            Engine::Fixed(e) => &e.power,
            Engine::Multi(e) => &e.power,
        };
        power.iter().map(|p| db(*p)).collect()
    }
}

/// Tone power or density as a level; a bin without power (or a gap) has none.
/// `spectrum`'s folded powers (of `engine`'s finest FFT) with the mic curve applied per
/// bin, into `out`. The per-bin gains hold the level scaling and the sensitivity as well,
/// both the same for every bin: divided out, the curve alone is left.
fn fill_corrected(
    engine: &Engine,
    cfg: &WireConfig,
    cal: &InputCal,
    spectrum: &PowerSpectrum<'_>,
    out: &mut Vec<f64>,
) {
    let flat = 10f64.powf(-cal.sensitivity.unwrap_or(0.0) / 10.0);
    out.clear();
    match engine {
        Engine::Fixed(e) => {
            let k = flat / e.analyzer.power_factor(conv::spec_level(cfg.level));
            out.extend(
                spectrum
                    .folded()
                    .iter()
                    .zip(&e.gain)
                    .map(|(f, g)| f * g * k),
            );
        }
        Engine::Multi(e) => out.extend(
            spectrum
                .folded()
                .iter()
                .zip(e.analyzer.longest_gain())
                .map(|(f, g)| f * g * flat),
        ),
    }
}

fn db(p: f64) -> f32 {
    if p > 0.0 && p.is_finite() {
        (10.0 * p.log10()) as f32
    } else {
        f32::NAN
    }
}

impl Analysis for Spectrum {
    fn freshness(&self) -> Option<super::fresh::Freshness> {
        // Every block it is handed goes into the spectrum: nothing gates it.
        None
    }

    fn result_generation(&self) -> Option<u64> {
        Some(self.generation)
    }

    fn push(&mut self, b: &Block) {
        self.applied_at.get_or_insert(b.start_sample);
        if self.end.is_some_and(|e| e != b.start_sample)
            || (self.end.is_some() && b.restarts_averages(&[self.idx]))
        {
            self.reset_average();
        }
        channel_f64(b, self.idx, &mut self.buf);
        let buf = std::mem::take(&mut self.buf);
        // The grid starts on a multiple of the frame hop in device samples, so every
        // spectrum on the device frames at the same points and the fan-out wakes once for
        // all of them; the audio before the first such point is not analysed.
        let lead = match self.frame_hop {
            Some(f) if self.pushed == 0 => ((f - b.start_sample % f) % f).min(buf.len() as u64),
            _ => 0,
        };
        let mut rest = &buf[lead as usize..];
        // Pushed up to each frame-grid point in turn, so a result is placed at the grid
        // point it ends on wherever the block boundaries fall.
        let mut newest = None;
        while !rest.is_empty() {
            let take = self
                .frame_hop
                .map_or(rest.len(), |f| (f - self.pushed % f) as usize)
                .min(rest.len());
            let framed = self.engine.push(&rest[..take], &mut self.sine);
            self.pushed += take as u64;
            rest = &rest[take..];
            let since = self.engine.samples_since_newest();
            let result = match self.frame_hop {
                Some(f) => self.pushed.is_multiple_of(f) && since == Some(0),
                None => framed,
            };
            if result && let Some(since) = since {
                newest = Some(since + rest.len() as u64);
            }
        }
        if let Some(s) = &mut self.sine {
            s.pushed(buf.len() - lead as usize);
            if let Some(f_fit) = s.off_played()
                && let Some(to) = &self.to_control
            {
                tracing::debug!(
                    "spectrum {}: sine played at {} Hz fitted at {f_fit} Hz",
                    self.meas.0,
                    s.tone.hz
                );
                let _ = to.send(crate::control::ControlMsg::FitOffBin {
                    meas: self.meas,
                    played: s.tone.hz,
                });
            }
        }
        self.buf = buf;
        if let Some(since) = newest {
            self.generation += 1;
            let since_ns = since as f64 / self.fs() * 1e9;
            self.result = Some((
                b.end_sample() - since,
                b.wall_ns.saturating_sub(since_ns as u64),
            ));
            self.fresh = true;
        }
        self.levels.push(b);
        self.end = Some(b.end_sample());
        self.wall = b.wall_ns;
    }

    fn frames_needed(&self) -> Option<u64> {
        // Between grid points the analysis only fills its windows: nothing to publish.
        self.frame_hop.map(|f| f - self.pushed % f)
    }

    fn frame_hop(&self) -> Option<u64> {
        self.frame_hop
    }

    fn command(&mut self, c: JobCmd) {
        match c {
            JobCmd::Reset => self.reset_average(),
            JobCmd::Cal(cal) => self.set_cal(*cal),
            JobCmd::Tone(feed) => self.set_tone(feed),
            JobCmd::Smoothing {
                change: SmoothingChange::Spectrum(smoothing),
                rev,
            } => {
                self.cfg.smoothing = smoothing;
                match &mut self.engine {
                    Engine::Fixed(e) => {
                        let bins = e.analyzer.bins();
                        e.smoother = smoothing
                            .map(|f| LinearSmoother::new(bins, conv::smoothing_fraction(f)));
                    }
                    Engine::Multi(e) => e.set_smoothing(smoothing),
                }
                // Frames under the new rev carry the new setting from the next block on.
                self.config_rev = rev;
                self.applied_at = None;
                self.generation += 1;
            }
            JobCmd::SetDelay { .. }
            | JobCmd::Find { .. }
            | JobCmd::Track { .. }
            | JobCmd::GeneratorEdge(_)
            | JobCmd::Stimulus
            | JobCmd::Smoothing { .. }
            | JobCmd::Spl { .. }
            | JobCmd::Clocks(_)
            | JobCmd::LevelStep(_) => {}
        }
    }

    fn emit(&mut self, e: &Emitter) -> Flush {
        let Some(end) = self.end else {
            return Flush::Done;
        };
        let stamp = self.stamp(end);
        let topic = Topic::Data {
            meas: self.meas,
            stream: Stream::Spec,
        };
        let due = self
            .pace
            .due(e, topic, self.generation, &stamp, std::time::Instant::now());
        match e.curve(due, self.generation, || self.curve()) {
            Some(true) => self.fresh = false,
            Some(false) => self.pace.unsent(),
            None => {}
        }
        self.levels.send(e, self.meas, stamp);
        Flush::from_due(due)
    }

    fn curve(&mut self) -> Option<(StampArgs, FrameData)> {
        let end = self.end?;
        if !self.fill_power() {
            return None;
        }
        let at = self.result_stamp(end);
        let harmonics = self.harmonics();
        let noise = self.noise();
        let level = self.live_levels(harmonics.as_deref());
        let live = SpecFrame {
            meas: self.meas,
            meta: self.meta(at.audio_sample + 1, harmonics, noise),
            level,
        };
        Some((at, FrameData::Spec(live)))
    }

    fn capture(&mut self) -> Option<(StampArgs, FrameData)> {
        let end = self.end?;
        if !self.fill_power() {
            return None;
        }
        let harmonics = self.harmonics();
        let noise = self.noise();
        let stamp = StampArgs {
            grid_id: Some(self.capture_grid_id),
            ..self
                .result
                .map_or_else(|| self.stamp(end), |(e, w)| self.stamp_at(e, w))
        };
        let capture = SpecFrame {
            meas: self.meas,
            // The trace stores the band levels and the tones of the sine beside the curve.
            meta: self.meta(stamp.audio_sample + 1, harmonics, noise),
            level: self.capture_levels(),
        };
        Some((stamp, FrameData::Spec(capture)))
    }
}

#[path = "spectrum_sine.rs"]
mod sine;
#[path = "spectrum_tones.rs"]
mod tones;
use sine::Sine;
pub(crate) use tones::captured_tones;

#[cfg(test)]
#[path = "spectrum_louder_tests.rs"]
mod louder_tests;
#[cfg(test)]
#[path = "spectrum_tests.rs"]
mod tests;
