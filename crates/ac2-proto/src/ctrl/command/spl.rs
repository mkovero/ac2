//! Arguments of the commands that read an SPL meter's logs.

use serde::{Deserialize, Serialize};

use crate::units::{MeasId, WallNs};

/// Arguments of `spl.band_log_get`: a span of an SPL meter's band log (its current log),
/// the energy average over `[from, until)` as `spl.band_transfer` takes it from a log
/// source, and with `step` every `step`-th logged second (at most
/// [`crate::model::SplBandLog::MAX_ROWS`] rows, else refused).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplBandLogGetArgs {
    /// SPL meter.
    pub meas: MeasId,
    /// Start (inclusive).
    pub from: WallNs,
    /// End (exclusive).
    pub until: WallNs,
    /// Rows wanted: every `step`-th second (1: each); `None`: the average alone.
    pub step: Option<u32>,
}
