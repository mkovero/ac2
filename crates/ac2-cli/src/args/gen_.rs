//! `ac2 gen …`: generator signals and options.

use clap::{Args, Subcommand, ValueEnum};

use ac2_scene::unit_text::{Channels, Freq, LevelDbfs, SampleCount, Time};

use super::MeasRef;

/// `gen …`.
#[derive(Debug, Subcommand)]
pub enum GenCmd {
    /// Pink noise.
    Pink(GenOpts),
    /// White noise.
    White(GenOpts),
    /// Periodic pink noise.
    PeriodicPink {
        /// Period, a power of two, e.g. `65536samples`.
        #[arg(long)]
        period: SampleCount,
        /// Common options.
        #[command(flatten)]
        opts: GenOpts,
    },
    /// Sine.
    Sine {
        /// Frequency, e.g. `1khz`.
        #[arg(long)]
        freq: Freq,
        /// Play the frequency as typed. Without it the daemon plays the sine on the nearest
        /// FFT bin of the running spectra (the shortest FFT among them, whose bins are bins
        /// of every longer one), where no window leaks it into their THD+N, and moves it
        /// while it fires as spectra start and stop.
        #[arg(long)]
        as_typed: bool,
        /// Common options.
        #[command(flatten)]
        opts: GenOpts,
    },
    /// Arm a measurement's generator: its stored stimulus, or a sweep or dynamics
    /// measurement's run. Returns at once; the generator stays armed in the daemon with its
    /// outputs reserved until stopped (`ac2 gen stop M`).
    Arm {
        /// The measurement, by id or name.
        meas: MeasRef,
    },
    /// Fire a measurement's generator (armed first if it is not), and hold the foreground
    /// while it plays: a fired generator needs its client alive, so it fades back to armed
    /// when this command ends without stopping it (killed, or the connection lost). Keys:
    /// Enter holds (armed, silent) and fires again; Esc, q or Ctrl-C stop it. With `--for`
    /// or `--until-stopped` no keys are read. `--detach` returns at once instead.
    Fire {
        /// The measurement, by id or name.
        meas: MeasRef,
        /// How it is held.
        #[command(flatten)]
        hold: FireOpts,
    },
    /// Arm a measurement's generator and fire it from the keyboard: Enter fires and holds
    /// in turn; Esc, q or Ctrl-C stop it and leave every other generator as it is.
    Run {
        /// The measurement, by id or name.
        meas: MeasRef,
    },
    /// Fade out and disarm the generators of the measurements named (any client, no lease
    /// needed); with none named, every generator and a loopback detection's burst.
    Stop {
        /// Measurements, by id or name.
        meas: Vec<MeasRef>,
    },
    /// Every armed or firing generator: whose, what it plays, level, outputs, state.
    List,
    /// Show the system max level, or set it (any client). Lowering applies at once: a
    /// stimulus armed or playing above it is stopped. Raising needs `--yes` and nothing
    /// armed or playing; it never goes above the daemon's `--max-level` bound.
    Ceiling {
        /// New system max level, e.g. `-40dbfs`; without it the level in force is shown.
        #[arg(allow_hyphen_values = true, value_name = "DBFS")]
        level: Option<LevelDbfs>,
        /// Confirms a raise.
        #[arg(long)]
        yes: bool,
    },
    /// Show the bound of the system max level, or set it until the daemon restarts (any
    /// client); a restart returns to `--max-level`. The new bound is typed twice, the second
    /// time as `--confirm`. Raising it leaves the max level where it is (raise that with
    /// `gen ceiling`); lowering it below the max level lowers that too.
    Bound {
        /// New bound, e.g. `-10dbfs`, at most 0 dBFS; without it the bound is shown.
        #[arg(allow_hyphen_values = true, value_name = "DBFS", requires = "confirm")]
        level: Option<LevelDbfs>,
        /// The new bound again.
        #[arg(
            long,
            allow_hyphen_values = true,
            value_name = "DBFS",
            requires = "level"
        )]
        confirm: Option<LevelDbfs>,
    },
}

/// Butterworth slope of the noise band limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SlopeArg {
    /// 12 dB/octave.
    #[value(name = "12")]
    Db12,
    /// 24 dB/octave.
    #[value(name = "24")]
    Db24,
}

/// Options of every signal.
#[derive(Debug, Clone, Args)]
pub struct GenOpts {
    /// Output channels, e.g. `1,2`.
    #[arg(long = "out", value_name = "CHANNELS")]
    pub outputs: Channels,
    /// Level, e.g. `-20dbfs`: 0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB
    /// below full scale; noise has the RMS of that sine. Required: nothing is ever emitted at a
    /// default level.
    #[arg(long, allow_hyphen_values = true, value_name = "DBFS")]
    pub level: LevelDbfs,
    /// High-pass corner for noise, e.g. `30hz`.
    #[arg(long)]
    pub hp: Option<Freq>,
    /// Low-pass corner for noise, e.g. `18khz`.
    #[arg(long)]
    pub lp: Option<Freq>,
    /// Band-limit slope, dB/octave.
    #[arg(long, value_enum, default_value = "24")]
    pub slope: SlopeArg,
    /// Fire at once and stop after this long, e.g. `10s`, `500ms`, `2min`; no keys are
    /// read. Ctrl-C, SIGTERM or `ac2 gen stop` end it sooner.
    #[arg(
        long = "for",
        value_name = "DURATION",
        conflicts_with = "until_stopped"
    )]
    pub for_: Option<Time>,
    /// Fire at once and hold until Ctrl-C, SIGTERM, `ac2 gen stop` or a lost lease; no keys
    /// are read and end of input does not stop it.
    #[arg(long)]
    pub until_stopped: bool,
}

/// How `gen fire` holds the generator it fired.
#[derive(Debug, Clone, Args)]
pub struct FireOpts {
    /// Stop it after this long, e.g. `10s`, `2min`; no keys are read. Ctrl-C, SIGTERM or
    /// `ac2 gen stop` end it sooner. With `--detach` the daemon stops it at that time.
    #[arg(
        long = "for",
        value_name = "DURATION",
        conflicts_with = "until_stopped"
    )]
    pub for_: Option<Time>,
    /// Hold until Ctrl-C, SIGTERM, `ac2 gen stop` or a lost lease; no keys are read and end
    /// of input does not stop it.
    #[arg(long, conflicts_with = "detach")]
    pub until_stopped: bool,
    /// Return at once and leave the generator playing with no client attached. Without
    /// `--for` it plays until stopped (`ac2 gen stop M`, a chip in the app, a stream
    /// closing, a session load); with `--for` the daemon stops it at that time. A daemon
    /// restart never resumes it.
    #[arg(long)]
    pub detach: bool,
}
