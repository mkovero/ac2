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
    /// Refused for safety (max level, firing without arming, …).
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// loopback's input, or the output source `OUT_BASE + output`, and that `output` is not
    /// among the outputs it plays on, so its reference would record silence.
    ReferenceNotPlayed {
        /// The loopback's output, or the output source's (zero-based).
        output: u16,
    },
    /// `refused` from `gen.arm`, `gen.fire`, `gen.settings`, `meas.update`, `sweep.run` or
    /// `dynamics.run`: `output` is claimed by another generator, `owner`; an output has
    /// one generator, never a sum. Nothing changed.
    OutputOwned {
        /// The output (zero-based).
        output: u16,
        /// The generator that holds it.
        owner: crate::model::GenKey,
    },
    /// `invalid` from `stream.open` or `stream.edit`, `refused` from `stream.inputs`, the
    /// calibration commands, an SPL meter or a mic curve: stream channel `OUT_BASE + output`
    /// is an output opened as a source (`docs/design/remote-outputs.md`) and cannot serve
    /// as `refusal` says.
    OutputSource {
        /// The output (zero-based).
        output: u16,
        /// What it was asked to be.
        refusal: OutputSourceRefusal,
    },
    /// `refused`: the client's key is authorized as a viewer, and the command is not one a
    /// viewer may send.
    ViewOnly,
    /// `refused`: the daemon started and is still reading its stored session
    /// ([`crate::model::AutosaveState::Restoring`]); it did nothing. The same command is
    /// taken once the session is restored.
    Restoring,
    /// `refused`: the calibration store file cannot be read, so it is never written.
    CalStore {
        /// File on the daemon host.
        path: String,
        /// What is wrong with it.
        reason: String,
    },
}

/// Why an output source was refused ([`ErrorDetail::OutputSource`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputSourceRefusal {
    /// The output is not one of the stream's outputs.
    NotAnOutput,
    /// It was named as the loopback input: the timing monitor fed an output's own samples
    /// reads locked with no drift, which says nothing about the output path.
    Loopback,
    /// An input setup, a calibration, an SPL meter or a mic curve: the samples written to an
    /// output pass no converter and no capsule, so there is nothing to set or calibrate.
    NotAnInput,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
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

impl ProtoError {
    /// The refusal of a command that needs the session while the daemon is still reading it.
    pub fn restoring() -> Self {
        Self {
            code: ErrorCode::Refused,
            msg: "the rig is restoring its session; try again once it is done".to_owned(),
            detail: Some(ErrorDetail::Restoring),
        }
    }
}
