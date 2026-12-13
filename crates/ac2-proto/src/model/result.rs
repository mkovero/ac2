//! Whether a measurement has a current result, and why not: a stored trace claims to be
//! what the measurement read at its stamp, so a result the job has stopped renewing must
//! be told apart from a current one, in the capture's refusal and in the live state.

use serde::{Deserialize, Serialize};

use super::TraceMeta;
use crate::units::{MeasId, RigId, WallNs};

/// Why a measurement has no current result, as far as the daemon can tell. An `input` is
/// the measurement's own input number as its configuration names it (a remote input's
/// too); the client looks the rest (names, clock relation) up in the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoResult {
    /// The measurement is stopped and kept no result of its current settings.
    NotRunning,
    /// It runs, but no audio stream is open to feed it.
    NoStream,
    /// It runs and has averaged nothing yet, with no obstacle the daemon can name.
    NotMeasuredYet,
    /// The reference input is silent: the averages hold.
    ReferenceSilent {
        /// The reference input.
        input: u16,
    },
    /// The reference input is too weak to average on.
    ReferenceWeak {
        /// The reference input.
        input: u16,
    },
    /// An input clips: its blocks are refused.
    Clipping,
    /// That remote input's audio is not arriving.
    RemoteMissing {
        /// The remote input.
        input: u16,
    },
    /// That remote input's audio is placed by count, not on this rig's clock (its clock
    /// check is running, or its servo re-acquiring).
    RemoteUnplaced {
        /// The remote input.
        input: u16,
    },
    /// The clocks of the two rigs of a transfer between them are not judged to agree.
    ClocksApart {
        /// The other rig, where the daemon follows the transfer as one between rigs.
        rig: Option<RigId>,
    },
}

/// A result that exists but stopped being renewed: older than its averaging cadence allows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultAge {
    /// Seconds of the stream's audio since it was last renewed.
    pub age_s: f32,
    /// Why it is not renewed; `None`: no reason the daemon can name.
    pub why: Option<NoResult>,
}

/// Whether a measurement has a result a capture would store.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResultStatus {
    /// Current: renewed within its cadence (or kept from a stop while it was).
    Current,
    /// No result at all.
    Nothing {
        /// Why.
        why: NoResult,
    },
    /// A result no longer renewed. The age grows by itself, so the state carries when the
    /// result was last renewed rather than an age it would have to republish.
    Old {
        /// Wall time of its newest renewal, as the daemon placed it when the result turned
        /// old (the stream's audio, mapped to the daemon's wall clock).
        renewed_at: WallNs,
        /// Why it is not renewed; `None`: no reason the daemon can name.
        why: Option<NoResult>,
    },
}

/// A measurement's [`ResultStatus`], as `State.results` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasResult {
    /// The measurement.
    pub meas: MeasId,
    /// Its result.
    pub status: ResultStatus,
}

/// `trace.capture`'s reply: the stored trace and how settled the frame it was taken from was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedTrace {
    /// The trace.
    pub trace: TraceMeta,
    /// How full the averages behind the frame were, 0 to 1 (its `filled`); `None` for a
    /// frame that states no fill (spectrum, RTA).
    pub filled: Option<f32>,
    /// Whether the frame was a settled average: every stage full, no fault refusing its
    /// blocks, computed under the current configuration and delay, no arrival awaiting a
    /// pick. Only a transfer (or math transfer) frame can be.
    pub settled: bool,
}
