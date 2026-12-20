//! `ac2 ir …`, `ac2 rec …` and `ac2 sweep …`.

use clap::{Args, Subcommand, ValueEnum};

use super::{LfHarmonicsArg, MeasRef, ResolutionArg};
use ac2_scene::unit_text::{
    ByteSize, Channels, Freq, InputChannel, InputChannels, LevelDbfs, Time,
};

/// `ir …`.
#[derive(Debug, Subcommand)]
pub enum IrCmd {
    /// Play a synchronised sweep in the foreground (Enter plays, or at once with `--now`;
    /// Esc/Ctrl-C stops), record
    /// the reference and the mic, and store a sweep trace with harmonic distortion H2 … H5
    /// and THD vs frequency, and the room parameters (ISO 3382-1) of its impulse response;
    /// prints a summary.
    Capture(Box<IrCaptureArgs>),
    /// Room parameters (ISO 3382-1: EDT, T20, T30, C50, C80, D50) of a stored sweep trace,
    /// per octave band (or one-third octave) and broadband.
    Metrics(IrMetricsArgs),
}

/// `ir metrics`.
#[derive(Debug, Args)]
pub struct IrMetricsArgs {
    /// Sweep trace id or name.
    pub trace: MeasRef,
    /// One-third-octave bands instead of octave bands.
    #[arg(long)]
    pub third: bool,
}

/// `rec …`.
#[derive(Debug, Subcommand)]
pub enum RecCmd {
    /// Start recording inputs of the open stream (f32 WAV + JSON sidecar on the daemon
    /// host); it runs until `rec stop`, its time or size limit, or the stream closes.
    Start(RecStartArgs),
    /// Stop the recording and finalise its file.
    Stop,
    /// The recording in progress, or the last one.
    Status,
    /// Recordings in the daemon's recording directory.
    List,
    /// Delete a recording (its audio and sidecar): a name, or locally a path to either of
    /// its files. Not the one being recorded or replayed.
    Delete {
        /// Recording name or path.
        recording: String,
    },
    /// Turn a WAV from elsewhere (a recorder's 16-, 24- or 32-bit PCM or float file) into a
    /// recording `stream replay` plays; written on this computer, no daemon needed.
    Import(RecImportArgs),
}

/// `rec import`.
#[derive(Debug, Args)]
pub struct RecImportArgs {
    /// The WAV file.
    pub file: std::path::PathBuf,
    /// Recording name (default: the file's name without its extension).
    #[arg(long)]
    pub name: Option<String>,
    /// Directory to write it to (default: the WAV's own directory; for a local daemon's
    /// `rec list`, its recording directory).
    #[arg(long, value_name = "DIR")]
    pub dir: Option<std::path::PathBuf>,
}

/// `rec start`.
#[derive(Debug, Args)]
pub struct RecStartArgs {
    /// Inputs to record, e.g. `1,2` or `1,ketunkolo:2` (another rig's input in the stream:
    /// `RIG:N`; default: every input of the stream).
    #[arg(long = "in", value_name = "CHANNELS")]
    pub inputs: Option<InputChannels>,
    /// File name (default `rec-<UTC date and time>`); an existing recording is never
    /// replaced.
    #[arg(long)]
    pub name: Option<String>,
    /// Stop by itself after this much audio, e.g. `10min`, `1h`; required.
    #[arg(long, value_name = "TIME")]
    pub max: Time,
    /// … or once the file reaches this size, e.g. `2GB`.
    #[arg(long, value_name = "SIZE")]
    pub max_size: Option<ByteSize>,
}

/// `ir capture`.
#[derive(Debug, Args)]
pub struct IrCaptureArgs {
    /// Reference (loopback) input, e.g. `2`. Another rig's input in the stream: `RIG:N`, e.g.
    /// `ketunkolo:2`; an output opened as a source: `out6`, `pupu:out6`.
    #[arg(
        long = "ref",
        value_name = "IN",
        required_unless_present = "meas",
        conflicts_with = "meas",
        requires = "mic"
    )]
    pub reference: Option<InputChannel>,
    /// Measurement (mic) inputs, e.g. `1` or `1,3`: one play records each into its own
    /// trace. Another rig's input in the stream: `RIG:N`, e.g. `1,ketunkolo:2`.
    #[arg(long, value_name = "INS", requires = "reference")]
    pub mic: Option<InputChannels>,
    /// Inputs no output drives, e.g. `6` or `pupu:6`: each is read as crosstalk re the one
    /// mic input, a curve on its trace, not a trace of its own.
    #[arg(long, value_name = "INS")]
    pub crosstalk: Option<InputChannels>,
    /// Take both inputs from this transfer measurement instead.
    #[arg(long, value_name = "MEAS")]
    pub meas: Option<MeasRef>,
    /// Outputs playing the sweep: the speaker's and the loopback's, e.g. `1,2`.
    #[arg(long = "out", value_name = "OUTS")]
    pub outputs: Channels,
    /// Level, e.g. `-20dbfs`: 0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB
    /// below full scale; noise has the RMS of that sine. Several, comma-separated
    /// (`-40dbfs,-30dbfs`, at most 16): one run plays each in the order typed, a trace per
    /// level. Required: nothing is ever emitted at a default level.
    #[arg(
        long,
        required = true,
        allow_hyphen_values = true,
        value_delimiter = ',',
        value_name = "LEVELS"
    )]
    pub level: Vec<LevelDbfs>,
    /// Start frequency.
    #[arg(long, default_value = "20hz")]
    pub from: Freq,
    /// End frequency.
    #[arg(long, default_value = "20khz")]
    pub to: Freq,
    /// Sweep duration (rounded so the harmonics stay in phase); longer sweeps resolve lower
    /// frequencies and lower the noise floor.
    #[arg(long, default_value = "3s")]
    pub duration: Time,
    /// Sweeps played and averaged (1 … 8): each doubling lowers the noise floor by 3 dB.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=8))]
    pub repeats: u8,
    /// Gate the linear response this long after the arrival (e.g. `5ms` for the free-field
    /// response); default: the whole response.
    #[arg(long, value_name = "TIME")]
    pub gate: Option<Time>,
    /// Silence recorded after each sweep (the room's decay and its noise; the room
    /// parameters are computed up to its end), e.g. `3s` for a hall; default: 1 s (or
    /// what the sweep needs), at most 20 s.
    #[arg(long, value_name = "TIME")]
    pub tail: Option<Time>,
    /// LF harmonics: `fine` gives finer low-frequency harmonics (sub and LF distortion), a
    /// higher floor there and a longer silence after the sweep.
    #[arg(long, value_enum, default_value_t = LfHarmonicsArg::Standard)]
    pub lf_harmonics: LfHarmonicsArg,
    /// Resolution of the stored run, points per octave: `1/12`, `1/24`, `1/48`, `1/96`.
    #[arg(long, value_name = "1/N", default_value = "1/48")]
    pub resolution: ResolutionArg,
    /// Name of the stored run (default: `Run <number>`).
    #[arg(long)]
    pub name: Option<String>,
    /// Play at once; no keys are read and end of input does not stop it. Ctrl-C, SIGTERM or
    /// `ac2 gen stop` end it sooner (the run is discarded).
    #[arg(long)]
    pub now: bool,
}

/// `sweep …`.
#[derive(Debug, Subcommand)]
pub enum SweepCmd {
    /// Run a sweep measurement in the foreground with its settings (Enter plays, or at once
    /// with `--now`; Esc/Ctrl-C stops); the run is stored as a sweep trace under it, and a
    /// summary printed.
    Run(SweepRunArgs),
}

/// `sweep run`.
#[derive(Debug, Args)]
pub struct SweepRunArgs {
    /// The sweep measurement, by id or name.
    pub meas: MeasRef,
    /// Name of the stored run (default: `Run <number>`).
    #[arg(long)]
    pub name: Option<String>,
    /// Play at once; no keys are read and end of input does not stop it. Ctrl-C, SIGTERM or
    /// `ac2 gen stop` end it sooner (the run is discarded).
    #[arg(long)]
    pub now: bool,
}

/// Trace averaging method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AverageArg {
    /// RMS magnitude; phase of the complex mean.
    Power,
    /// Complex mean.
    Complex,
    /// Coherence-weighted complex mean.
    Coherence,
}

/// Import file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ImportFormatArg {
    /// A WAV impulse response when the file is WAV; ac2 CSV when it starts with its
    /// header; analyzer text otherwise.
    Auto,
    /// ac2 CSV only.
    Ac2,
    /// Analyzer text (REW, Smaart, … exports).
    Text,
    /// Impulse response, WAV / RF64.
    Wav,
}
