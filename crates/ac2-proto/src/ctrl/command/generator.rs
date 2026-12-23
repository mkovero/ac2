//! Arguments of the generator commands that carry what to play or a level.

use serde::{Deserialize, Serialize};

use crate::model::{ArmWhat, StimSpec};
use crate::units::{Dbfs, LeaseToken, Rev};

/// Arguments of `gen.arm`: arm `what` (does not emit). One generator plays at a time: an
/// arm fades out whatever was armed or firing and leaves it disarmed, and cuts a loopback
/// detection's burst. `refused` with no open stream, with no output to play on, or for a
/// run whose reference is the loopback's input without the loopback's output among its
/// outputs (detail `reference_not_played`). Refreshes the lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenArmArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// What to arm.
    pub what: ArmWhat,
}

/// Arguments of `gen.settings`: a new spec for the armed or firing ad-hoc generator of
/// lease `gen`, keeping armed and firing as the daemon holds them: it can never arm or
/// fire. `refused` (detail `not_armed`) when that generator is not armed. Refreshes the
/// lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenSettingsArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// The ad-hoc generator, by its lease id ([`crate::model::GenKey::Adhoc`]).
    pub r#gen: Rev,
    /// What it plays and where.
    pub spec: StimSpec,
}

/// Arguments of `gen.max_level`: set the max level (`generator.max_level`), the one limit
/// every emission plays under. Lowering it needs no `confirm`, applies at once for every
/// client and stops whatever is armed or plays above it. Raising it takes the level twice,
/// so a slip of one argument cannot move it: `refused` unless `confirm` equals `max_level`,
/// and while any client's generator is armed or playing, or a run or a loopback detection
/// is active. `invalid` when not finite or above 0 dBFS. Audited, with who changed it
/// (`generator.max_level_by`); kept across restarts when outputs reach hardware.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenMaxLevelArgs {
    /// New max level, dBFS RMS.
    pub max_level: Dbfs,
    /// The same level again, for a raise; not read for a lowering.
    pub confirm: Option<Dbfs>,
}
