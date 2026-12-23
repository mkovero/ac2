//! `ac2 meas new <kind> …`: each kind its own flags.

use clap::{Args, Subcommand};

use super::{
    FractionArg, LfHarmonicsArg, OnsetArg, PeakArg, ResolutionArg, SpecLevelArg, TimeWeightArg,
    WeightArg, WindowArg,
};
use ac2_scene::new_meas::NewKind;
use ac2_scene::unit_text::{
    Channels, Freq, InputChannel, InputChannels, LevelDbfs, SampleCount, SpecAveragingArg, Time,
};

/// `meas new <kind>`.
#[derive(Debug, Subcommand)]
pub enum MeasNewCmd {
    /// Dual-channel transfer function.
    #[command(about = NewKind::Transfer.what())]
    Tf(NewTf),
    /// Narrowband spectrum.
    #[command(about = NewKind::Spectrum.what())]
    Spectrum(NewSpectrum),
    /// Fractional-octave RTA.
    #[command(about = NewKind::Rta.what())]
    Rta(NewRta),
    /// SPL meter.
    #[command(about = NewKind::Spl.what())]
    Spl(NewSpl),
    /// Sweep measurement: settings only; `ac2 sweep run` plays it.
    #[command(about = NewKind::Sweep.what())]
    Sweep(NewSweep),
    /// Dynamics measurement: settings only; `ac2 dynamics run` plays it.
    #[command(about = NewKind::Dynamics.what())]
    Dynamics(NewDynamics),
    /// Level-steps measurement: settings only; `ac2 steps run` plays it.
    #[command(about = "a sine stepped through levels: gain, THD and THD+N against level")]
    Steps(NewSteps),
}

impl MeasNewCmd {
    /// Its name.
    pub fn name(&self) -> &str {
        match self {
            Self::Tf(n) => &n.name.name,
            Self::Spectrum(n) => &n.name.name,
            Self::Rta(n) => &n.name.name,
            Self::Spl(n) => &n.name.name,
            Self::Sweep(n) => &n.name.name,
            Self::Dynamics(n) => &n.name.name,
            Self::Steps(n) => &n.name.name,
        }
    }

    /// `--start` given.
    pub fn start(&self) -> bool {
        match self {
            Self::Tf(n) => n.live.start,
            Self::Spectrum(n) => n.live.start,
            Self::Rta(n) => n.live.start,
            Self::Spl(n) => n.live.start,
            Self::Sweep(_) | Self::Dynamics(_) | Self::Steps(_) => false,
        }
    }

    /// Every input named on the command line.
    pub fn inputs(&self) -> Vec<&InputChannel> {
        fn pair<'a>(
            r: &'a Option<InputChannel>,
            m: &'a Option<InputChannels>,
        ) -> Vec<&'a InputChannel> {
            r.iter().chain(m.iter().flat_map(|m| m.0.iter())).collect()
        }
        match self {
            Self::Tf(n) => pair(&n.reference, &n.measurement),
            Self::Sweep(n) => pair(&n.reference, &n.measurement),
            Self::Dynamics(n) => pair(&n.reference, &n.measurement),
            Self::Steps(n) => pair(&n.reference, &n.measurement),
            Self::Spectrum(n) => n.input.iter().collect(),
            Self::Rta(n) => n.input.iter().collect(),
            Self::Spl(n) => n.input.iter().collect(),
        }
    }
}

/// `--name`, every kind.
#[derive(Debug, Args)]
pub struct NewName {
    /// Name.
    #[arg(long)]
    pub name: String,
}

/// `--start` and the stimulus: the kinds that run live (tf, spectrum, rta, spl).
#[derive(Debug, Args)]
pub struct NewLive {
    /// Start right away.
    #[arg(long)]
    pub start: bool,
    /// The stimulus it is measured with.
    #[command(flatten)]
    pub stim: Box<super::StimArgs>,
}

/// `meas new tf`.
#[derive(Debug, Args)]
pub struct NewTf {
    #[command(flatten)]
    pub name: NewName,
    /// Reference input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output
    /// opened as a source: `out6`, `pupu:out6`.
    #[arg(long = "ref")]
    pub reference: Option<InputChannel>,
    /// Measurement input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output
    /// opened as a source: `out6`, `pupu:out6`.
    #[arg(long = "meas", value_name = "IN")]
    pub measurement: Option<InputChannels>,
    /// Resolution, the points per octave stored, `1/12`, `1/24`, `1/48` (default) or
    /// `1/96`. Not smoothing (a display edit, `--smooth`): a finer resolution adds columns,
    /// and below a frequency set by the analysis window they are interpolation, not detail
    /// (the plot marks where). `bins`: the analysis's own bins, finer than any grid
    /// (measured as 1/96).
    #[arg(long, value_name = "1/N|bins")]
    pub resolution: Option<ResolutionArg>,
    /// Display smoothing of magnitude and phase, 1/N octave.
    #[arg(long, value_enum)]
    pub smooth: Option<FractionArg>,
    /// Smooth the magnitude only and keep the measured phase.
    #[arg(long, requires = "smooth")]
    pub smooth_magnitude_only: bool,
    /// Averaging: FIFO blocks of the full-rate stage.
    #[arg(long, default_value_t = ac2_proto::model::TransferConfig::DEFAULT_BLOCKS)]
    pub blocks: u32,
    /// Cap the low-frequency stages' averaging span (default 1s) for faster settling, at a
    /// higher coherence floor there. Default: equal confidence at every frequency.
    #[arg(long, num_args = 0..=1, default_missing_value = "1s", value_name = "TIME")]
    pub fast_lf: Option<Time>,
    /// Add a window of about 4 s for the bottom octaves, which resolves 1/48 octave from
    /// about 17 Hz instead of 68 Hz; those columns settle four times as slowly.
    #[arg(long)]
    pub long_lf: bool,
    /// Peak hold, peak and dip tracking, or neither (the app's P; default off).
    #[arg(long, value_enum)]
    pub peak: Option<PeakArg>,
    #[command(flatten)]
    pub live: NewLive,
}

/// `meas new spectrum`.
#[derive(Debug, Args)]
pub struct NewSpectrum {
    #[command(flatten)]
    pub name: NewName,
    /// Input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output opened as a
    /// source: `out6`, `pupu:out6`.
    #[arg(long)]
    pub input: Option<InputChannel>,
    /// FFT length: a power of two, 64 … 65536 samples (not with `--resolution multi`).
    #[arg(long, default_value = "65536samples")]
    pub fft: SampleCount,
    /// `multi` or `multi:1/N` instead of one `--fft`: six windows from 0.68 s at the lowest
    /// frequencies to 21 ms at the highest, on 1/N-octave columns (1/48 by default).
    #[arg(long, value_name = "multi[:1/N]")]
    pub resolution: Option<ResolutionArg>,
    /// Window.
    #[arg(long, value_enum, default_value = "hann")]
    pub window: WindowArg,
    /// `tone` (a sine reads its level) or `density` (per hertz: noise reads alike at any
    /// resolution); default tone for one FFT, density for `--resolution multi`.
    #[arg(long, value_enum)]
    pub level: Option<SpecLevelArg>,
    /// Averaging, on power (default off): `off`, `fifo:<frames>` (the mean of the last
    /// frames, a hop each), `exp:<time>` (exponential, e.g. `exp:2s`).
    #[arg(long, value_name = "AVG")]
    pub average: Option<SpecAveragingArg>,
    /// Display smoothing of power, 1/N octave (the level then no longer reads as tone
    /// level).
    #[arg(long, value_enum)]
    pub smooth: Option<FractionArg>,
    /// Peak hold, peak and dip tracking, or neither (the app's P; default off).
    #[arg(long, value_enum)]
    pub peak: Option<PeakArg>,
    #[command(flatten)]
    pub live: NewLive,
}

/// `meas new rta`.
#[derive(Debug, Args)]
pub struct NewRta {
    #[command(flatten)]
    pub name: NewName,
    /// Input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output opened as a
    /// source: `out6`, `pupu:out6`.
    #[arg(long)]
    pub input: Option<InputChannel>,
    /// Band fraction, 1/N octave.
    #[arg(long, value_enum, default_value = "3")]
    pub fraction: FractionArg,
    /// Lowest band.
    #[arg(long, default_value = "20hz")]
    pub from: Freq,
    /// Highest band.
    #[arg(long, default_value = "20khz")]
    pub to: Freq,
    /// Frequency weighting (default z).
    #[arg(long, value_enum)]
    pub weight: Option<WeightArg>,
    /// Averaging, on power (default off): `off`, `fifo:<frames>` (the mean of the last
    /// result intervals of about 1/60 s each), `exp:<time>` (exponential, e.g. `exp:2s`).
    #[arg(long, value_name = "AVG")]
    pub average: Option<SpecAveragingArg>,
    /// Peak hold, peak and dip tracking, or neither (the app's P; default off).
    #[arg(long, value_enum)]
    pub peak: Option<PeakArg>,
    #[command(flatten)]
    pub live: NewLive,
}

/// `meas new spl`.
#[derive(Debug, Args)]
pub struct NewSpl {
    #[command(flatten)]
    pub name: NewName,
    /// Input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`.
    #[arg(long)]
    pub input: Option<InputChannel>,
    /// Frequency weighting (default z), of the level and its Leq windows.
    #[arg(long, value_enum)]
    pub weight: Option<WeightArg>,
    /// Time weighting.
    #[arg(long, value_enum, default_value = "fast")]
    pub time: TimeWeightArg,
    #[command(flatten)]
    pub live: NewLive,
}

/// `meas new sweep`.
#[derive(Debug, Args)]
pub struct NewSweep {
    #[command(flatten)]
    pub name: NewName,
    /// Reference input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output
    /// opened as a source: `out6`, `pupu:out6`.
    #[arg(long = "ref")]
    pub reference: Option<InputChannel>,
    /// Measurement inputs, e.g. `1,3` (each its own trace). Another rig's input in the
    /// stream: `RIG:N`, e.g. `1,ketunkolo:2`.
    #[arg(long = "meas", value_name = "INS")]
    pub measurement: Option<InputChannels>,
    /// Inputs no output drives, e.g. `6` or `pupu:6`: each is read as crosstalk re the one
    /// measurement input, a curve on its trace, not a trace of its own.
    #[arg(long, value_name = "INS")]
    pub crosstalk: Option<InputChannels>,
    /// Outputs playing it, the speaker's and the loopback's, e.g. `1,2`.
    #[arg(long = "out", value_name = "OUTS")]
    pub outputs: Option<Channels>,
    /// Level, e.g. `-20dbfs`: 0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB
    /// below full scale; noise has the RMS of that sine. Several, comma-separated
    /// (`-40dbfs,-30dbfs`, at most 16): one run plays each in the order typed, a trace per
    /// level. Required: nothing is ever emitted at a default level.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_delimiter = ',',
        value_name = "LEVELS"
    )]
    pub level: Option<Vec<LevelDbfs>>,
    /// Start frequency.
    #[arg(long, default_value = "20hz")]
    pub from: Freq,
    /// End frequency.
    #[arg(long, default_value = "20khz")]
    pub to: Freq,
    /// Duration (default 3 s).
    #[arg(long, value_name = "TIME")]
    pub duration: Option<Time>,
    /// Sweeps played and averaged per run (1 … 8, default 1).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=8))]
    pub repeats: Option<u8>,
    /// Gate the linear response this long after the arrival.
    #[arg(long, value_name = "TIME")]
    pub gate: Option<Time>,
    /// Silence recorded after each sweep (at most 20 s).
    #[arg(long, value_name = "TIME")]
    pub tail: Option<Time>,
    /// LF harmonics (default standard); fine: finer low-frequency harmonics, a higher floor
    /// there, a longer silence after the sweep.
    #[arg(long, value_enum)]
    pub lf_harmonics: Option<LfHarmonicsArg>,
    /// Resolution, the points per octave stored, `1/12`, `1/24`, `1/48` (default) or
    /// `1/96`. Not smoothing: a finer resolution adds columns, and below a frequency set by
    /// the analysis window they are interpolation, not detail (the plot marks where).
    #[arg(long, value_name = "1/N")]
    pub resolution: Option<ResolutionArg>,
}

/// `meas new dynamics`.
#[derive(Debug, Args)]
pub struct NewDynamics {
    #[command(flatten)]
    pub name: NewName,
    /// Reference input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output
    /// opened as a source: `out6`, `pupu:out6`.
    #[arg(long = "ref")]
    pub reference: Option<InputChannel>,
    /// Measurement inputs, e.g. `1,3`. Another rig's input in the stream: `RIG:N`, e.g.
    /// `1,ketunkolo:2`.
    #[arg(long = "meas", value_name = "INS")]
    pub measurement: Option<InputChannels>,
    /// Outputs playing it, e.g. `1,2`.
    #[arg(long = "out", value_name = "OUTS")]
    pub outputs: Option<Channels>,
    /// The carrier, e.g. `1khz` (snapped to a whole-sample period at run time).
    #[arg(long, value_name = "FREQ")]
    pub carrier: Option<Freq>,
    /// Where each burst starts in the carrier's cycle (default zero).
    #[arg(long, value_enum)]
    pub onset: Option<OnsetArg>,
    /// The rest level, below the processor's threshold. Level, e.g. `-20dbfs`: 0 dBFS is a
    /// full-scale sine, so a sine at −20 dBFS peaks 20 dB below full scale; noise has the RMS
    /// of that sine. Required: nothing is ever emitted at a default level.
    #[arg(long, allow_hyphen_values = true, value_name = "LEVEL")]
    pub pilot: Option<LevelDbfs>,
    /// Burst levels, e.g. `-8dbfs,-5dbfs,0dbfs` (at most 8, each above the pilot).
    #[arg(
        long,
        allow_hyphen_values = true,
        value_delimiter = ',',
        value_name = "LEVELS"
    )]
    pub bursts: Option<Vec<LevelDbfs>>,
    /// Burst lengths, e.g. `10ms,100ms,1s` (at most 16, each ≤ 10 s and at least 3 carrier
    /// periods; default those of 1, 3, 10, 30, 100, 300 ms, 1, 3, 10 s that last 3 carrier
    /// periods: 3 ms … 10 s at 1 kHz).
    #[arg(long, value_delimiter = ',', value_name = "TIMES")]
    pub durations: Option<Vec<Time>>,
    /// The longest rest after a burst, 2 … 30 s (default 30 s).
    #[arg(long, value_name = "TIME")]
    pub rest_max: Option<Time>,
}

/// `meas new steps`.
#[derive(Debug, Args)]
pub struct NewSteps {
    #[command(flatten)]
    pub name: NewName,
    /// Reference input. Another rig's input in the stream: `RIG:N`, e.g. `ketunkolo:2`; an output
    /// opened as a source: `out6`, `pupu:out6`.
    #[arg(long = "ref")]
    pub reference: Option<InputChannel>,
    /// Measured inputs, e.g. `1,3` (at most 8). Another rig's input in the stream: `RIG:N`,
    /// e.g. `1,ketunkolo:2`.
    #[arg(long = "meas", value_name = "INS")]
    pub measurement: Option<InputChannels>,
    /// Outputs playing it, e.g. `1,2`.
    #[arg(long = "out", value_name = "OUTS")]
    pub outputs: Option<Channels>,
    /// Frequencies, e.g. `1khz` or `100hz,1khz,10khz` (at most 8; each snapped to a bin of
    /// the analysis at run time).
    #[arg(long = "freq", value_delimiter = ',', value_name = "FREQS")]
    pub frequencies: Option<Vec<Freq>>,
    /// Levels played at each frequency in this order, e.g. `-40dbfs,-30dbfs,-20dbfs`
    /// (2 … 32). 0 dBFS is a full-scale sine. Required: nothing is ever emitted at a
    /// default level, and every level is checked against the maximum before the run plays.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_delimiter = ',',
        value_name = "LEVELS"
    )]
    pub levels: Option<Vec<LevelDbfs>>,
    /// How long each step is read, 0.5 … 30 s (default 2 s); longer reads lower floors.
    #[arg(long, value_name = "TIME")]
    pub dwell: Option<Time>,
}
