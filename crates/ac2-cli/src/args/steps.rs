//! `ac2 steps …`.

use clap::{Args, Subcommand};

use super::MeasRef;

/// `steps …`.
#[derive(Debug, Subcommand)]
pub enum StepsCmd {
    /// Run a level-steps measurement in the foreground with its settings (Enter plays, or at
    /// once with `--now`; Esc/Ctrl-C stops and keeps the steps finished); the run is stored
    /// as one level-steps trace under it, and its table printed.
    Run(StepsRunArgs),
}

/// `steps run`.
#[derive(Debug, Args)]
pub struct StepsRunArgs {
    /// The level-steps measurement, by id or name.
    pub meas: MeasRef,
    /// Name of the stored run (default: `Run <number>`).
    #[arg(long)]
    pub name: Option<String>,
    /// Print the reference's and the input's levels too (wider than a terminal), not only
    /// gain, THD, THD+N and clipping.
    #[arg(long)]
    pub wide: bool,
    /// Play at once; no keys are read and end of input does not stop it. Ctrl-C, SIGTERM or
    /// `ac2 gen stop` end it sooner (the steps finished are kept).
    #[arg(long)]
    pub now: bool,
}
