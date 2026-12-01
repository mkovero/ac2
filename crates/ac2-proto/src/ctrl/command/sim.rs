//! Arguments of the commands that simulate a room plan's speakers
//! (docs/design/spatial-walk.md §7).

use serde::{Deserialize, Serialize};

use crate::model::{SimFitRequest, SimMapRequest, SimRequest};

/// Arguments of `sim.run`: simulate the plan's speakers at the receivers on a worker; the
/// reply is the started [`crate::model::SimState`], its progress and results follow as `sim`
/// events. Refused with [`crate::ErrorDetail::Sim`] (an outdoor plan, an unknown material, a
/// marker outside, a run already going). A plan change, `sim.cancel` or a stream close stops
/// it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimRunArgs {
    /// What to simulate.
    pub request: SimRequest,
}

/// Arguments of `sim.fit`: fit the absorption per band to a sweep walk's measured T20, then
/// simulate at its captured positions with it (`absorption fitted`); later runs on the
/// unchanged plan keep the fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimFitArgs {
    /// What to fit.
    pub request: SimFitRequest,
}

/// Arguments of `sim.map`: map the direct and early energy of the plan's speakers over its
/// zones on a grid (image sources only), on the same worker as `sim.run`; the reply is the
/// started state, its result `State.sim_map`. Refused with [`crate::ErrorDetail::Sim`] as
/// `sim.run` is, and `no_zones` / `map_too_fine`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimMapArgs {
    /// What to map.
    pub request: SimMapRequest,
}
