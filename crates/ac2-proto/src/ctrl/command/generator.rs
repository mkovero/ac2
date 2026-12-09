//! Arguments of the generator commands that carry what to play or a level.

use serde::{Deserialize, Serialize};

use crate::model::{ArmWhat, StimSpec};
use crate::units::{Dbfs, LeaseToken, Rev};

/// Arguments of `gen.arm`: arm `what` (does not emit). One generator plays at a time: an
/// arm fades out whatever was armed or firing and leaves it disarmed, and cuts a loopback
/// detection's burst. `refused` with no open stream, with no output to play on, or for a
/// run whose reference is the loopback's input without the loopback's output among its
/// outputs (detail `loopback_not_claimed`). Refreshes the lease.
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

/// Arguments of `gen.ceiling`: set the system maximum level (`generator.ceiling`). Any client
/// may lower it: a stimulus armed or playing above the new maximum is stopped and disarmed.
/// Raising it needs `confirm_raise`, refused while anything is armed or playing; never above
/// `generator.ceiling_bound`. Audited; kept across restarts when outputs reach hardware.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenCeilingArgs {
    /// New maximum, dBFS RMS.
    pub ceiling: Dbfs,
    /// The operator confirmed a raise (ignored for a lowering).
    pub confirm_raise: bool,
}
