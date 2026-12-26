//! Successful replies and the reply envelope.

use serde::{Deserialize, Serialize};

use super::{ErrorCode, ProtoError, Warning};
use crate::PROTO_VERSION;
use crate::event::{Event, SnapshotTransfer, StateSnapshot};
use crate::grid::GridDef;
use crate::model::{
    BackendInfo, CalEntry, ClientRole, Delay, DelayFinding, DynamicsRun, Generator, InputSetups,
    Lease, LevelStepsRun, LineCalEntry, LoopbackDetection, Measurement, Mic, OutputSetup, Preview,
    RecordingFile, RecordingRun, ServerInfo, SessionFile, SourceState, SplHistory, SplLogPage,
    Stream, SweepRun, TraceData, TraceMeta,
};
use crate::units::{Blob, ClientId, DaemonIncarnation, RequestId, Rev, RigId, StreamEpoch};

/// Reply to `hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Welcome {
    /// Daemon software name and version, for logs.
    pub server: String,
    /// The identity the daemon bound to this connection (leases, dedup).
    pub client_id: ClientId,
    /// Incarnation.
    pub daemon_incarnation: DaemonIncarnation,
    /// Stream epoch.
    pub stream_epoch: StreamEpoch,
    /// Current rev.
    pub rev: Rev,
    /// The daemon's identity, the same on every connect and after every restart.
    pub rig_id: RigId,
    /// The rig's name (`ac2d --name`, default *ac2 on <hostname>*), for display only.
    pub name: String,
    /// What this connection may do: a local one is always an operator; a network one has
    /// the role its key is authorized with now.
    pub role: ClientRole,
}

/// Successful reply payloads. Wire: `{"type": "<name>", "value": …}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ReplyBody {
    /// Done; the new rev after the commit (unchanged for non-mutations).
    Ack {
        /// Rev after the command.
        rev: Rev,
    },
    /// `hello`.
    Welcome(Welcome),
    /// `stream.devices`: every backend the daemon offers, the default one first.
    Backends(Vec<BackendInfo>),
    /// `stream.preview`.
    Preview(Preview),
    /// `stream.detect_loopback`.
    LoopbackDetection(LoopbackDetection),
    /// `stream.open` / `stream.status`.
    Stream(Stream),
    /// `gen.acquire` / `gen.refresh`.
    Lease(Lease),
    /// `gen.arm` / `gen.fire` / `gen.settings` / `gen.stop` / `gen.release` / `gen.max_level`.
    Generator(Generator),
    /// `meas.*` that return the entity.
    Measurement(Measurement),
    /// `delay.find`.
    DelayFinding(DelayFinding),
    /// `delay.insert`, `delay.set`, `delay.nudge`, `delay.track`: the delay as committed.
    Delay(Delay),
    /// `trace.capture/update/average/import`.
    Trace(TraceMeta),
    /// `sweep.run`: the run, as started.
    Sweep(SweepRun),
    /// `dynamics.run`: the run, as started.
    Dynamics(DynamicsRun),
    /// `level_steps.run`: the run, as started.
    LevelSteps(LevelStepsRun),
    /// `trace.list`.
    Traces(Vec<TraceMeta>),
    /// `trace.get`.
    TraceData(Box<TraceData>),
    /// `dynamics.table`.
    DynamicsTable(Box<crate::model::DynamicsTable>),
    /// `dynamics.envelope`.
    DynamicsEnvelope(Box<crate::model::DynamicsEnvelope>),
    /// `align.overlap`.
    AlignOverlap {
        /// `None`: they overlap nowhere, or one has no curve yet.
        band: Option<crate::model::AlignBand>,
    },
    /// `cal.spl`, `cal.spl_electrical`.
    Calibration(CalEntry),
    /// `cal.curve_import`, `cal.curve_rename`: the mic with its curves.
    Mic(Mic),
    /// `cal.line`.
    LineCalibration(LineCalEntry),
    /// `cal.list`.
    Calibrations {
        /// Sensitivity calibrations.
        calibrations: Vec<CalEntry>,
        /// Line calibrations.
        line_calibrations: Vec<LineCalEntry>,
        /// Mic library.
        mics: Vec<Mic>,
    },
    /// `stream.inputs`: the whole input setup and the pairs.
    Inputs(InputSetups),
    /// `stream.outputs`: every output label.
    Outputs(Vec<OutputSetup>),
    /// `server.info`, `auth.authorize`, `auth.revoke`, `auth.admit_rig`.
    Server(ServerInfo),
    /// `source.state`.
    SourceState(Box<SourceState>),
    /// `spl.log_get`.
    SplLogPage(SplLogPage),
    /// `spl.history_get`.
    SplHistory(Box<SplHistory>),
    /// `spl.band_log_get`.
    SplBandLog(Box<crate::model::SplBandLog>),
    /// `spl.band_history_get`.
    SplBandHistory(Box<crate::model::SplBandHistory>),
    /// `state.snapshot`, when it fits a ctrl message.
    Snapshot(Box<StateSnapshot>),
    /// `state.snapshot`, when it does not: the snapshot's bytes as a download.
    SnapshotTransfer(SnapshotTransfer),
    /// `state.since`.
    Events(Vec<Event>),
    /// `grid.get`.
    Grid(GridDef),
    /// `file.save` / `file.load` / `file.import`.
    SessionFile(SessionFile),
    /// `file.upload_begin` / `file.download_begin`.
    Transfer(crate::model::Transfer),
    /// `file.download_chunk`.
    Chunk(Blob),
    /// `file.salvage`.
    Salvage(crate::model::Salvage),
    /// `file.list`.
    Sessions(Vec<SessionFile>),
    /// `rec.start` / `rec.stop`: the run.
    Recording(RecordingRun),
    /// `rec.list`.
    Recordings(Vec<RecordingFile>),
    /// `plan.save`: the plan as stored.
    Plan(crate::model::PlanSpec),
    /// `plan.list`: the plan library, by name.
    Plans(Vec<crate::model::PlanSpec>),
    /// `walk.new`, `walk.update`, `walk.goto`, `walk.capture`, `walk.skip`, `walk.redo`.
    Walk(crate::model::WalkState),
    /// `sim.run`, `sim.fit`: the started simulation; `sim.cancel`: the stopped one.
    Sim(crate::model::SimState),
}

/// A ctrl reply. `result` is msgpack `{"ok": ReplyBody}` or `{"err": ProtoError}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// Protocol version.
    pub v: u16,
    /// Id of the request answered.
    pub id: RequestId,
    /// Outcome.
    #[serde(with = "snake_result")]
    pub result: Result<ReplyBody, ProtoError>,
    /// What the command did that the caller should know about (empty mostly; a refused
    /// `stream.open` may still have ended a recording).
    pub warnings: Vec<Warning>,
}

impl Reply {
    /// A reply at this build's version.
    pub fn new(id: RequestId, result: Result<ReplyBody, ProtoError>) -> Self {
        Self {
            v: PROTO_VERSION,
            id,
            result,
            warnings: Vec::new(),
        }
    }

    /// This reply carrying `warnings`.
    #[must_use]
    pub fn with_warnings(mut self, warnings: Vec<Warning>) -> Self {
        self.warnings = warnings;
        self
    }

    /// The daemon's answer to a request at another version (or without one). The daemon's
    /// version is the reply's own `v`, which every client reads before the body.
    pub fn version_refusal(id: RequestId, client: Option<u16>) -> Self {
        let client = client.unwrap_or(0);
        Self::new(
            id,
            Err(ProtoError {
                code: ErrorCode::VersionMismatch,
                msg: format!("daemon speaks protocol {PROTO_VERSION}, client sent {client}"),
                detail: None,
            }),
        )
    }
}

/// `Result` with its variants in snake case, as every other enum on the wire; serde's own
/// impl spells them `Ok` / `Err`.
mod snake_result {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Ser<'a, T, E> {
        Ok(&'a T),
        Err(&'a E),
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum De<T, E> {
        Ok(T),
        Err(E),
    }

    pub(super) fn serialize<S, T, E>(r: &Result<T, E>, s: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
        E: Serialize,
    {
        match r {
            Ok(t) => Ser::Ok(t),
            Err(e) => Ser::Err(e),
        }
        .serialize(s)
    }

    pub(super) fn deserialize<'de, D, T, E>(d: D) -> Result<Result<T, E>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
        E: Deserialize<'de>,
    {
        Ok(match De::deserialize(d)? {
            De::Ok(t) => Ok(t),
            De::Err(e) => Err(e),
        })
    }
}
