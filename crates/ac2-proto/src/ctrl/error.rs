//! Error codes and their typed details.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::SessionOrigin;
use crate::units::{EqSetId, MeasId, Rev, WallNs};

/// Error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Arguments invalid.
    Invalid,
    /// Entity missing.
    NotFound,
    /// Made on a state that has changed since: a stale `base` (`meas.update`, `meas.eq`
    /// `put`, the `rig.rev` commands), or unsaved changes (`file.new`, `file.load`).
    Conflict,
    /// Command needs the stimulus lease.
    LeaseRequired,
    /// Refused for safety (level ceiling, firing without arming, …).
    Refused,
    /// `state.since` gap expired; take a snapshot.
    ResyncRequired,
    /// Not supported by this daemon / device.
    Unsupported,
    /// Daemon fault.
    Internal,
    /// Protocol version differs.
    VersionMismatch,
    /// The request, or the reply it would have, exceeds the ctrl message limit
    /// (`MAX_CTRL_BYTES`); a smaller command (`dynamics.table` for `trace.get`), a download
    /// (`trace.export`) or an upload (`trace.import`) carries it.
    TooLarge,
}

/// Typed data for some errors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ErrorDetail {
    /// `conflict` from a command guarded by the rig's `rev`: the current one.
    Conflict {
        /// Current rev.
        rev: Rev,
    },
    /// `conflict` from `meas.update`: its `base` is not the measurement's `edit_rev`.
    StaleMeas {
        /// The measurement.
        meas: MeasId,
        /// Its current `edit_rev`.
        edit_rev: Rev,
    },
    /// `conflict` from `meas.eq` `put`: its `base` is not the set's `rev`.
    EqConflict {
        /// The set.
        set: EqSetId,
        /// Its current rev.
        rev: u32,
    },
    /// `invalid` from `sim.run` / `sim.fit`, `refused` when one is running
    /// ([`crate::model::SimRefusal::Busy`]): why the simulation was refused.
    Sim {
        /// Why.
        reason: crate::model::SimRefusal,
    },
    /// `resync_required`: the oldest rev still replayable.
    Resync {
        /// Oldest replayable rev.
        oldest: Rev,
    },
    /// `invalid` from `trace.import`: what is wrong and where.
    Import {
        /// 1-based line of the file, when the problem has one.
        line: Option<u32>,
        /// Problem.
        problem: ImportProblem,
    },
    /// `conflict` from `file.new` / `file.load`: the working state has unsaved changes.
    UnsavedChanges {
        /// Its session; `None`: untitled.
        origin: Option<SessionOrigin>,
    },
    /// `conflict` from `file.save` / `file.import`: a session of that name exists.
    SessionExists {
        /// The session.
        name: String,
        /// When it was saved.
        saved_at: WallNs,
    },
    /// `unsupported` from `file.load`: the session format version is not this build's.
    SessionVersion {
        /// Version in the file.
        found: u32,
        /// The one version this build reads.
        supported: u32,
    },
    /// `invalid` from `cal.curve_import`: why the file was refused.
    MicCurveFile {
        /// 1-based line, where one applies.
        line: Option<u32>,
        /// Reason.
        reason: MicCurveFileReason,
    },
    /// `refused` from `gen.fire`, `gen.settings`, `sweep.run` or `dynamics.run`: the
    /// generator named is not armed (the daemon disarmed it, another arm took its place, or
    /// it was never armed), so nothing can play or change.
    NotArmed,
    /// `refused` from `gen.arm`, `sweep.run` or `dynamics.run`: the run's reference is the
    /// loopback's input, and the loopback's `output` is not among the outputs it plays on,
    /// so its reference would record silence.
    LoopbackNotClaimed {
        /// The loopback's output (zero-based).
        output: u16,
    },
    /// `refused` from `gen.arm`, `gen.settings`, `meas.update` of a stimulus, `sweep.run` or
    /// `dynamics.run`: `output` is claimed by another armed or firing generator, `owner`.
    /// Outputs are owned, never summed. From `stream.output_enable` disabling an output:
    /// `owner` is armed, firing or fading on it.
    OutputOwned {
        /// The output (zero-based).
        output: u16,
        /// The generator holding it.
        owner: crate::model::GenKey,
    },
    /// `refused` from `gen.arm`, `gen.settings`, `meas.update` of a stimulus, `sweep.run` or
    /// `dynamics.run`: `output` is disabled (`stream.output_enable`), so nothing may play on
    /// it.
    OutputDisabled {
        /// The output (zero-based).
        output: u16,
    },
    /// `refused`: the client's key is authorized as a viewer, and the command is not one a
    /// viewer may send.
    ViewOnly,
    /// `refused`: the calibration store file cannot be read, so it is never written.
    CalStore {
        /// File on the daemon host.
        path: String,
        /// What is wrong with it.
        reason: String,
    },
    /// `invalid` from `trace.capture` (and `walk.capture`, for the mic it stopped at): the
    /// measurement has no result at all, nothing is stored.
    NoResult {
        /// The measurement.
        meas: MeasId,
        /// Why.
        why: crate::model::NoResult,
    },
    /// `invalid` from `trace.capture` / `walk.capture`: the measurement's newest result is
    /// no longer renewed, so it is not stored as if it were current.
    ResultOld {
        /// The measurement.
        meas: MeasId,
        /// How old, and why.
        age: crate::model::ResultAge,
    },
    /// `invalid` from a `trace.capture` with `require_settled`: the frame it would store
    /// is not a settled average (see `CapturedTrace.settled`), nothing is stored.
    NotSettled {
        /// The measurement.
        meas: MeasId,
        /// How full that frame's averages were; `None` for a frame that states no fill.
        filled: Option<f32>,
    },
}

/// Why a mic-curve file was refused (`docs/design/q7-calibration.md` §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicCurveFileReason {
    /// Fewer than two data lines.
    TooFewPoints,
    /// More than 10 000 data lines.
    TooManyPoints,
    /// The gain field is not a number.
    BadNumber,
    /// A frequency without a gain.
    MissingGain,
    /// Frequency ≤ 0.
    NonPositiveFrequency,
    /// NaN or infinite value.
    NonFinite,
    /// |gain| > 40 dB.
    GainOutOfRange,
    /// Frequencies not strictly ascending.
    NotAscending,
}

/// Why `trace.import` refused a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportProblem {
    /// Not UTF-8 / Latin-1 text.
    NotText,
    /// No data rows.
    NoData,
    /// A data row with a field that is not a number.
    BadNumber,
    /// A data row with fewer or more columns than the first one.
    ColumnCount,
    /// Fewer than two columns (frequency and magnitude are required).
    TooFewColumns,
    /// Frequencies not strictly ascending.
    NotAscending,
    /// A frequency that is not positive and finite, or a non-finite magnitude.
    OutOfRange,
    /// More rows than an import accepts.
    TooManyRows,
    /// An ac2 CSV header of another format version (or none where `ac2_csv` was asked).
    BadHeader,
    /// Coherence outside 0…1.
    BadCoherence,
    /// Not a WAV / RF64 file this build reads (16-, 24-, 32-bit integer or 32-bit float).
    NotWav,
    /// A multi-channel impulse response without a channel chosen, or a channel it does not
    /// have.
    PickChannel,
    /// An impulse response with fewer than 2 samples, every sample zero, or a non-finite one.
    NoImpulse,
    /// Impulse-response options with a text file, or a gate that is not ≥ 0 before and > 0
    /// after the peak.
    BadOptions,
}

/// Error reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Error)]
#[serde(deny_unknown_fields)]
#[error("{code:?}: {msg}")]
pub struct ProtoError {
    /// Code.
    pub code: ErrorCode,
    /// Human-readable message.
    pub msg: String,
    /// Typed detail.
    pub detail: Option<ErrorDetail>,
}
