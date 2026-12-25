//! The bar's refusals and toasts: why a setting cannot change now, and what a run or the
//! daemon said.

use ac2_proto::model::Signal;
use ac2_proto::units::Dbfs;

use super::{RunStop, level_text};
use crate::format;

/// Why the bar's settings cannot be changed now, said when a key asks for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locked {
    NotConnected,
    /// A run of any kind is armed or plays: what the bar shows is what it plays.
    Run,
    /// A run's view with nothing armed: the measurement's own settings.
    Sweep,
    /// A run of a list of levels: the measurement's dialog edits them.
    Levels,
    /// The outputs menu with no stream open: there are no outputs to list.
    NoStream,
    /// The second field of a signal that has none to type (a sweep).
    Nothing,
}

impl Locked {
    pub fn text(self) -> &'static str {
        match self {
            Locked::NotConnected => "not connected",
            Locked::Run => {
                "locked while a run is armed or plays: Esc stops it, then edit the measurement"
            }
            Locked::Sweep => "the measurement's settings: its dialog edits them",
            Locked::Levels => super::LEVELS_TIP,
            Locked::NoStream => "no audio I/O open: its outputs are listed once it is",
            Locked::Nothing => "nothing to type for this signal",
        }
    }
}

/// Unticking the last output: the stimulus plays somewhere or is not armed at all.
pub const LAST_OUTPUT: &str = "the stimulus needs an output: tick another first";

/// The sweep view with no sweep measurement.
pub const NO_SWEEP: &str = "Sweep · no sweep measurement";
/// The signal while a loopback detection's burst sounds.
pub const DETECTION: &str = "Loopback detection";

/// Enter with nothing armed.
pub const NOT_ARMED: &str = "not armed: Space arms first";

/// The toast once a dynamics run is armed: the bar names no run, so the toast does.
pub fn armed_dynamics_toast(plays: &str, name: &str) -> String {
    format!("armed: {plays} · Enter plays the run of {name} · Esc stops")
}

/// The toast once a sweep run plays: `sweep playing: 2 × 3.5 s · Esc stops (and discards
/// it)`.
pub fn sweep_started(repeats: u8, seconds: f64, stop: RunStop) -> String {
    format!(
        "sweep playing: {repeats} × {} s · {}",
        format::fixed(seconds, 1),
        stop.keys()
    )
}

/// The toast once a dynamics run plays.
pub fn dynamics_started(name: &str, longest_s: f64) -> String {
    format!(
        "dynamics run playing: {name} · at most {} · {}",
        format::duration(longest_s),
        RunStop::Discards.keys()
    )
}

/// The lease was lost: the daemon took the stimulus back (expired, taken over).
pub fn lease_lost(why: &str) -> String {
    format!("stimulus lease lost: {why}")
}

/// The daemon refused a stimulus request, or it could not be sent.
pub fn refused(why: &str) -> String {
    format!("stimulus: {why}")
}

/// A fire no answer came to: it may play.
pub fn fire_unconfirmed(why: &str) -> String {
    format!("not confirmed: stimulus fired: {why}")
}

/// A run no answer came to: it may play, or have played.
pub fn run_unconfirmed(why: &str) -> String {
    format!("not confirmed: run started: {why}")
}

/// A re-sweep asked for while this app's stop is on its way.
pub const RESWEEP_AFTER_STOP: &str =
    "stopping… arms the re-sweep once the stop is done (Esc cancels)";
/// The sweep has played and the daemon works out its result.
pub const SWEEP_ANALYSING: &str = "sweep recorded: analysing";

/// The sweep run failed in the daemon.
pub fn sweep_failed(why: &str) -> String {
    format!("sweep failed: {why}")
}

/// A run (`what`) ended by a stop, which is no fault, and by which one: `sweep stopped: the
/// stimulus was stopped`.
pub fn run_stopped(what: &str, why: &str) -> String {
    format!("{what} stopped: {why}")
}

/// What plays and where, for a dynamics run's toast: `sine 1000 Hz −14.0 dBFS → out 1`.
pub fn plays(signal: &Signal, level: Dbfs, outputs: &str) -> String {
    format!(
        "{} {} → {outputs}",
        crate::stimulus::signal_name(signal),
        level_text(level)
    )
}

/// An output ticked that another generator plays on: outputs are owned, never summed, so
/// it is refused, naming the output and its owner (`None`: an ad-hoc generator).
pub fn output_owned(output_label: &str, owner: Option<&str>) -> String {
    match owner {
        Some(n) => format!("{output_label} is {n}'s: stop it there first"),
        None => format!("{output_label} is an {}'s", super::ADHOC),
    }
}
