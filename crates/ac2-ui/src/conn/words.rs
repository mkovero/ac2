//! What a call is called once it is refused: its toast names what it does as done ("TF 1
//! started"), which a refused one did not.

use ac2_client::ClientError;
use ac2_proto::Command;
use ac2_proto::model::MeasKind;

use super::Miss;

/// What a refused request's words begin with where they have no "not" of their own.
const NOT_DONE: &str = "not done: ";

/// `what`, a request's words once done, as they read when it was refused or not sent.
pub(crate) fn not_done(what: &str) -> String {
    format!("{NOT_DONE}{what}")
}

/// What the words of a request that was sent and never answered begin with.
const NOT_CONFIRMED: &str = "not confirmed: ";

/// `what`, a request's words once done, as they read when no answer to it came.
pub(crate) fn not_confirmed(what: &str) -> String {
    format!("{NOT_CONFIRMED}{what}")
}

/// `what` is said of a request no answer came to.
pub(crate) fn unconfirmed(what: &str) -> bool {
    what.starts_with(NOT_CONFIRMED)
}

/// The words a missed request was made with: the reducer knows its requests by them.
pub(crate) fn asked(what: &str) -> &str {
    what.strip_prefix(NOT_DONE)
        .or_else(|| what.strip_prefix(NOT_CONFIRMED))
        .unwrap_or(what)
}

/// The words of `what` that are `cmd`'s own: a stop's may go on with the stimulus it
/// stopped too, which is a call of its own, a hiding's with what holds once it is done.
pub(super) fn own_words<'a>(cmd: &Command, what: &'a str) -> &'a str {
    match cmd {
        Command::MeasStop { .. } => what
            .strip_suffix(crate::state::STIMULUS_STOPPED_TOO)
            .unwrap_or(what),
        Command::MeasVisible(_) => what
            .rfind(crate::state::KEEPS_MEASURING)
            .map_or(what, |at| &what[..at]),
        _ => what,
    }
}

/// `what`, `cmd`'s toast once done, as it reads when `cmd` was refused or not sent.
pub(super) fn refused_what(cmd: &Command, what: String) -> String {
    let done = match cmd {
        Command::MeasStart { .. } | Command::RecStart { .. } | Command::SplLogNew { .. } => {
            " started"
        }
        Command::MeasStop { .. } | Command::RecStop => " stopped",
        Command::StreamClose => " closed",
        Command::MeasVisible(a) if a.visible => " shown",
        Command::MeasVisible(_) => " hidden",
        _ => return not_done(&what),
    };
    match own_words(cmd, &what).strip_suffix(done) {
        Some(name) => format!("{name} not{done}"),
        None => not_done(&what),
    }
}

/// `said` is what a missed request made with the words `what`, ending in `done`, is called.
pub(crate) fn said_of(said: &str, what: &str, done: &str) -> bool {
    asked(said) == what
        || what
            .strip_suffix(done)
            .and_then(|name| said.strip_prefix(name))
            .and_then(|not| not.strip_prefix("not "))
            == Some(done)
}

/// As [`refused_what`], of opening the audio I/O.
pub(super) fn not_open(what: String) -> String {
    match what.strip_prefix("audio I/O open on ") {
        Some(device) => format!("audio I/O not open on {device}"),
        None => not_done(&what),
    }
}

/// `name`, a measurement made to run, as its creation reads once it runs.
pub(crate) fn made_started(name: &str) -> String {
    format!("{name} created and started")
}

const NOT_CREATED: &str = "not created";

/// The daemon's own words in `e` ([`not_started`]) when no measurement was left behind.
pub(crate) fn not_created(e: &str) -> Option<&str> {
    e.strip_prefix(NOT_CREATED)?.strip_prefix(": ")
}

/// Why a measurement made to run does not: its start missed (`how`, `e`), then its removal
/// (`undone`), which leaves none behind.
pub(super) fn not_started(how: Miss, undone: Result<(), Miss>, e: &ClientError) -> String {
    use Miss::{NoAnswer, NotDone};
    let state = match (how, undone) {
        (_, Ok(())) => NOT_CREATED,
        (NotDone, Err(NotDone)) => "created but not started",
        (NoAnswer, Err(NotDone)) => "created, its start not confirmed",
        (NotDone, Err(NoAnswer)) => "not started, its removal not confirmed",
        (NoAnswer, Err(NoAnswer)) => "neither its start nor its removal confirmed",
    };
    format!("{state}: {e}")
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
        let visible = |visible| Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas, visible });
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
                visible(false),
                "o5 hidden: it keeps measuring · A shows it",
                "o5 not hidden",
            ),
            (visible(false), "o5 hidden", "o5 not hidden"),
            (visible(true), "o5 shown", "o5 not shown"),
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
