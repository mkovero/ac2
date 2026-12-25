//! Arguments of the commands that set how a measurement's curves read: display only, kept
//! by the daemon with the measurement so every client draws the same. Each leaves the job,
//! its averages, `config_rev` and `edit_rev`; last write wins.

use serde::{Deserialize, Serialize};

use crate::model::{CurveRef, Polarity};
use crate::topic::HoldKind;
use crate::units::MeasId;

/// Arguments of `meas.polarity`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasPolarityArgs {
    /// Measurement, a transfer measurement.
    pub meas: MeasId,
    /// The live curve's polarity, wherever it is drawn.
    pub polarity: Polarity,
}

/// Arguments of `meas.coherence_mask`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasCoherenceMaskArgs {
    /// Measurement, a transfer measurement.
    pub meas: MeasId,
    /// The γ² under which the panes it leads leave a transfer curve's columns out, strictly
    /// between 0 and 1; `None`: every column drawn.
    pub below: Option<f64>,
}

/// Arguments of `meas.hold_clear`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasHoldClearArgs {
    /// Measurement: a transfer function, a spectrum, an RTA or a math trace.
    pub meas: MeasId,
    /// The hold that starts over, for every client that shows it.
    pub hold: HoldKind,
}

/// Arguments of `meas.phase_reference`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasPhaseReferenceArgs {
    /// Measurement, a transfer measurement.
    pub meas: MeasId,
    /// The curve whose measured delay the panes it leads refer phase to: a live curve or
    /// stored trace of this rig; `None`: the first curve with a shared time base.
    pub reference: Option<CurveRef>,
}

/// Arguments of `meas.visible`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasVisibleArgs {
    /// Measurement, of any kind.
    pub meas: MeasId,
    /// Whether its live curves are drawn; hidden, it keeps measuring.
    pub visible: bool,
}
