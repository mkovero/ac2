//! `ac2 meas …` and the measurement value types shared with other commands.

use std::str::FromStr;

use clap::{Subcommand, ValueEnum};

use super::{ColourArg, ResolutionArg};
use ac2_scene::unit_text::{SampleCount, SpecAveragingArg, Time};

/// Where a dynamics burst starts in the carrier's cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum OnsetArg {
    /// At a zero crossing.
    #[default]
    Zero,
    /// At a peak: the hardest step for a peak detector.
    Peak,
}

impl From<OnsetArg> for ac2_proto::model::DynamicsOnset {
    fn from(a: OnsetArg) -> Self {
        match a {
            OnsetArg::Zero => Self::Zero,
            OnsetArg::Peak => Self::Peak,
        }
    }
}

/// Sweep harmonic windows at the lowest columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum LfHarmonicsArg {
    /// Every order in one shared window: the lowest floor.
    #[default]
    Standard,
    /// Each order in its own longest window: finer low-frequency harmonics, a higher floor
    /// there, a longer silence after the sweep.
    Fine,
}

impl From<LfHarmonicsArg> for ac2_proto::model::LfHarmonics {
    fn from(a: LfHarmonicsArg) -> Self {
        match a {
            LfHarmonicsArg::Standard => Self::Standard,
            LfHarmonicsArg::Fine => Self::Fine,
        }
    }
}

/// Frequency weighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WeightArg {
    /// A.
    A,
    /// C.
    C,
    /// Z (flat).
    Z,
}

/// SLM time weighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TimeWeightArg {
    /// 125 ms.
    Fast,
    /// 1 s.
    Slow,
    /// Impulse.
    Impulse,
}

/// FFT window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WindowArg {
    /// Hann.
    Hann,
    /// 4-term Blackman-Harris.
    Bh4,
    /// Flat-top.
    Flattop,
    /// Rectangular.
    Rect,
}

/// How spectrum and RTA curves are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StyleArg {
    /// The line alone.
    Line,
    /// The line over a faint area.
    Fill,
    /// Band power as bars (narrowband curves draw as a line).
    Bars,
}

impl From<StyleArg> for ac2_proto::model::SpectrumStyle {
    fn from(s: StyleArg) -> Self {
        match s {
            StyleArg::Line => Self::Line,
            StyleArg::Fill => Self::Fill,
            StyleArg::Bars => Self::Bars,
        }
    }
}

/// What is drawn over a transfer function's magnitude and over spectrum and RTA curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PeakArg {
    /// The live curve alone.
    Off,
    /// Each column's highest value over the live curve.
    Hold,
    /// The live curve's highest peaks and deepest dips marked and listed (no hold line).
    Track,
}

impl From<PeakArg> for ac2_proto::model::PeakMode {
    fn from(p: PeakArg) -> Self {
        match p {
            PeakArg::Off => Self::Off,
            PeakArg::Hold => Self::Hold,
            PeakArg::Track => Self::Track,
        }
    }
}

/// Spectrograph colour map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColoursArg {
    /// Dark blue through green to yellow.
    Viridis,
    /// Black through purple and orange to pale yellow.
    Magma,
    /// Black through purple and red to pale yellow.
    Inferno,
    /// Dark blue through grey to yellow.
    Cividis,
    /// Black to light grey.
    Grey,
}

impl From<ColoursArg> for ac2_proto::model::Colormap {
    fn from(c: ColoursArg) -> Self {
        match c {
            ColoursArg::Viridis => Self::Viridis,
            ColoursArg::Magma => Self::Magma,
            ColoursArg::Inferno => Self::Inferno,
            ColoursArg::Cividis => Self::Cividis,
            ColoursArg::Grey => Self::Grey,
        }
    }
}

/// What a spectrum's levels are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SpecLevelArg {
    /// Tone level (dBFS): a sine reads its level.
    Tone,
    /// Power spectral density (dBFS/Hz): noise reads the same at any resolution.
    Density,
}

/// Octave fraction 1/N.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FractionArg {
    /// 1/1.
    #[value(name = "1")]
    F1,
    /// 1/3.
    #[value(name = "3")]
    F3,
    /// 1/6.
    #[value(name = "6")]
    F6,
    /// 1/12.
    #[value(name = "12")]
    F12,
    /// 1/24.
    #[value(name = "24")]
    F24,
    /// 1/48 (smoothing only).
    #[value(name = "48")]
    F48,
}

/// A measurement (or trace) by id or name, as typed. Which one it means is decided against
/// the daemon's state: a name may be all digits, so `1083` can be an id, a name, or both
/// (then it is refused as ambiguous).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasRef(pub String);

impl MeasRef {
    /// The id it would be, if it is a number.
    pub fn id(&self) -> Option<u32> {
        self.0.parse().ok()
    }
}

impl FromStr for MeasRef {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("empty measurement reference".into());
        }
        Ok(Self(s.to_owned()))
    }
}

/// `meas …`.
#[derive(Debug, Subcommand)]
pub enum MeasCmd {
    /// Create a measurement: `ac2 meas new <kind> --help` lists that kind's flags.
    #[command(subcommand)]
    New(super::MeasNewCmd),
    /// List measurements.
    List {
        /// Live view with data age and STALE.
        #[arg(long)]
        watch: bool,
    },
    /// Change a measurement's averaging (`--average`: spectrum, rta; `--blocks`: tf), FFT
    /// length and window (`--fft`, `--window`: spectrum), Resolution (`--resolution`: tf,
    /// sweep; `multi[:1/N]` for a spectrum's multi-resolution bands, `--fft` back to one
    /// FFT) or colour (`--colour`). What is not given stays as it is; a running
    /// measurement starts its average afresh (a colour alone leaves it running as it is),
    /// a sweep's Resolution applies to its next run.
    Set {
        /// Id or name.
        meas: MeasRef,
        /// Spectrum and RTA averaging, on power: `off`, `fifo:<frames>` (the mean of the last
        /// frames: a spectrum's hop, an RTA's result interval of about 1/60 s, each weighted
        /// by its length), `exp:<time>` (exponential, e.g. `exp:2s`).
        #[arg(long, value_name = "AVG")]
        average: Option<SpecAveragingArg>,
        /// tf averaging: FIFO blocks of the full-rate stage (≥ 1).
        #[arg(long)]
        blocks: Option<u32>,
        /// Spectrum FFT length: a power of two, 64 … 65536 samples. A math trace's
        /// operand keeps its length (edit the math trace first).
        #[arg(long, value_name = "SAMPLES")]
        fft: Option<SampleCount>,
        /// Spectrum window.
        #[arg(long, value_enum)]
        window: Option<WindowArg>,
        /// Spectrum level: `tone` (a sine reads its level) or `density` (per hertz: noise
        /// reads alike at any resolution). Changing between one FFT and `multi` without it
        /// takes the new resolution's default (tone for one FFT, density for multi).
        #[arg(long, value_enum)]
        level: Option<SpecLevelArg>,
        /// tf and sweep: Resolution, points per octave stored: `1/12`, `1/24`, `1/48`,
        /// `1/96` (not smoothing); a tf also `bins`, the analysis's own bins (measured as
        /// 1/96). Spectrum: `multi` or `multi:1/N`, the multi-resolution bands (long windows
        /// low, short high) on a 1/N-octave grid.
        #[arg(long, value_name = "1/N|bins|multi[:1/N]")]
        resolution: Option<ResolutionArg>,
        /// The colour its curves are drawn in: `1` … `8` (the app's `colour N`), `grey`,
        /// or `auto` (by its id, the default). Not for a math trace (its measurement's).
        #[arg(long, value_name = "N|grey|auto")]
        colour: Option<ColourArg>,
        /// Spectrum and RTA: how every client draws its curves (the app's B).
        #[arg(long, value_enum)]
        style: Option<StyleArg>,
        /// tf, spectrum and RTA: peak hold, peak and dip tracking, or neither (the app's P).
        #[arg(long, value_enum)]
        peak: Option<PeakArg>,
        /// Spectrum and RTA: spectrograph history shown, seconds: 10, 30, 60 or 120 (the
        /// app's Shift+B).
        #[arg(long, value_name = "SECONDS")]
        span: Option<u32>,
        /// Spectrum and RTA: spectrograph colour map.
        #[arg(long, value_enum)]
        colours: Option<ColoursArg>,
        /// Display offset of its live curves, dB (the app's O / J): levels as measured, drawn
        /// shifted, wherever they are drawn (compared curves too). `0` removes it.
        #[arg(long, value_name = "DB", allow_hyphen_values = true)]
        offset: Option<f64>,
        /// tf, spectrum, rta, spl: the stimulus it is measured with, replaced whole.
        #[command(flatten)]
        stim: Box<super::StimArgs>,
        /// Clear its stimulus: the app then shows and arms its defaults for new measurements,
        /// and `ac2 gen arm` refuses it.
        #[arg(long, conflicts_with = "stim")]
        no_stim: bool,
    },
    /// Make an SPL meter the rig's (kept by the rig across session loads, new sessions and
    /// restarts, and metering whatever session is open) or the session's again.
    Scope {
        /// Id or name.
        meas: MeasRef,
        /// `rig` or `session`.
        #[arg(value_enum)]
        scope: super::ScopeArg,
    },
    /// A spectrum's reading of the generator's sine, as the app's harmonics plate shows
    /// it: the fundamental, each harmonic re it, THD and THD+N in their band, and the fit.
    /// The next settled reading by default; the generator fires a sine into the spectrum's
    /// input.
    Harmonics {
        /// Id or name of a running spectrum.
        meas: MeasRef,
        /// Live view, refreshed with each frame.
        #[arg(long)]
        watch: bool,
        /// How long the reading may take to settle, e.g. `30s` (a long average settles
        /// slowly); still settling after it is an error.
        #[arg(
            long,
            value_name = "TIME",
            default_value = "10s",
            conflicts_with = "watch"
        )]
        wait: Time,
        /// With `--watch`: quit after this long, e.g. `10s` (scripts).
        #[arg(long = "for", value_name = "TIME", requires = "watch")]
        duration: Option<Time>,
    },
    /// A spectrum's level over the audio band (20 Hz – 20 kHz, or to fs/2), as the app's harmonics plate shows it while no sine is read. Read from
    /// the averaged power before smoothing, so tone and density read the same; the next
    /// reading once the average has filled by default.
    Noise {
        /// Id or name of a running spectrum.
        meas: MeasRef,
        /// Live view, refreshed with each frame.
        #[arg(long)]
        watch: bool,
        /// How long the average may take to fill, e.g. `60s` (a long average fills
        /// slowly); still settling after it is an error.
        #[arg(
            long,
            value_name = "TIME",
            default_value = "10s",
            conflicts_with = "watch"
        )]
        wait: Time,
        /// With `--watch`: quit after this long, e.g. `10s` (scripts).
        #[arg(long = "for", value_name = "TIME", requires = "watch")]
        duration: Option<Time>,
    },
    /// Start a measurement.
    Start {
        /// Id or name.
        meas: MeasRef,
    },
    /// Stop a measurement.
    Stop {
        /// Id or name.
        meas: MeasRef,
    },
    /// EQ what-if sets: predict a curve after an EQ before it is applied.
    Eq {
        #[command(subcommand)]
        cmd: super::MeasEqCmd,
    },
    /// A measurement's own panes: the app shows them while it is selected (edited in the
    /// app).
    Layout {
        #[command(subcommand)]
        cmd: MeasLayoutCmd,
    },
    /// Delete a measurement. One that owns stored traces or math traces needs
    /// `--keep-traces` (they move to the imported group) or `--delete-traces`.
    Rm {
        /// Id or name.
        meas: MeasRef,
        /// Keep its stored traces and math traces, moved to the imported group.
        #[arg(long, conflicts_with = "delete_traces")]
        keep_traces: bool,
        /// Delete its stored traces and math traces with it.
        #[arg(long)]
        delete_traces: bool,
    },
}

/// `meas layout …`.
#[derive(Debug, Subcommand)]
pub enum MeasLayoutCmd {
    /// Clear a measurement's own panes: selecting it keeps the panes on screen.
    Clear {
        /// Id or name.
        meas: MeasRef,
    },
}
