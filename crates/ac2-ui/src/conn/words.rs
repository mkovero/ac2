//! What a call is called once it is refused: its toast names what it does as done ("TF 1
//! started"), which a refused one did not.

use ac2_proto::Command;
use ac2_proto::model::MeasKind;

/// `what`, `cmd`'s toast once done, as it reads when `cmd` was refused or not sent. A call
/// that neither starts nor stops anything keeps its words: the reducer knows it by them.
pub(super) fn refused_what(cmd: &Command, what: String) -> String {
    let done = match cmd {
        Command::MeasStart { .. } | Command::RecStart { .. } | Command::SplLogNew { .. } => {
            " started"
        }
        Command::MeasStop { .. } | Command::RecStop => " stopped",
        Command::StreamClose => " closed",
        _ => return what,
    };
    // A stop's words may go on with the stimulus it stopped too, which is a call of its own.
    let own = what
        .strip_suffix(crate::state::STIMULUS_STOPPED_TOO)
        .unwrap_or(&what);
    match own.strip_suffix(done) {
        Some(name) => format!("{name} not{done}"),
        None => what,
    }
}

/// As [`refused_what`], of opening the audio I/O.
pub(super) fn not_open(what: String) -> String {
    match what.strip_prefix("audio I/O open on ") {
        Some(device) => format!("audio I/O not open on {device}"),
        None => what,
    }
}

/// A measurement made that plays nothing until its run: where Space arms it.
pub(super) fn made_waiting(name: &str, kind: &MeasKind) -> String {
    let pane = match kind {
        MeasKind::Dynamics { .. } => "Dynamics",
        _ => "Sweep / distortion",
    };
    format!("{name} created: Space on its {pane} pane arms a run")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::units::MeasId;

    /// Every start and stop refused says it did not happen; the stimulus that stopped with
    /// a measurement is not said to have.
    #[test]
    fn a_refused_start_or_stop_is_not_said_as_done() {
        let meas = MeasId(1);
        let request = ac2_proto::model::RecordRequest {
            inputs: vec![0],
            name: None,
            max_duration: ac2_proto::units::Seconds(1.0),
            max_bytes: None,
        };
        let stopped = format!("started stopped{}", crate::state::STIMULUS_STOPPED_TOO);
        for (cmd, what, refused) in [
            (Command::MeasStart { meas }, "o5 started", "o5 not started"),
            (Command::MeasStop { meas }, "o5 stopped", "o5 not stopped"),
            (Command::MeasStop { meas }, &stopped, "started not stopped"),
            (
                Command::RecStart { request },
                "recording started",
                "recording not started",
            ),
            (
                Command::RecStop,
                "recording stopped",
                "recording not stopped",
            ),
            (
                Command::SplLogNew { meas },
                "FOH: new SPL log started",
                "FOH: new SPL log not started",
            ),
            (
                Command::StreamClose,
                "audio I/O closed",
                "audio I/O not closed",
            ),
            (Command::MeasReset { meas }, "o5 started", "o5 started"),
        ] {
            assert_eq!(refused_what(&cmd, what.into()), refused);
        }
        assert_eq!(
            not_open("audio I/O open on Scarlett".into()),
            "audio I/O not open on Scarlett"
        );
    }

    #[test]
    fn a_measurement_that_waits_names_the_pane_it_opened_on() {
        let says = |m: ac2_proto::model::Measurement, pane: &str| {
            assert_eq!(
                made_waiting("X", &m.config.kind),
                format!("X created: Space on its {pane} pane arms a run")
            );
        };
        says(ac2_proto::samples::dynamics_measurement(), "Dynamics");
        says(
            ac2_proto::samples::level_steps_measurement(),
            "Sweep / distortion",
        );
    }
}
