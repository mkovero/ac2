//! A change of the rig's bound as the app reports it: refused, unconfirmed or done, by
//! where in the call it ended.

use ac2_client::ClientError;
use ac2_proto::model::{Generator, State, Stream};
use ac2_scene::rig;

use super::ConnEvent;

/// Where a bound change ended.
pub(super) enum BoundOutcome {
    /// It ended before the command was sent (the state before it could not be read).
    NotSent(ClientError),
    /// The command was sent and did not come back as done.
    Sent(ClientError),
    /// The daemon applied it; `after` is the stream as read after it.
    Done {
        before: Box<State>,
        now: Box<Generator>,
        after: Result<Box<Stream>, ClientError>,
    },
}

/// The toast a bound change ends in. A daemon's refusal or a failure before the send
/// reads as not changed; a lost answer claims neither outcome, and the row shows the
/// bound of the next state.
pub(super) fn bound_reply(outcome: BoundOutcome) -> ConnEvent {
    let not_changed = |e: ClientError| ConnEvent::Reply {
        what: rig::BOUND_NOT_CHANGED.into(),
        result: Err(e.to_string()),
    };
    match outcome {
        BoundOutcome::NotSent(e) => not_changed(e),
        BoundOutcome::Sent(e) if refused_or_unsent(&e) => not_changed(e),
        BoundOutcome::Sent(e) => ConnEvent::Reply {
            what: rig::BOUND_NOT_CONFIRMED.into(),
            result: Err(rig::bound_not_confirmed(&e.to_string())),
        },
        BoundOutcome::Done { before, now, after } => {
            let done = match after {
                Ok(after) => rig::bound_after(&before, &now, &after),
                Err(e) => rig::BoundAfter {
                    reopen: Some(rig::bound_stream_unknown(&e.to_string())),
                    ..rig::bound_after(&before, &now, &before.stream)
                },
            };
            let (from, to) = (before.generator.ceiling_bound, now.ceiling_bound);
            ConnEvent::Reply {
                what: rig::bound_changed(from, to, &done),
                result: Ok(()),
            }
        }
    }
}

/// The daemon answered with a refusal, or the command never left this client.
fn refused_or_unsent(e: &ClientError) -> bool {
    e.code().is_some() || matches!(e, ClientError::Closed | ClientError::Encode(_))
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
        let (what, r) = text(bound_reply(BoundOutcome::Sent(e)));
        assert_eq!(what, "bound not changed");
        assert_eq!(r, Err("refused: stop the stimulus first".into()));
        let (what, _) = text(bound_reply(BoundOutcome::NotSent(ClientError::Closed)));
        assert_eq!(what, "bound not changed");
    }

    /// A lost answer after the send claims neither outcome and says where to look.
    #[test]
    fn a_lost_answer_is_not_confirmed() {
        let e = ClientError::Timeout {
            op: "gen.ceiling_bound",
            attempts: 3,
        };
        let (what, r) = text(bound_reply(BoundOutcome::Sent(e)));
        assert_eq!(what, "bound change not confirmed");
        assert_eq!(
            r,
            Err(
                "daemon did not answer `gen.ceiling_bound` (3 attempts) — check the bound in \
                 Settings › Audio I/O or with ac2 gen ceiling"
                    .into()
            )
        );
        assert!(!what.contains("not changed"));
    }

    /// Done, and the state after it unread: the change is still said, the stream unknown.
    #[test]
    fn a_done_change_without_the_state_after_it() {
        let before = ac2_proto::samples::state();
        let mut now = before.generator.clone();
        now.ceiling_bound = Dbfs(before.generator.ceiling_bound.0 + 4.0);
        let to = ac2_scene::format::dbfs(now.ceiling_bound.0);
        let after = Err(ClientError::Snapshot("cut short".into()));
        let (what, r) = text(bound_reply(BoundOutcome::Done {
            before: Box::new(before),
            now: Box::new(now),
            after,
        }));
        assert_eq!(r, Ok(()));
        assert!(what.starts_with(&format!("rig's bound raised to {to} until ac2d restarts")));
        assert!(
            what.ends_with("; audio I/O state unknown: state snapshot transfer: cut short"),
            "{what}"
        );
    }
}
