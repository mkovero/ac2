//! Control channel: requests, commands, replies, errors and the version handshake.
//!
//! One msgpack map per ctrl message (named fields). Every ctrl message of every protocol
//! version is a map holding `v` (u16) and `id` (u64); that is the only layout fixed across
//! versions, and it is what [`peek_envelope`] reads before anything else, so a peer on
//! another version gets a typed refusal instead of a decode error.

mod command;
mod error;
mod reply;
mod warning;

pub use command::{
    CalCurveImportArgs, CalSplElectricalArgs, Command, DelayFindArgs, DelayInsertArgs,
    DelayNudgeArgs, DelaySetArgs, DelayTrackArgs, DynamicsEnvelopeArgs, DynamicsRunArgs,
    GenArmArgs, GenMaxLevelArgs, GenSettingsArgs, LevelStepsRunArgs, MeasCoherenceMaskArgs,
    MeasHoldClearArgs, MeasPhaseReferenceArgs, MeasPolarityArgs, MeasVisibleArgs, SimFitArgs,
    SimMapArgs, SimRunArgs, SplBandHistoryGetArgs, SplBandLogGetArgs, SweepRunArgs,
    TraceImportArgs, TraceTargetArgs, WalkCaptureArgs, WalkDeleteArgs, WalkGotoArgs, WalkNewArgs,
    WalkRedoArgs, WalkSkipArgs, WalkSwapArgs, WalkUpdateArgs, op_allowed,
};
pub use error::{
    ErrorCode, ErrorDetail, ImportProblem, MicCurveFileReason, OutputSourceRefusal, ProtoError,
};
pub use reply::{Reply, ReplyBody, Welcome};
pub use warning::{SourceNotCaptured, Warning};

use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::PROTO_VERSION;
use crate::units::RequestId;

/// Largest ctrl message accepted, bytes (trace import / export bodies included).
pub const MAX_CTRL_BYTES: usize = 4 << 20;

/// A ctrl request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Protocol version.
    pub v: u16,
    /// Request id; a retry reuses it: an acting command's retry gets the stored reply, a
    /// read's runs again ([`Command::is_read`]).
    pub id: RequestId,
    /// Command.
    pub cmd: Command,
}

impl Request {
    /// A request at this build's version.
    pub fn new(id: RequestId, cmd: Command) -> Self {
        Self {
            v: PROTO_VERSION,
            id,
            cmd,
        }
    }
}

/// The version-independent part of every ctrl message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Envelope {
    /// Version; `None` when absent (never defaulted).
    pub v: Option<u16>,
    /// Request id, if present.
    pub id: Option<RequestId>,
}

/// Ctrl decode failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CtrlError {
    /// Larger than [`MAX_CTRL_BYTES`]; `id`: the request id it carries, read anyway so the
    /// sender hears why instead of waiting out its retries (`None` when unreadable).
    #[error("ctrl message of {bytes} bytes exceeds the limit")]
    TooLarge {
        /// Size, bytes.
        bytes: usize,
        /// Its request id, when its envelope reads.
        id: Option<RequestId>,
    },
    /// No `v` field.
    #[error("ctrl message without protocol version")]
    MissingVersion,
    /// Another protocol version.
    #[error("protocol version {theirs}, this build speaks {ours}")]
    VersionMismatch {
        /// This build.
        ours: u16,
        /// The peer.
        theirs: u16,
    },
    /// Not valid msgpack of the expected shape.
    #[error("malformed ctrl message: {0}")]
    Malformed(String),
    /// Encoding failed.
    #[error("encode: {0}")]
    Encode(String),
}

/// Read `v` and `id` of any ctrl message without decoding the rest.
pub fn peek_envelope(b: &[u8]) -> Result<Envelope, CtrlError> {
    let env = rmp_serde::from_slice::<Envelope>(b);
    if b.len() > MAX_CTRL_BYTES {
        return Err(CtrlError::TooLarge {
            bytes: b.len(),
            id: env.ok().and_then(|e| e.id),
        });
    }
    env.map_err(|e| CtrlError::Malformed(e.to_string()))
}

/// The request id of a request cut short after its first fields, where every encoder puts
/// it, read without the rest.
pub fn peek_id(head: &[u8]) -> Option<RequestId> {
    /// Leaves the map at the id, so nothing past it needs to be there.
    struct UpToId<'f>(&'f mut Option<RequestId>);
    impl<'de> Visitor<'de> for UpToId<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a ctrl message")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
            while let Some(k) = m.next_key::<&str>()? {
                if k == "id" {
                    *self.0 = Some(m.next_value()?);
                    return Ok(());
                }
                m.next_value::<IgnoredAny>()?;
            }
            Ok(())
        }
    }
    let mut id = None;
    // The decoder calls a map left early an error; what was read stands.
    let _ = rmp_serde::Deserializer::from_read_ref(head).deserialize_map(UpToId(&mut id));
    id
}

/// The name (`op`) of a request's command, its arguments skipped, not decoded. `None` when
/// the message is not a request naming one.
pub fn peek_op(b: &[u8]) -> Option<&str> {
    #[derive(Deserialize)]
    struct Named<'a> {
        #[serde(borrow)]
        cmd: Op<'a>,
    }
    #[derive(Deserialize)]
    struct Op<'a> {
        op: &'a str,
    }
    rmp_serde::from_slice::<Named<'_>>(b).ok().map(|n| n.cmd.op)
}

pub(crate) fn check_version(b: &[u8]) -> Result<(), CtrlError> {
    match peek_envelope(b)?.v {
        None => Err(CtrlError::MissingVersion),
        Some(v) if v != PROTO_VERSION => Err(CtrlError::VersionMismatch {
            ours: PROTO_VERSION,
            theirs: v,
        }),
        Some(_) => Ok(()),
    }
}

fn encode<T: Serialize>(t: &T) -> Result<Vec<u8>, CtrlError> {
    rmp_serde::to_vec_named(t).map_err(|e| CtrlError::Encode(e.to_string()))
}

/// Encode a request.
pub fn encode_request(r: &Request) -> Result<Vec<u8>, CtrlError> {
    encode(r)
}

/// Decode a request; the version is checked before the body.
pub fn decode_request(b: &[u8]) -> Result<Request, CtrlError> {
    check_version(b)?;
    rmp_serde::from_slice(b).map_err(|e| CtrlError::Malformed(e.to_string()))
}

/// Encode a reply.
pub fn encode_reply(r: &Reply) -> Result<Vec<u8>, CtrlError> {
    encode(r)
}

/// Decode a reply; a reply at another version is [`CtrlError::VersionMismatch`].
pub fn decode_reply(b: &[u8]) -> Result<Reply, CtrlError> {
    check_version(b)?;
    rmp_serde::from_slice(b).map_err(|e| CtrlError::Malformed(e.to_string()))
}
