//! `ac2 tf …`.

use clap::{Args, Subcommand};

use super::{BandArg, MeasRef};
use ac2_scene::unit_text::Time;

/// `tf …`.
#[derive(Debug, Subcommand)]
pub enum TfCmd {
    /// Measure a transfer function in one command: play the measurement's stimulus, find and
    /// insert the first arrival, wait until the average is full, capture it as a trace, and
    /// stop the stimulus (also on an error, Ctrl-C or SIGTERM).
    Run(TfRunArgs),
}

/// `tf run`.
#[derive(Debug, Args)]
pub struct TfRunArgs {
    /// The transfer measurement, by id or name; it needs a stimulus (`ac2 meas set M --stim
    /// …`).
    pub meas: MeasRef,
    /// Name of the captured trace.
    #[arg(long)]
    pub name: String,
    /// Put it in slot 1 … 9 (taken from the trace holding it).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=9))]
    pub slot: Option<u8>,
    /// How long each wait lasts at most: for the audio the delay finder needs after the
    /// fire, and for a full average after the delay is inserted; then nothing is captured.
    #[arg(long, default_value = "2min", value_name = "TIMEOUT")]
    pub timeout: Time,
    /// The delay finder's band: full, mid, sub, auto, or edges like 80hz-800hz.
    #[arg(long, default_value = "auto")]
    pub band: BandArg,
}
