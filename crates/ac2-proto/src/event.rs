//! State events and snapshots (Q5).
//!
//! An event carries the full new value of one entity (or its deletion), so applying events
//! is assignment and a client can never mis-merge within an entity. Wire:
//! `{"rev": u64, "kind": "<entity>", "payload": …}`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{
    Autosave, CalEntry, CalKey, Clocks, Delay, DelayFinding, DynamicsRun, Generator, InputSetups,
    LineCalEntry, LineCalKey, MeasResult, Measurement, Mic, OutputSetup, PlanSpec, RecordingRun,
    RemoteState, Rig, ServerSummary, SimFitKept, SimState, SplLog, State, Stream, SweepRun,
    TimingStatus, TraceMeta, WalkState, WorkingSession,
};
use crate::units::{DaemonIncarnation, MeasId, Rev, StreamEpoch, TraceId, WalkId};

/// Largest event message accepted, bytes.
pub const MAX_EVENT_BYTES: usize = 1 << 20;

/// Full value of a keyed entity, or its deletion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Patch<T, K> {
    /// New full value.
    Set(T),
    /// Deleted; carries the key.
    Deleted(K),
}

/// What changed.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Stream (never deleted; closed is a value).
    Stream(Stream),
    /// A measurement.
    Measurement(Patch<Measurement, MeasId>),
    /// A transfer measurement's delay, keyed by the measurement.
    Delay(Patch<Delay, MeasId>),
    /// A transfer measurement's last delay finding, keyed by the measurement.
    DelayFinding(Patch<DelayFinding, MeasId>),
    /// A trace.
    Trace(Patch<TraceMeta, TraceId>),
    /// Generator, including every audited action.
    Generator(Generator),
    /// A sensitivity calibration.
    Calibration(Patch<CalEntry, CalKey>),
    /// A line calibration.
    LineCalibration(Patch<LineCalEntry, LineCalKey>),
    /// A mic of the mic library, keyed by name.
    Mic(Patch<Mic, String>),
    /// The whole input setup (kinds, mic names, active curves) and the pairs, sorted by
    /// channel.
    Inputs(InputSetups),
    /// Every output label of the rig, sorted by channel.
    Outputs(Vec<OutputSetup>),
    /// An SPL log.
    SplLog(Patch<SplLog, MeasId>),
    /// Timing monitor state.
    Timing(TimingStatus),
    /// The host's clocks (never deleted).
    Clocks(Clocks),
    /// Remote inputs: the paired rigs, the stream's remote rigs and inputs (never deleted).
    Remote(RemoteState),
    /// The latest sweep run (never deleted; a new run replaces it).
    Sweep(SweepRun),
    /// The latest dynamics run (never deleted; a new run replaces it).
    Dynamics(DynamicsRun),
    /// Autosave status (never deleted).
    Autosave(Autosave),
    /// The latest recording (never deleted; a new recording replaces it).
    Recording(RecordingRun),
    /// The working state's session and unsaved changes (never deleted).
    Working(WorkingSession),
    /// Rig settings, OSC sending and cue states (never deleted).
    Rig(Rig),
    /// A plan of the library, by name.
    Plan(Patch<PlanSpec, String>),
    /// A walk of the session.
    Walk(Patch<WalkState, WalkId>),
    /// The session's copy of a plan, by name.
    WalkPlan(Patch<PlanSpec, String>),
    /// The latest simulation run or fit, `State.sim` (never deleted; a new one replaces it).
    Sim(SimState),
    /// The latest coverage map ([`crate::model::SimKind::Map`]), `State.sim_map`.
    SimMap(Option<SimState>),
    /// The absorption fit kept for later runs (`None`: dropped).
    SimFit(Option<SimFitKept>),
    /// The network listener, in short (never deleted).
    Server(ServerSummary),
    /// Every measurement's [`ResultStatus`](crate::model::ResultStatus), sorted by
    /// measurement (never deleted; a deleted measurement leaves it).
    Results(Vec<MeasResult>),
}

/// One committed state change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "WireEvent", from = "WireEvent")]
pub struct Event {
    /// Rev of the commit.
    pub rev: Rev,
    /// Change.
    pub change: Change,
}

/// Wire shape of [`Event`]: `kind` tags the entity, `rev` and `payload` sit beside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireEvent {
    /// [`Change::Stream`].
    Stream {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Stream,
    },
    /// [`Change::Measurement`].
    Measurement {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<Measurement, MeasId>,
    },
    /// [`Change::Delay`].
    Delay {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<Delay, MeasId>,
    },
    /// [`Change::DelayFinding`].
    DelayFinding {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<DelayFinding, MeasId>,
    },
    /// [`Change::Trace`].
    Trace {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<TraceMeta, TraceId>,
    },
    /// [`Change::Generator`].
    Generator {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Generator,
    },
    /// [`Change::Calibration`].
    Calibration {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<CalEntry, CalKey>,
    },
    /// [`Change::LineCalibration`].
    LineCalibration {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<LineCalEntry, LineCalKey>,
    },
    /// [`Change::Mic`].
    Mic {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<Mic, String>,
    },
    /// [`Change::Inputs`].
    Inputs {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: InputSetups,
    },
    /// [`Change::Outputs`].
    Outputs {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Vec<OutputSetup>,
    },
    /// [`Change::SplLog`].
    SplLog {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<SplLog, MeasId>,
    },
    /// [`Change::Timing`].
    Timing {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: TimingStatus,
    },
    /// [`Change::Clocks`].
    Clocks {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Clocks,
    },
    /// [`Change::Remote`].
    Remote {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: RemoteState,
    },
    /// [`Change::Sweep`].
    Sweep {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: SweepRun,
    },
    /// [`Change::Dynamics`].
    Dynamics {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: DynamicsRun,
    },
    /// [`Change::Autosave`].
    Autosave {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Autosave,
    },
    /// [`Change::Recording`].
    Recording {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: RecordingRun,
    },
    /// [`Change::Working`].
    Working {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: WorkingSession,
    },
    /// [`Change::Rig`].
    Rig {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Rig,
    },
    /// [`Change::Plan`].
    Plan {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<PlanSpec, String>,
    },
    /// [`Change::Walk`].
    Walk {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<WalkState, WalkId>,
    },
    /// [`Change::WalkPlan`].
    WalkPlan {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Patch<PlanSpec, String>,
    },
    /// [`Change::Sim`].
    Sim {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: SimState,
    },
    /// [`Change::SimMap`].
    SimMap {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Option<SimState>,
    },
    /// [`Change::SimFit`].
    SimFit {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Option<SimFitKept>,
    },
    /// [`Change::Server`].
    Server {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: ServerSummary,
    },
    /// [`Change::Results`].
    Results {
        /// Rev.
        rev: Rev,
        /// Payload.
        payload: Vec<MeasResult>,
    },
}

impl From<Event> for WireEvent {
    fn from(e: Event) -> Self {
        let rev = e.rev;
        match e.change {
            Change::Stream(payload) => Self::Stream { rev, payload },
            Change::Measurement(payload) => Self::Measurement { rev, payload },
            Change::Delay(payload) => Self::Delay { rev, payload },
            Change::DelayFinding(payload) => Self::DelayFinding { rev, payload },
            Change::Trace(payload) => Self::Trace { rev, payload },
            Change::Generator(payload) => Self::Generator { rev, payload },
            Change::Calibration(payload) => Self::Calibration { rev, payload },
            Change::LineCalibration(payload) => Self::LineCalibration { rev, payload },
            Change::Mic(payload) => Self::Mic { rev, payload },
            Change::Inputs(payload) => Self::Inputs { rev, payload },
            Change::Outputs(payload) => Self::Outputs { rev, payload },
            Change::SplLog(payload) => Self::SplLog { rev, payload },
            Change::Timing(payload) => Self::Timing { rev, payload },
            Change::Clocks(payload) => Self::Clocks { rev, payload },
            Change::Remote(payload) => Self::Remote { rev, payload },
            Change::Sweep(payload) => Self::Sweep { rev, payload },
            Change::Dynamics(payload) => Self::Dynamics { rev, payload },
            Change::Autosave(payload) => Self::Autosave { rev, payload },
            Change::Recording(payload) => Self::Recording { rev, payload },
            Change::Working(payload) => Self::Working { rev, payload },
            Change::Rig(payload) => Self::Rig { rev, payload },
            Change::Plan(payload) => Self::Plan { rev, payload },
            Change::Walk(payload) => Self::Walk { rev, payload },
            Change::WalkPlan(payload) => Self::WalkPlan { rev, payload },
            Change::Sim(payload) => Self::Sim { rev, payload },
            Change::SimMap(payload) => Self::SimMap { rev, payload },
            Change::SimFit(payload) => Self::SimFit { rev, payload },
            Change::Server(payload) => Self::Server { rev, payload },
            Change::Results(payload) => Self::Results { rev, payload },
        }
    }
}

impl From<WireEvent> for Event {
    fn from(w: WireEvent) -> Self {
        let (rev, change) = match w {
            WireEvent::Stream { rev, payload } => (rev, Change::Stream(payload)),
            WireEvent::Measurement { rev, payload } => (rev, Change::Measurement(payload)),
            WireEvent::Delay { rev, payload } => (rev, Change::Delay(payload)),
            WireEvent::DelayFinding { rev, payload } => (rev, Change::DelayFinding(payload)),
            WireEvent::Trace { rev, payload } => (rev, Change::Trace(payload)),
            WireEvent::Generator { rev, payload } => (rev, Change::Generator(payload)),
            WireEvent::Calibration { rev, payload } => (rev, Change::Calibration(payload)),
            WireEvent::LineCalibration { rev, payload } => (rev, Change::LineCalibration(payload)),
            WireEvent::Mic { rev, payload } => (rev, Change::Mic(payload)),
            WireEvent::Inputs { rev, payload } => (rev, Change::Inputs(payload)),
            WireEvent::Outputs { rev, payload } => (rev, Change::Outputs(payload)),
            WireEvent::SplLog { rev, payload } => (rev, Change::SplLog(payload)),
            WireEvent::Timing { rev, payload } => (rev, Change::Timing(payload)),
            WireEvent::Clocks { rev, payload } => (rev, Change::Clocks(payload)),
            WireEvent::Remote { rev, payload } => (rev, Change::Remote(payload)),
            WireEvent::Sweep { rev, payload } => (rev, Change::Sweep(payload)),
            WireEvent::Dynamics { rev, payload } => (rev, Change::Dynamics(payload)),
            WireEvent::Autosave { rev, payload } => (rev, Change::Autosave(payload)),
            WireEvent::Recording { rev, payload } => (rev, Change::Recording(payload)),
            WireEvent::Working { rev, payload } => (rev, Change::Working(payload)),
            WireEvent::Rig { rev, payload } => (rev, Change::Rig(payload)),
            WireEvent::Plan { rev, payload } => (rev, Change::Plan(payload)),
            WireEvent::Walk { rev, payload } => (rev, Change::Walk(payload)),
            WireEvent::WalkPlan { rev, payload } => (rev, Change::WalkPlan(payload)),
            WireEvent::Sim { rev, payload } => (rev, Change::Sim(payload)),
            WireEvent::SimMap { rev, payload } => (rev, Change::SimMap(payload)),
            WireEvent::SimFit { rev, payload } => (rev, Change::SimFit(payload)),
            WireEvent::Server { rev, payload } => (rev, Change::Server(payload)),
            WireEvent::Results { rev, payload } => (rev, Change::Results(payload)),
        };
        Event { rev, change }
    }
}

impl Change {
    /// Wire `kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stream(_) => "stream",
            Self::Measurement(_) => "measurement",
            Self::Delay(_) => "delay",
            Self::DelayFinding(_) => "delay_finding",
            Self::Trace(_) => "trace",
            Self::Generator(_) => "generator",
            Self::Calibration(_) => "calibration",
            Self::LineCalibration(_) => "line_calibration",
            Self::Mic(_) => "mic",
            Self::Inputs(_) => "inputs",
            Self::Outputs(_) => "outputs",
            Self::SplLog(_) => "spl_log",
            Self::Timing(_) => "timing",
            Self::Clocks(_) => "clocks",
            Self::Remote(_) => "remote",
            Self::Sweep(_) => "sweep",
            Self::Dynamics(_) => "dynamics",
            Self::Autosave(_) => "autosave",
            Self::Recording(_) => "recording",
            Self::Working(_) => "working",
            Self::Rig(_) => "rig",
            Self::Plan(_) => "plan",
            Self::Walk(_) => "walk",
            Self::WalkPlan(_) => "walk_plan",
            Self::Sim(_) => "sim",
            Self::SimMap(_) => "sim_map",
            Self::SimFit(_) => "sim_fit",
            Self::Server(_) => "server",
            Self::Results(_) => "results",
        }
    }
}

/// Reply to `state.snapshot`: inline, or as the bytes of a [`SnapshotTransfer`] when it would
/// not fit a ctrl message ([`encode_snapshot`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateSnapshot {
    /// State at `rev`.
    pub state: State,
    /// Rev of the snapshot; apply buffered events with rev > this.
    pub rev: Rev,
    /// Incarnation.
    pub daemon_incarnation: DaemonIncarnation,
    /// Epoch.
    pub stream_epoch: StreamEpoch,
}

/// What `state.snapshot` replies when the state does not fit a ctrl message: its bytes
/// ([`encode_snapshot`] of the [`StateSnapshot`] the inline reply would have carried) are held
/// as a download, fetched with `file.download_chunk` and closed with `file.download_end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotTransfer {
    /// Rev of the snapshot the transfer holds.
    pub rev: Rev,
    /// The download (`file_name` `state-<rev>.msgpack`).
    pub transfer: crate::model::Transfer,
}

impl SnapshotTransfer {
    /// The download's file name for a snapshot at `rev`.
    pub fn file_name(rev: Rev) -> String {
        format!("state-{}.msgpack", rev.0)
    }
}

/// A snapshot as a snapshot transfer carries it: msgpack, as inline in a reply.
pub fn encode_snapshot(s: &StateSnapshot) -> Result<Vec<u8>, EventError> {
    rmp_serde::to_vec_named(s).map_err(|x| EventError::Encode(x.to_string()))
}

/// The snapshot of a snapshot transfer's bytes. No size bound of its own: the transfer
/// stated its size and checksum before a byte was fetched.
pub fn decode_snapshot(b: &[u8]) -> Result<StateSnapshot, EventError> {
    rmp_serde::from_slice(b).map_err(|x| EventError::Malformed(x.to_string()))
}

/// Event decode failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EventError {
    /// Too large.
    #[error("event of {0} bytes exceeds the limit")]
    TooLarge(usize),
    /// Malformed.
    #[error("malformed event: {0}")]
    Malformed(String),
    /// Encoding failed.
    #[error("encode: {0}")]
    Encode(String),
}

/// Encode an event body (the part after the `evt` topic).
pub fn encode_event(e: &Event) -> Result<Vec<u8>, EventError> {
    rmp_serde::to_vec_named(e).map_err(|x| EventError::Encode(x.to_string()))
}

/// Decode an event body; size is checked first.
pub fn decode_event(b: &[u8]) -> Result<Event, EventError> {
    if b.len() > MAX_EVENT_BYTES {
        return Err(EventError::TooLarge(b.len()));
    }
    rmp_serde::from_slice(b).map_err(|x| EventError::Malformed(x.to_string()))
}
