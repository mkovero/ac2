//! The peaks and dips marked on a curve.

use serde::{Deserialize, Serialize};

use crate::units::Hz;

/// One marked peak or dip. On the wire `[freq, column]`. Its level is the curve's own at
/// `column`, so the two never disagree.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "(Hz, u32)", into = "(Hz, u32)")]
pub struct PeakAt {
    /// Its frequency, fitted between columns where the analysis resolves them.
    pub freq: Hz,
    /// The column of the frame or trace it is.
    pub column: u32,
}

impl From<(Hz, u32)> for PeakAt {
    fn from((freq, column): (Hz, u32)) -> Self {
        Self { freq, column }
    }
}

impl From<PeakAt> for (Hz, u32) {
    fn from(p: PeakAt) -> Self {
        (p.freq, p.column)
    }
}

/// The marked peaks and dips of one curve, in list order: the most outstanding first, two of
/// about the same level in the order they had in the frame before.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurvePeaks {
    /// Peaks, at most [`Self::MARKED`].
    pub max: Vec<PeakAt>,
    /// Dips, at most [`Self::MARKED`].
    pub min: Vec<PeakAt>,
    /// The spacing of evenly spaced dips (all of the curve's, not only the marked ones):
    /// the comb a delayed copy makes. `None` without one, and for a level curve.
    pub comb: Option<Hz>,
}

impl CurvePeaks {
    /// The most peaks, and the most dips, one curve marks.
    pub const MARKED: usize = 5;
}

/// The peaks of a stored trace under one coherence mask: asked for with `trace.get` and
/// returned with the columns they were read from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TracePeaks {
    /// Columns of a coherence γ² below this hold none; `None`: every column counts.
    pub blank_below: Option<f32>,
    /// The peaks and dips.
    pub peaks: CurvePeaks,
}
