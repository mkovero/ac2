//! What a call is called once it is refused: its toast names what it does as done ("TF 1
//! started"), which a refused one did not.

use ac2_proto::Command;
use ac2_proto::model::MeasKind;

/// What a refused request's words begin with where they have no "not" of their own.
const NOT_DONE: &str = "not done: ";

/// `what`, a request's words once done, as they read when it was refused or not sent.
pub(crate) fn not_done(what: &str) -> String {
    format!("{NOT_DONE}{what}")
}

/// The words a refused request was made with: the reducer knows its requests by them.
pub(crate) fn asked(what: &str) -> &str {
    what.strip_prefix(NOT_DONE).unwrap_or(what)
}

/// `what`, `cmd`'s toast once done, as it reads when `cmd` was refused or not sent.
pub(super) fn refused_what(cmd: &Command, what: String) -> String {
    let done = match cmd {
        Command::MeasStart { .. } | Command::RecStart { .. } | Command::SplLogNew { .. } => {
            " started"
        }
        Command::MeasStop { .. } | Command::RecStop => " stopped",
        Command::StreamClose => " closed",
        _ => return not_done(&what),
    };
    // A stop's words may go on with the stimulus it stopped too, which is a call of its own.
    let own = what
        .strip_suffix(crate::state::STIMULUS_STOPPED_TOO)
        .unwrap_or(&what);
    match own.strip_suffix(done) {
        Some(name) => format!("{name} not{done}"),
        None => not_done(&what),
    }
}

/// As [`refused_what`], of opening the audio I/O.
pub(super) fn not_open(what: String) -> String {
    match what.strip_prefix("audio I/O open on ") {
        Some(device) => format!("audio I/O not open on {device}"),
        None => not_done(&what),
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
            (
                Command::MeasReset { meas },
                "o5 started",
                "not done: o5 started",
            ),
        ] {
            assert_eq!(refused_what(&cmd, what.into()), refused);
        }
        assert_eq!(
            not_open("audio I/O open on Scarlett".into()),
            "audio I/O not open on Scarlett"
        );
    }

    /// Every command the protocol has, whatever the app calls it: refused, its words never
    /// read as done, and the reducer still finds the request they were made with.
    #[test]
    fn no_refused_command_reads_as_done() {
        for cmd in ac2_proto::samples::commands() {
            for what in ["Rack L deleted", "Rack L started", "Rack L: 12 ms"] {
                let said = refused_what(&cmd, what.into());
                assert!(
                    said == format!("not done: {what}") || said == "Rack L not started",
                    "{}: {said}",
                    cmd.name()
                );
                assert!(asked(&said) == what || said == "Rack L not started");
            }
        }
    }

    /// The other requests that carry words for a reply.
    #[test]
    fn no_other_refused_request_reads_as_done() {
        use crate::conn::Request;
        let cmd = Command::StreamClose;
        let config = ac2_proto::samples::commands()
            .into_iter()
            .find_map(|c| match c {
                Command::StreamOpen { config } => Some(config),
                _ => None,
            })
            .expect("a stream to open");
        for (r, said) in [
            (
                Request::ServerCall {
                    cmd: cmd.clone(),
                    what: "client a revoked".into(),
                    failed: "cannot revoke a".into(),
                },
                "cannot revoke a",
            ),
            (
                Request::Act {
                    cmd: cmd.clone(),
                    done: Some("a paired".into()),
                    failed: "a not paired".into(),
                },
                "a not paired",
            ),
            (
                Request::OpenStream {
                    config: config.clone(),
                    inputs: Vec::new(),
                    pairs: Default::default(),
                    what: "audio I/O open on a".into(),
                },
                "audio I/O not open on a",
            ),
            (
                Request::RemoteStream {
                    pair: None,
                    config,
                    what: "a added to the audio I/O".into(),
                },
                "not done: a added to the audio I/O",
            ),
            (
                Request::Call {
                    cmd,
                    what: "audio I/O closed".into(),
                },
                "audio I/O not closed",
            ),
        ] {
            assert_eq!(crate::conn::request::request_name(&r), said);
        }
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
