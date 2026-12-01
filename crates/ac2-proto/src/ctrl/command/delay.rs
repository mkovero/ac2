//! Arguments of the commands that find, set and track a transfer measurement's delay.

use serde::{Deserialize, Serialize};

use crate::model::{DelayPick, FinderBand};
use crate::units::{MeasId, Seconds};

/// Arguments of `delay.find`: run the delay finder.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayFindArgs {
    /// Measurement.
    pub meas: MeasId,
    /// Analysis band.
    pub band: FinderBand,
    /// Measurement block length; nil = as much audio as there is, up to the band's
    /// default (decision D2: sub 2, 4 or 8 s, default 4 s).
    pub observation: Option<Seconds>,
}

/// Arguments of `delay.insert`: apply a finder result; replies with the delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayInsertArgs {
    /// Measurement.
    pub meas: MeasId,
    /// Which result.
    pub pick: DelayPick,
}

/// Arguments of `delay.set`: set the delay explicitly; replies with the delay. Last write
/// wins.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelaySetArgs {
    /// Measurement.
    pub meas: MeasId,
    /// Delay.
    pub delay: Seconds,
}

/// Arguments of `delay.nudge`: move the applied delay by `by` (either sign, fractions of a
/// sample allowed). The transfer function keeps its averages where it can, so the curve moves
/// at once. Replies with the delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayNudgeArgs {
    /// Measurement.
    pub meas: MeasId,
    /// Step.
    pub by: Seconds,
}

/// Arguments of `delay.track`: enable or disable tracking; replies with the delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayTrackArgs {
    /// Measurement.
    pub meas: MeasId,
    /// Enabled.
    pub enabled: bool,
}
