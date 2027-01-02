//! Typed ac2 protocol: commands, replies, state entities, events, data frames, topics and
//! the protocol version. Transport-agnostic: bytes in, bytes out; no socket code here.
//!
//! Normative description: `docs/protocol.md`. Every ctrl and event message is msgpack with
//! named fields; data frames are `[topic][msgpack header ++ deflated arrays]`, keyframes and
//! deltas against the frame before.
#![forbid(unsafe_code)]

pub mod cal;
pub mod ctrl;
pub mod event;
pub mod flow;
pub mod frame;
pub mod grid;
pub mod model;
mod packing;
pub mod printable;
#[cfg(feature = "samples")]
pub mod samples;
pub mod spl_log;
pub mod topic;
pub mod units;

/// The one protocol version this build speaks. Peers on any other version are refused
/// (`version_mismatch`); there is no negotiation and no fallback.
pub const PROTO_VERSION: u16 = 162;

pub use ctrl::{
    CalCurveImportArgs, CalSplElectricalArgs, Command, CtrlError, DelayFindArgs, DelayInsertArgs,
    DelayNudgeArgs, DelaySetArgs, DelayTrackArgs, DynamicsEnvelopeArgs, DynamicsRunArgs, Envelope,
    ErrorCode, ErrorDetail, GenArmArgs, GenMaxLevelArgs, GenSettingsArgs, ImportProblem,
    LevelStepsRunArgs, MAX_CTRL_BYTES, MeasCoherenceMaskArgs, MeasHoldClearArgs,
    MeasPhaseReferenceArgs, MeasPolarityArgs, MeasVisibleArgs, MicCurveFileReason,
    OutputSourceRefusal, ProtoError, Reply, ReplyBody, Request, SimFitArgs, SimMapArgs, SimRunArgs,
    SourceNotCaptured, SplBandHistoryGetArgs, SplBandLogGetArgs, SweepRunArgs, TraceImportArgs,
    TraceTargetArgs, WalkCaptureArgs, WalkDeleteArgs, WalkGotoArgs, WalkNewArgs, WalkRedoArgs,
    WalkSkipArgs, WalkSwapArgs, WalkUpdateArgs, Warning, Welcome, decode_reply, decode_request,
    encode_reply, encode_request, op_allowed, peek_envelope, peek_id, peek_op,
};
pub use event::{
    Change, Event, EventError, Patch, SnapshotTransfer, StateSnapshot, decode_event,
    decode_snapshot, encode_event, encode_snapshot,
};
pub use flow::{
    DataRefusal, DataRequest, DataUp, FlowNotice, MAX_DATA_PART_BYTES, MAX_DATA_REQUEST_BYTES,
    TRANSPORT_SLACK_BYTES, decode_data_request, decode_notice, encode_data_request, encode_notice,
};
pub use frame::{
    CodedFrame, DataMessage, DecodeError, DeltaFrame, EncodeError, Form, Frame, FrameData,
    FrameHeader, FrameKind, FrameStamp, WireFrame, decode_data_message, decode_frame, decode_wire,
    encode_delta, encode_event_message, encode_frame, encode_key,
};
pub use grid::{BinColumns, GridDef, GridId};
pub use topic::{Stream, Subscription, Topic};
