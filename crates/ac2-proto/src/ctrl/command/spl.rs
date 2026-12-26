//! Arguments of the commands that read an SPL meter's logs.

use serde::{Deserialize, Serialize};

use crate::model::{BandWindowId, HistorySpan};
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

/// Arguments of `spl.band_history_get`: band windows of an SPL meter over a span of its
/// current band log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplBandHistoryGetArgs {
    /// SPL meter with a band meter.
    pub meas: MeasId,
    /// The windows wanted, each one of the meter's and named once: at least one, at most
    /// [`crate::model::SplBandHistory::MAX_WINDOWS`], else refused.
    pub windows: Vec<BandWindowId>,
    /// Which seconds, at which resolution, bounded as for `spl.history_get`.
    pub span: HistorySpan,
}
