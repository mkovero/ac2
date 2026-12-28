//! DSP configuration enums: band and smoothing fractions, weightings, windows, averaging (mirrors of ac2-core).

use serde::{Deserialize, Serialize};

use crate::units::{Hz, Seconds, TraceId, WallNs};

/// Fractional-octave band designator for RTA bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BandFraction {
    /// 1/1 octave.
    Octave,
    /// 1/3 octave.
    Third,
    /// 1/6 octave.
    Sixth,
    /// 1/12 octave.
    Twelfth,
    /// 1/24 octave.
    TwentyFourth,
}

impl BandFraction {
    /// The designator b of 1/b octave.
    pub fn b(self) -> u32 {
        match self {
            Self::Octave => 1,
            Self::Third => 3,
            Self::Sixth => 6,
            Self::Twelfth => 12,
            Self::TwentyFourth => 24,
        }
    }
}

/// Fractional-octave smoothing bandwidth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmoothingFraction {
    /// 1/3 octave.
    Third,
    /// 1/6 octave.
    Sixth,
    /// 1/12 octave.
    Twelfth,
    /// 1/24 octave.
    TwentyFourth,
    /// 1/48 octave.
    FortyEighth,
}

impl SmoothingFraction {
    /// Every bandwidth, narrowest first.
    pub const ALL: [SmoothingFraction; 5] = [
        Self::FortyEighth,
        Self::TwentyFourth,
        Self::Twelfth,
        Self::Sixth,
        Self::Third,
    ];

    /// The designator b of 1/b octave.
    pub fn b(self) -> u32 {
        match self {
            Self::Third => 3,
            Self::Sixth => 6,
            Self::Twelfth => 12,
            Self::TwentyFourth => 24,
            Self::FortyEighth => 48,
        }
    }
}

/// Points per octave a transfer function or sweep stores: its column grid. Not smoothing,
/// which is a display edit over these columns; a finer resolution only adds columns where
/// the analysis resolves them ([`Unresolved`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    /// 12 points per octave.
    Twelfth,
    /// 24 points per octave.
    TwentyFourth,
    /// 48 points per octave.
    #[default]
    FortyEighth,
    /// 96 points per octave.
    NinetySixth,
}

impl Resolution {
    /// Every resolution, coarsest first.
    pub const ALL: [Resolution; 4] = [
        Self::Twelfth,
        Self::TwentyFourth,
        Self::FortyEighth,
        Self::NinetySixth,
    ];

    /// Points per octave.
    pub fn ppo(self) -> u32 {
        match self {
            Self::Twelfth => 12,
            Self::TwentyFourth => 24,
            Self::FortyEighth => 48,
            Self::NinetySixth => 96,
        }
    }

    /// The resolution of `ppo` points per octave, if it is one.
    pub fn from_ppo(ppo: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.ppo() == ppo)
    }
}

/// A transfer function's resolution: a column grid, or the MTW stages' own bins, which are
/// finer than any grid at low frequencies. The bins are offered beside a 1/96 grid, so a
/// `Bins` measurement stores, captures and compares as 1/96 ([`Self::grid`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransferResolution {
    /// Columns at `grid` points per octave.
    Grid {
        /// The column grid.
        grid: Resolution,
    },
    /// The analysis's own bins, over the 1/96 grid.
    Bins,
}

impl Default for TransferResolution {
    fn default() -> Self {
        Self::Grid {
            grid: Resolution::default(),
        }
    }
}

impl From<Resolution> for TransferResolution {
    fn from(grid: Resolution) -> Self {
        Self::Grid { grid }
    }
}

impl TransferResolution {
    /// Every transfer resolution, coarsest first: the four grids, then the bins.
    pub const ALL: [TransferResolution; 5] = [
        Self::Grid {
            grid: Resolution::Twelfth,
        },
        Self::Grid {
            grid: Resolution::TwentyFourth,
        },
        Self::Grid {
            grid: Resolution::FortyEighth,
        },
        Self::Grid {
            grid: Resolution::NinetySixth,
        },
        Self::Bins,
    ];

    /// The column grid the transfer function is stored on: the finest one under the bins.
    pub fn grid(self) -> Resolution {
        match self {
            Self::Grid { grid } => grid,
            Self::Bins => Resolution::NinetySixth,
        }
    }
}

/// How a spectrum resolves frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpecResolution {
    /// One FFT of `fft_len` points: linear bins, one window (and update rate) at every
    /// frequency.
    Fixed {
        /// FFT length, samples.
        fft_len: u32,
    },
    /// Six full-rate FFTs, each window half the one before (65 536 … 2048 points at 96 kHz,
    /// 0.68 s … 21 ms): long windows serve the low frequencies, short ones the high, blended
    /// between (`docs/design/multires-spectrum.md`). Columns are log-spaced at `grid`.
    Multi {
        /// Columns per octave of the output.
        grid: Resolution,
    },
}

impl SpecResolution {
    /// Multi-resolution on the default 1/48-octave grid.
    pub const MULTI: Self = Self::Multi {
        grid: Resolution::FortyEighth,
    };

    /// Stored values per FIFO frame at most: `fft_len / 2 + 1` for one FFT; for the
    /// multi-resolution bands every band's bins, about the longest window's length, bounded
    /// here by its length at 192 kHz (131 072).
    pub fn fifo_values_per_frame(self) -> u64 {
        match self {
            Self::Fixed { fft_len } => u64::from(fft_len) / 2 + 1,
            Self::Multi { .. } => 1 << 17,
        }
    }

    /// Length of the FFT a steady sine is read on at sample rate `fs`: the one FFT, or a
    /// multi-resolution spectrum's longest window, whose bins are the narrowest it has
    /// (the shortest power of two with bins of at most 96 000 / 65 536 Hz, never under 64
    /// points so that the sixth window, 1/32 of it, still has two samples).
    pub fn sine_fft_len(self, fs: f64) -> usize {
        match self {
            Self::Fixed { fft_len } => fft_len as usize,
            Self::Multi { .. } => {
                let need = fs * 65_536.0 / 96_000.0 * (1.0 - 1e-12);
                (need.ceil().max(1.0) as usize).next_power_of_two().max(64)
            }
        }
    }

    /// The centre of the bin of that FFT nearest `f` ([`nearest_bin`]).
    pub fn nearest_bin(self, f: f64, fs: f64) -> f64 {
        nearest_bin(f, fs, self.sine_fft_len(fs))
    }

    /// The FFT length whose bins a sine goes onto to be on a bin of every one of
    /// `resolutions` at sample rate `fs`: the shortest of their [`Self::sine_fft_len`]s.
    /// Every length the daemon takes is a power of two, so the bins k·fs/n of the shortest
    /// are the bins (N/n)·k·fs/N of each longer one. `None` without a spectrum.
    pub fn shared_sine_fft_len(
        resolutions: impl IntoIterator<Item = Self>,
        fs: f64,
    ) -> Option<usize> {
        resolutions.into_iter().map(|r| r.sine_fft_len(fs)).min()
    }
}

/// The centre of the bin of an `n`-point FFT nearest `f`: k·fs/n with 1 ≤ k < n/2, never
/// DC or fs/2. A sine there has a whole number of periods in the window, so no window
/// leaks it into its neighbours and a rectangular one can read it at all.
pub fn nearest_bin(f: f64, fs: f64, n: usize) -> f64 {
    let last = (n.saturating_sub(1) / 2).max(1) as f64;
    // NaN and negative frequencies land on the first bin.
    let k = (f * n as f64 / fs).round().max(1.0).min(last);
    k * fs / n as f64
}

/// What a spectrum's level values are.
///
/// A tone-scaled bin reads a stationary noise of density `S` as `S · B`, where `B` is the
/// bin's noise bandwidth (ENBW · bin width; a multi-resolution column's grows with
/// frequency), so the same noise reads differently on spectra of different resolution.
/// Dividing by `B` gives the density, the same on every resolution; a sine then reads
/// `10·log10(B / 1 Hz)` dB below its level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecLevel {
    /// Tone level (dBFS, dB SPL): a sine reads its level; a noise reads its density plus
    /// `10·log10(B)`.
    Tone,
    /// Power spectral density (dBFS/Hz, dB SPL/Hz): a noise reads the same at every
    /// resolution; a sine reads `10·log10(B)` below its level.
    Density,
}

impl SpecLevel {
    /// The level a new spectrum at `resolution` gets: tone for one FFT (a sine reads its
    /// level, as on any analyzer), density for multi-resolution (its noise bandwidth grows
    /// with frequency, so a tone-level noise reading rises 3 dB per octave over a white
    /// noise's true density).
    pub fn default_for(resolution: SpecResolution) -> Self {
        match resolution {
            SpecResolution::Fixed { .. } => Self::Tone,
            SpecResolution::Multi { .. } => Self::Density,
        }
    }
}

/// A frequency range, `lo < hi`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FreqRange {
    /// Lower edge.
    pub lo_hz: Hz,
    /// Upper edge.
    pub hi_hz: Hz,
}

/// How old the audio behind a value is that its average still holds from before a pause: the
/// reference was silent (or clipped, or weak) for longer than an average may stand still.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StaleAge {
    /// A running average's: when the newest audio from before the pause was taken in. A
    /// time and not an age, so it stands while the average does and a delta repeats
    /// nothing; the reader counts the age.
    Since {
        /// Daemon wall-clock time of that audio.
        newest: WallNs,
    },
    /// A stored curve's: its age when it was captured.
    AtCapture {
        /// That age.
        age: Seconds,
    },
}

/// Columns of a transfer curve whose averages hold audio from before a pause. A column stays
/// in one until its own average holds none: the short windows of the high frequencies are
/// rid of it first, the long ones of the lows last.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaleRange {
    /// Lower edge of its lowest column.
    pub lo_hz: Hz,
    /// Upper edge of its highest column.
    pub hi_hz: Hz,
    /// How old.
    pub age: StaleAge,
}

/// What of a stored transfer curve was stale when it was captured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaleCapture {
    /// The stale columns, ascending and disjoint.
    pub columns: Vec<AgedRange>,
    /// The age of its impulse response, which is one average as a whole.
    pub ir: Option<Seconds>,
}

impl StaleCapture {
    /// Its columns as a live curve states its own.
    pub fn ranges(&self) -> impl Iterator<Item = StaleRange> + '_ {
        self.columns.iter().map(|c| StaleRange {
            lo_hz: c.lo_hz,
            hi_hz: c.hi_hz,
            age: StaleAge::AtCapture { age: c.age },
        })
    }
}

/// A run of a stored curve's columns with their age at capture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgedRange {
    /// Lower edge.
    pub lo_hz: Hz,
    /// Upper edge.
    pub hi_hz: Hz,
    /// Age at capture.
    pub age: Seconds,
}

/// Where a curve stored at `resolution` has columns closer together than its analysis
/// resolves: there one estimate's resolution cell (the bandwidth its window sets) spans
/// more than one column, so the extra columns are interpolation, not detail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unresolved {
    /// The grid the ranges were found on.
    pub resolution: Resolution,
    /// Column-edge ranges, ascending and disjoint; empty: every column is resolved.
    pub ranges: Vec<FreqRange>,
}

/// A range of a live transfer curve's grid (column edges, Hz) whose columns are narrower
/// than the FFT bins of the analysis stage serving it, with that width. Below the deepest
/// stage's edge a column holds at most one bin and many hold none
/// ([`crate::frame::ValidityMask::THINNED`]); in a crossover's blend the deeper stage's
/// finer bins fill some columns the serving stage leaves empty. Either way the column
/// spacing is not the bin width, so the width is stated.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BinRange {
    /// Lower edge.
    pub lo_hz: Hz,
    /// Upper edge.
    pub hi_hz: Hz,
    /// Bin spacing of the serving stage. A range is split where another stage takes over,
    /// so it states one.
    pub bin_hz: Hz,
}

/// What smoothing averages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmoothingMode {
    /// Power-average magnitude; phase as measured.
    Magnitude,
    /// Power-average magnitude and average the phase, unwrapped within each run of valid
    /// columns. What every front end sets.
    MagnitudePhase,
}

impl Smoothing {
    /// `fraction` in the mode front ends set: magnitude and phase.
    pub fn of(fraction: SmoothingFraction) -> Self {
        Self {
            fraction,
            mode: SmoothingMode::MagnitudePhase,
        }
    }
}

/// Smoothing applied to a transfer function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Smoothing {
    /// Bandwidth.
    pub fraction: SmoothingFraction,
    /// Mode.
    pub mode: SmoothingMode,
}

impl Smoothing {
    /// The span a group delay is fitted over, as `b` of 1/b octave (centred on the column),
    /// of a transfer function smoothed by `smoothing`: 1/12 octave, about five columns of a
    /// 48-per-octave grid, 2× less noise than the neighbour difference while a resonance a
    /// twelfth of an octave wide still shows; the phase smoothing where that is wider, since
    /// a slope finer than the smoothing would only show its averaging. Magnitude-only
    /// smoothing leaves the phase as measured.
    pub fn group_delay_span_b(smoothing: Option<Self>) -> u32 {
        const UNSMOOTHED: u32 = 12;
        match smoothing {
            Some(s) if s.mode == SmoothingMode::MagnitudePhase => s.fraction.b().min(UNSMOOTHED),
            _ => UNSMOOTHED,
        }
    }
}

/// IEC 61672-1 frequency weighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weighting {
    /// A.
    A,
    /// C.
    C,
    /// Z (flat).
    Z,
}

/// Exponential time weighting of a sound level meter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeWeighting {
    /// 125 ms.
    Fast,
    /// 1 s.
    Slow,
    /// 35 ms rise, 1.5 s fall.
    Impulse,
}

/// Weighting of the peak detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeakWeighting {
    /// C-weighted peak (LCpeak).
    C,
    /// Unweighted peak.
    Z,
}

/// Unit of level values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelScale {
    /// dBFS.
    Dbfs,
    /// dB SPL (calibrated).
    DbSpl,
}

/// FFT window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    /// Hann.
    Hann,
    /// 4-term Blackman-Harris.
    BlackmanHarris4,
    /// HFT95 flat-top.
    FlatTop,
    /// No window.
    Rectangular,
}

/// Transfer-function averaging of the MTW ladder.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TfAveraging {
    /// Mean of the most recent blocks of the full-rate stage.
    Fifo {
        /// Blocks held by the full-rate stage.
        blocks: u32,
    },
    /// Exponential mean.
    Exponential {
        /// Time constant of the full-rate stage.
        time_constant: Seconds,
    },
}

/// Spectrum / RTA averaging (on power).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpecAveraging {
    /// Each frame replaces the previous one.
    Off,
    /// Mean of the last `frames` frames (a spectrum computes one per hop: `n / 8` for long
    /// FFTs, a 1024-sample hop at 48 kHz for short ones; never more than `n / 2`. An RTA's
    /// frame is one result interval, about 1/60 s, each weighted by its duration). At most
    /// [`SpecAveraging::MAX_SPECTRUM_FIFO_VALUES`] stored values for a spectrum
    /// (`frames · (n/2 + 1)`), [`SpecAveraging::MAX_RTA_FIFO_FRAMES`] frames for an RTA.
    Fifo {
        /// Frames.
        frames: u32,
    },
    /// Exponential mean.
    Exponential {
        /// Time constant.
        time_constant: Seconds,
    },
}

impl SpecAveraging {
    /// A spectrum FIFO stores every frame's bins: `frames · (n/2 + 1)` at most this many
    /// (128 MiB of f64), e.g. 511 frames of a 65536-point FFT, 8188 of a 4096-point one.
    pub const MAX_SPECTRUM_FIFO_VALUES: u64 = 1 << 24;
    /// An RTA FIFO's frames at most: about 18 minutes of result intervals at 60 per second.
    pub const MAX_RTA_FIFO_FRAMES: u32 = 1 << 16;
}

/// How traces are combined by `trace.average`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AverageMethod {
    /// RMS magnitude; phase of the complex mean.
    Power,
    /// Complex mean.
    Complex,
    /// Coherence-weighted complex mean.
    CoherenceWeighted,
}

/// Delay the averaged phase is referred to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DelayReference {
    /// The measured delay of one input trace.
    Trace {
        /// That trace.
        trace: TraceId,
    },
    /// An explicit delay.
    Fixed {
        /// Delay.
        delay: Seconds,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_delay_is_fitted_over_the_phase_smoothing_where_that_is_wider() {
        let b = |fraction, mode| Smoothing::group_delay_span_b(Some(Smoothing { fraction, mode }));
        let both = SmoothingMode::MagnitudePhase;
        assert_eq!(Smoothing::group_delay_span_b(None), 12);
        assert_eq!(b(SmoothingFraction::Sixth, both), 6);
        assert_eq!(b(SmoothingFraction::FortyEighth, both), 12);
        assert_eq!(b(SmoothingFraction::Sixth, SmoothingMode::Magnitude), 12);
    }
}
