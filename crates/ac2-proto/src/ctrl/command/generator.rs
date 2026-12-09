//! Arguments of the generator commands that carry settings or a level.

use serde::{Deserialize, Serialize};

use crate::model::GeneratorSettings;
use crate::units::{Dbfs, LeaseToken};

/// Arguments of `gen.arm`: arm with `settings` (does not emit; a firing generator stops and
/// stays armed). Refreshes the lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenArmArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// What to arm.
    pub settings: GeneratorSettings,
}

/// Arguments of `gen.settings`: change the settings of the armed or firing generator,
/// keeping armed and firing as the daemon holds them: it can never arm or fire. `refused`
/// (detail `not_armed`) when the caller's lease is not armed. Refreshes the lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenSettingsArgs {
    /// Lease.
    pub lease_token: LeaseToken,
    /// New settings.
    pub settings: GeneratorSettings,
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
