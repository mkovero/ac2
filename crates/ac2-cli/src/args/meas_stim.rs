//! `meas new` / `meas set`: the stimulus a live measurement keeps (tf, spectrum, rta, spl).

use clap::{Args, ValueEnum};

use super::SlopeArg;
use ac2_scene::unit_text::{Channels, Freq, LevelDbfs, SampleCount};

/// The signal a live measurement is measured with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StimSignalArg {
    /// Pink noise.
    Pink,
    /// White noise.
    White,
    /// Periodic pink noise (`--stim-period`).
    PeriodicPink,
    /// Sine (`--stim-freq`).
    Sine,
}

/// The stimulus flags: kept with the measurement, played by nothing until a client arms
/// it (the app's Space). The level and outputs are required: there is no default level.
#[derive(Debug, Clone, Default, Args)]
pub struct StimArgs {
    /// tf, spectrum, rta, spl: the stimulus it is measured with.
    #[arg(long, value_enum, requires_all = ["stim_level", "stim_out"])]
    pub stim: Option<StimSignalArg>,
    /// Level, e.g. `-20dbfs`: 0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB
    /// below full scale; noise has the RMS of that sine. Required with `--stim`: nothing is ever
    /// emitted at a default level.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "DBFS",
        requires = "stim"
    )]
    pub stim_level: Option<LevelDbfs>,
    /// Stimulus outputs, e.g. `1,2` (required with `--stim`).
    #[arg(long, value_name = "CHANNELS", requires = "stim")]
    pub stim_out: Option<Channels>,
    /// Periodic pink's period, a power of two, e.g. `65536samples`.
    #[arg(long, value_name = "SAMPLES", requires = "stim")]
    pub stim_period: Option<SampleCount>,
    /// The sine's frequency, e.g. `1khz`.
    #[arg(long, value_name = "FREQ", requires = "stim")]
    pub stim_freq: Option<Freq>,
    /// The sine played as typed: its bin lock off (on by default, the daemon moving it
    /// onto a bin of the running spectra).
    #[arg(long, requires = "stim")]
    pub stim_as_typed: bool,
    /// High-pass corner of a noise, e.g. `30hz`.
    #[arg(long, value_name = "FREQ", requires = "stim")]
    pub stim_hp: Option<Freq>,
    /// Low-pass corner of a noise, e.g. `18khz`.
    #[arg(long, value_name = "FREQ", requires = "stim")]
    pub stim_lp: Option<Freq>,
    /// Band-limit slope, dB/octave (default 24).
    #[arg(long, value_enum, value_name = "SLOPE", requires = "stim")]
    pub stim_slope: Option<SlopeArg>,
}
