//! A change of the max level as the app reports it: refused, unconfirmed or done, by where
//! in the call it ended.

use ac2_client::{Asked, ClientError};
use ac2_proto::model::Generator;
use ac2_scene::rig;

use super::ConnEvent;

/// Where a max level change ended.
pub(super) enum Outcome {
    /// It ended before the command was sent (the state before it could not be read).
    NotSent(ClientError),
    /// The command was sent and did not come back as done.
    Sent(ClientError),
    /// The daemon applied it.
    Done {
        before: Box<Generator>,
        now: Box<Generator>,
    },
}

/// The toast a max level change ends in. A daemon's refusal or a failure before the send
/// reads as not changed; a lost answer claims neither outcome, and the row shows the level
/// of the next state. `level_key`: the key that sets the stimulus level, named after a
/// raise.
pub(super) fn reply(outcome: Outcome, level_key: &str) -> ConnEvent {
    let not_changed = |e: ClientError| ConnEvent::Reply {
        what: rig::MAX_LEVEL_NOT_CHANGED.into(),
        result: Err(e.to_string()),
    };
    match outcome {
        Outcome::NotSent(e) => not_changed(e),
        Outcome::Sent(e) if refused_or_unsent(&e) => not_changed(e),
        Outcome::Sent(e) => ConnEvent::Reply {
            what: rig::MAX_LEVEL_NOT_CONFIRMED.into(),
            result: Err(rig::max_level_not_confirmed(&e.to_string())),
        },
        Outcome::Done { before, now } => ConnEvent::Reply {
            what: ac2_scene::stim_rows::max_changed(
                before.max_level,
                now.max_level,
                rig::max_level_stopped(&before, &now),
                level_key,
            ),
            result: Ok(()),
        },
    }
}

/// The daemon answered with a refusal, or the command never left this client.
fn refused_or_unsent(e: &ClientError) -> bool {
    e.code().is_some()
        || matches!(
            e,
            ClientError::Closed
                | ClientError::Encode(_)
                | ClientError::Timeout {
                    asked: Asked::NotSent,
                    ..
                }
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::units::Dbfs;
    use ac2_proto::{ErrorCode, ProtoError};

    fn text(ev: ConnEvent) -> (String, Result<(), String>) {
        match ev {
            ConnEvent::Reply { what, result } => (what, result),
            _ => panic!("a reply"),
        }
    }

    /// Refused by the daemon, or not sent: not changed, with the daemon's words.
    #[test]
    fn a_refusal_reads_as_not_changed() {
        let e = ClientError::Daemon(ProtoError {
            code: ErrorCode::Refused,
            msg: "stop the stimulus first".into(),
            detail: None,
        });
        let (what, r) = text(reply(Outcome::Sent(e), "L"));
        assert_eq!(what, "max level not changed");
        assert_eq!(r, Err("refused: stop the stimulus first".into()));
        let (what, _) = text(reply(Outcome::NotSent(ClientError::Closed), "L"));
        assert_eq!(what, "max level not changed");
    }

    /// A lost answer after the send claims neither outcome and says where to look.
    #[test]
    fn a_lost_answer_is_not_confirmed() {
        let e = ClientError::Timeout {
            op: "gen.max_level",
            attempts: 3,
            asked: Asked::Act,
        };
        let (what, r) = text(reply(Outcome::Sent(e), "L"));
        assert_eq!(what, "max level change not confirmed");
        assert_eq!(
            r,
            Err(
                "daemon did not answer `gen.max_level` (3 attempts); it may still be done — \
                 check the max level in Settings › Audio I/O or with ac2 gen max-level"
                    .into()
            )
        );
        assert!(!what.contains("not changed"));
    }

    /// Done: which way it went, what it stopped, and after a raise the key that uses it.
    #[test]
    fn a_done_change_says_what_happened() {
        let mut before = ac2_proto::samples::state().generator;
        before.max_level = Dbfs(-20.0);
        let done = |to: f64, stop: bool| {
            let mut now = before.clone();
            now.max_level = Dbfs(to);
            if stop {
                now.generators.clear();
            }
            text(reply(
                Outcome::Done {
                    before: Box::new(before.clone()),
                    now: Box::new(now),
                },
                "L",
            ))
        };
        assert!(before.armed_or_firing(), "a stimulus to stop");
        assert_eq!(
            done(-30.0, true),
            (
                "max level lowered to −30.0 dBFS; the stimulus above it was stopped".into(),
                Ok(())
            )
        );
        assert_eq!(
            done(-30.0, false).0,
            "max level lowered to −30.0 dBFS",
            "a stimulus below it plays on"
        );
        assert_eq!(
            done(-10.0, false).0,
            "max level raised to −10.0 dBFS · L sets the stimulus level"
        );
    }
}
