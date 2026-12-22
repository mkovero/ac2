//! The commands that commit one measurement, answered with the measurement as committed: its
//! `edit_rev` is the base of the next edit of it, which the mirror may not hold yet.

use ac2_client::{Client, ClientError};
use ac2_proto::model::Measurement;
use ac2_proto::units::MeasId;
use ac2_proto::{Command, ErrorCode, ErrorDetail, ReplyBody};

use super::missed::{Miss, Said};
use super::{ConnEvent, Out, Request};

/// The measurement `cmd` commits, when it is one of the commands that commit a measurement
/// and answer with it.
pub fn target(cmd: &Command) -> Option<MeasId> {
    match cmd {
        Command::MeasUpdate { meas, .. }
        | Command::MeasColour { meas, .. }
        | Command::MeasOffset { meas, .. }
        | Command::MeasPolarity(ac2_proto::MeasPolarityArgs { meas, .. })
        | Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs { meas, .. })
        | Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs { meas, .. })
        | Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas, .. })
        | Command::MeasLayout { meas, .. }
        | Command::MeasEq { meas, .. }
        | Command::MeasStart { meas }
        | Command::MeasStop { meas } => Some(*meas),
        _ => None,
    }
}

/// Why a measurement edit was not applied.
#[derive(Clone, Debug, PartialEq)]
pub enum MeasRefusal {
    /// Made on an `edit_rev` another commit has moved: its configuration changed meanwhile.
    Stale(String),
    /// Another `conflict` (an EQ set's rev moved).
    Conflict(String),
    /// Any other failure, the daemon's or the transport's words.
    Failed(String),
}

impl MeasRefusal {
    fn of(e: &ClientError) -> Self {
        match e {
            ClientError::Daemon(p) if matches!(p.detail, Some(ErrorDetail::StaleMeas { .. })) => {
                Self::Stale(e.to_string())
            }
            _ if e.code() == Some(ErrorCode::Conflict) => Self::Conflict(e.to_string()),
            _ => Self::Failed(e.to_string()),
        }
    }
}

/// Sends `cmd`, an edit of `meas`, now and answers with [`ConnEvent::MeasEdited`]: sent
/// before its reply is awaited, as the next edit of the chain is made on this one.
pub(super) fn send(
    client: &Client,
    meas: MeasId,
    cmd: Command,
    what: String,
    link: u64,
    out: &Out,
) {
    let said = Said::of(&Request::Call {
        cmd: cmd.clone(),
        what: what.clone(),
    });
    let sent = match client.send_warned(cmd) {
        Ok(sent) => sent,
        Err(e) => {
            let result = Err(MeasRefusal::of(&e));
            out.send(ConnEvent::MeasEdited {
                meas,
                what: said.when(Miss::NotDone),
                link,
                result,
            });
            return;
        }
    };
    let o = out.clone();
    tokio::spawn(async move {
        let (what, result) = match sent.reply().await {
            Ok((body, warnings)) => {
                if !warnings.is_empty() {
                    o.send(ConnEvent::Warnings(warnings));
                }
                let m = match body {
                    ReplyBody::Measurement(m) => Some(Box::new(m)),
                    _ => None,
                };
                (what, Ok(m))
            }
            Err(e) => (said.when(Miss::of_sent(&e)), Err(MeasRefusal::of(&e))),
        };
        o.send(ConnEvent::MeasEdited {
            meas,
            what,
            link,
            result,
        });
    });
}

/// The answer to an edit that could not be sent.
pub(super) fn not_connected(meas: MeasId, what: String, link: u64) -> ConnEvent {
    ConnEvent::MeasEdited {
        meas,
        what,
        link,
        result: Err(MeasRefusal::Failed("not connected".into())),
    }
}

/// The measurement in an answer, for the reducer.
pub type Edited = Result<Option<Box<Measurement>>, MeasRefusal>;
