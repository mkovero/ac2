//! Arguments of the commands that play a stored measurement's stimulus and store its result.

use serde::{Deserialize, Serialize};

use crate::units::{LeaseToken, MeasId, TraceId};

/// Run a sweep measurement with its settings: plays its `repeats` synchronised sweeps,
/// records the reference and measurement inputs and stores a `sweep` trace it owns
/// (response, harmonic distortion, IR, room parameters). It fires the measurement's run
/// generator: it needs the stimulus lease and `gen.arm` of the measurement (`refused`,
/// detail `not_armed`, otherwise); the reply is the started run, whose progress and outcome
/// follow as `sweep` events. It plays the settings the measurement holds when it fires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepRunArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// The sweep measurement.
    pub meas: MeasId,
    /// Name of the resulting trace; `None` = `Run <number>`.
    pub name: Option<String>,
}

/// Run a dynamics measurement with its settings: plays its tone-burst programme,
/// records the reference and measured inputs and stores one `dynamics` trace it owns
/// (step table and envelopes per input). Like a sweep it fires the measurement's run
/// generator, armed by `gen.arm` of the measurement; the reply is the started run, whose
/// progress and outcome follow as `dynamics` events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicsRunArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// The dynamics measurement.
    pub meas: MeasId,
    /// Name of the resulting trace; `None` = `Run <number>`.
    pub name: Option<String>,
    /// A dynamics trace whose rests to replay instead of adapting them, so an A/B pair
    /// plays an identical programme.
    pub rests_from: Option<TraceId>,
}

/// Run a level-steps measurement with its settings: plays its sine at every level of its
/// list at each of its frequencies, reads each step and stores one `level_steps` trace it
/// owns (gain, THD and THD+N per step and measured input). Like a sweep it fires the
/// measurement's run generator, armed by `gen.arm` of the measurement; the reply is the
/// started run, whose progress and outcome follow as `level_steps` events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsRunArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// The level-steps measurement.
    pub meas: MeasId,
    /// Name of the resulting trace; `None` = `Run <number>`.
    pub name: Option<String>,
}

/// One step's envelopes of one measured input of a dynamics trace (`dynamics.envelope`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicsEnvelopeArgs {
    /// A dynamics trace.
    pub trace: TraceId,
    /// The measured input, zero-based.
    pub input: u16,
    /// The step, zero-based.
    pub step: u32,
}
