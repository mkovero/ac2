//! A request that did not come back as done, and what it is called then: refused or never
//! sent, it was not done; sent without an answer, nobody here knows.

use ac2_client::{Asked, Client, ClientError};
use ac2_proto::model::TraceMeta;
use ac2_proto::{Command, ReplyBody, Warning};

use super::Request;
use super::request::request_name;
use super::words;

/// Whether a request that did not come back as done is known not to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// The daemon refused it, or it was never sent.
    NotDone,
    /// Sent, and no answer to it came: it may have been done.
    NoAnswer,
}

/// The trace a capture stored, or how it missed and why.
pub type CaptureResult = Result<Box<TraceMeta>, (Miss, String)>;

impl Miss {
    /// Of a request that was given to the client and ended in `e`.
    pub(super) fn of_sent(e: &ClientError) -> Self {
        let unsent = matches!(
            e,
            ClientError::Timeout {
                asked: Asked::NotSent,
                ..
            }
        );
        if unsent || e.code().is_some() {
            Self::NotDone
        } else {
            Self::NoAnswer
        }
    }

    /// `what`, a request's name, as its miss reads: one that may have been done says so.
    pub(super) fn said(self, what: String) -> String {
        match self {
            Self::NotDone => what,
            Self::NoAnswer => words::not_confirmed(&what),
        }
    }
}

/// Why a request did not come back as done.
#[derive(Debug)]
pub(super) struct Missed {
    pub how: Miss,
    pub error: ClientError,
}

impl Missed {
    /// The request was sent and ended in `error`.
    pub(super) fn sent(error: ClientError) -> Self {
        Self {
            how: Miss::of_sent(&error),
            error,
        }
    }
}

/// `cmd` sent and its reply awaited, with whether it was sent at all when it fails.
pub(super) async fn ask(c: &Client, cmd: Command) -> Result<(ReplyBody, Vec<Warning>), Missed> {
    let sent = c.send_warned(cmd).map_err(|error| Missed {
        how: Miss::NotDone,
        error,
    })?;
    sent.reply().await.map_err(Missed::sent)
}

/// What a request is called once it did not come back as done.
#[derive(Clone, Debug)]
pub(super) struct Said {
    not_done: String,
    no_answer: String,
}

impl Said {
    pub(super) fn of(r: &Request) -> Self {
        let not_done = request_name(r);
        let no_answer = match r {
            Request::Call { cmd, what } => words::not_confirmed(words::own_words(cmd, what)),
            Request::Act { done, .. } => words::not_confirmed(done),
            Request::ServerCall { what, .. }
            | Request::OpenStream { what, .. }
            | Request::RemoteStream { what, .. } => words::not_confirmed(what),
            Request::MaxLevel { .. } => ac2_scene::rig::MAX_LEVEL_NOT_CONFIRMED.into(),
            // Named, with nothing said of whether it was done.
            _ => not_done.clone(),
        };
        Self {
            not_done,
            no_answer,
        }
    }

    pub(super) fn when(self, how: Miss) -> String {
        match how {
            Miss::NotDone => self.not_done,
            Miss::NoAnswer => self.no_answer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::{ErrorCode, ProtoError};

    #[test]
    fn a_request_sent_was_not_done_only_when_the_daemon_said_so() {
        let refused = ClientError::Daemon(ProtoError {
            code: ErrorCode::Refused,
            msg: "in use".into(),
            detail: None,
        });
        assert_eq!(Miss::of_sent(&refused), Miss::NotDone);
        // No connection took it, and none will.
        let unsent = ClientError::Timeout {
            op: "meas.start",
            attempts: 3,
            asked: Asked::NotSent,
        };
        assert_eq!(Miss::of_sent(&unsent), Miss::NotDone);
        let op = "meas.start";
        for lost in [
            ClientError::Timeout {
                op,
                attempts: 3,
                asked: Asked::Act,
            },
            ClientError::Restarted { op },
            ClientError::Silent {
                op,
                silent: std::time::Duration::from_secs(5),
            },
            // The link went while the answer was awaited.
            ClientError::Closed,
        ] {
            assert_eq!(Miss::of_sent(&lost), Miss::NoAnswer, "{lost}");
        }
    }

    /// Every command of the protocol, and every other request with words for its outcome.
    #[test]
    fn every_missed_request_says_not_done_or_not_confirmed() {
        let commands = ac2_proto::samples::commands();
        let config = commands
            .iter()
            .find_map(|c| match c {
                Command::StreamOpen { config } => Some(config.clone()),
                _ => None,
            })
            .expect("a stream to open");
        let words = ["Rack L deleted", "Rack L started", "Rack L: 12 ms"];
        for cmd in commands {
            for what in words {
                let r = Request::Call {
                    cmd: cmd.clone(),
                    what: what.into(),
                };
                let said = Said::of(&r);
                let (not, lost) = (said.clone().when(Miss::NotDone), said.when(Miss::NoAnswer));
                let op = cmd.name();
                assert!(
                    not == format!("not done: {what}") || not == "Rack L not started",
                    "{op}: {not}"
                );
                assert_eq!(lost, format!("not confirmed: {what}"), "{op}");
                assert_eq!(words::asked(&lost), what);
            }
        }
        let cmd = Command::StreamClose;
        let stopped = format!("TF 1 stopped{}", crate::state::STIMULUS_STOPPED_TOO);
        for (r, not, lost) in [
            (
                Request::Call {
                    cmd: Command::MeasStop {
                        meas: ac2_proto::units::MeasId(1),
                    },
                    what: stopped,
                },
                "TF 1 not stopped",
                "not confirmed: TF 1 stopped",
            ),
            (
                Request::ServerCall {
                    cmd: cmd.clone(),
                    what: "client a revoked".into(),
                    failed: "cannot revoke a".into(),
                },
                "cannot revoke a",
                "not confirmed: client a revoked",
            ),
            (
                Request::Act {
                    cmd,
                    done: "a paired".into(),
                    quiet: false,
                    failed: "a not paired".into(),
                },
                "a not paired",
                "not confirmed: a paired",
            ),
            (
                Request::OpenStream {
                    config: config.clone(),
                    inputs: Vec::new(),
                    pairs: Vec::new(),
                    what: "audio I/O open on a".into(),
                },
                "audio I/O not open on a",
                "not confirmed: audio I/O open on a",
            ),
            (
                Request::RemoteStream {
                    pair: None,
                    config,
                    what: "a added to the audio I/O".into(),
                },
                "not done: a added to the audio I/O",
                "not confirmed: a added to the audio I/O",
            ),
            (
                Request::MaxLevel {
                    args: ac2_proto::GenMaxLevelArgs {
                        max_level: ac2_proto::units::Dbfs(-6.0),
                        confirm: Some(ac2_proto::units::Dbfs(-6.0)),
                    },
                    level_key: "L".into(),
                },
                ac2_scene::rig::MAX_LEVEL_NOT_CHANGED,
                ac2_scene::rig::MAX_LEVEL_NOT_CONFIRMED,
            ),
        ] {
            let said = Said::of(&r);
            assert_eq!(said.clone().when(Miss::NotDone), not);
            assert_eq!(said.when(Miss::NoAnswer), lost);
        }
    }

    #[test]
    fn a_measurement_not_started_says_whether_it_is_still_there() {
        use Miss::{NoAnswer, NotDone};
        for (how, undone, says) in [
            (NotDone, Ok(()), "not created"),
            (NoAnswer, Ok(()), "not created"),
            (NotDone, Err(NotDone), "created but not started"),
            (NoAnswer, Err(NotDone), "created, its start not confirmed"),
            (
                NotDone,
                Err(NoAnswer),
                "not started, its removal not confirmed",
            ),
            (
                NoAnswer,
                Err(NoAnswer),
                "neither its start nor its removal confirmed",
            ),
        ] {
            let said = words::not_started(how, undone, &ClientError::Closed);
            assert_eq!(said, format!("{says}: {}", ClientError::Closed));
        }
    }
}
