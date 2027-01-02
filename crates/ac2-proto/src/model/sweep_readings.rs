//! What a sweep trace's distortion curves say, judged against their noise, as `trace.get`
//! answers it beside the curves.

use serde::{Deserialize, Serialize};

use crate::model::FreqRange;
use crate::units::{Db, Hz, Seconds};

/// What a distortion curve says at one frequency.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DistortionReading {
    /// Not measured there.
    NotMeasured,
    /// Within the noise: it lies under this bound.
    BelowFloor {
        /// dB re the fundamental.
        bound: Db,
    },
    /// Distortion.
    Level {
        /// dB re the fundamental.
        level: Db,
    },
}

/// A frequency and a curve's reading there: of the nearest column within 1/12 octave.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistortionAt {
    /// The frequency asked about.
    pub at: Hz,
    /// The reading.
    pub reading: DistortionReading,
}

/// A distortion curve's highest point that counts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistortionPeak {
    /// Its column's frequency.
    pub freq: Hz,
    /// dB re the fundamental.
    pub level: Db,
}

/// What one [`DistortionCurve`](super::DistortionCurve) says, judged against its noise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveReadings {
    /// Per column: the bound, dB re the fundamental, under which its level lies within the
    /// noise. `None`: the column reads its `level_db`, or was not measured where that is NaN
    /// or +∞.
    ///
    /// The bound is `floor_margin` above the floor, and never under what a sample resolves
    /// ([`DistortionCurve::SAMPLE_LIMIT_DB`](super::DistortionCurve::SAMPLE_LIMIT_DB)) but
    /// for an input of digital silence.
    pub below: Vec<Option<Db>>,
    /// The highest of `below`, where one of them is what a sample resolves; else `None`.
    pub sample_bound: Option<Db>,
    /// The highest point that counts where the curve's window resolves the columns
    /// ([`SweepUnresolved`](super::SweepUnresolved)); `None` when none does.
    pub highest: Option<DistortionPeak>,
    /// Points count, but only where the window does not resolve them: `highest` is `None`.
    pub only_unresolved: bool,
}

/// What a crosstalk input says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrosstalkReadings {
    /// Its curve's readings.
    pub curve: CurveReadings,
    /// Its reading at 1 kHz.
    pub at: DistortionAt,
    /// Columns measured.
    pub measured: u32,
    /// Columns within the noise.
    pub below: u32,
    /// The lowest and the highest frequency of those; `None` for none.
    pub below_span: Option<FreqRange>,
}

/// Where an order reads so near the reference input's own that the loopback's distortion may
/// be in it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NearReference {
    /// The order.
    pub order: u8,
    /// How near is near: less than this above the reference's own.
    pub within: Db,
    /// Columns.
    pub columns: u32,
    /// The lowest and the highest frequency of them.
    pub span: FreqRange,
}

/// What the curves of a [`SweepData`](super::SweepData) say. Worked out from the curves as
/// served, each time they are; stored nowhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepReadings {
    /// Each order's, as `SweepData::harmonics` lists them.
    pub harmonics: Vec<CurveReadings>,
    /// When each order's impulse arrives, re the linear response's arrival (negative:
    /// before it).
    pub harmonic_arrivals: Vec<Seconds>,
    /// THD's.
    pub thd: CurveReadings,
    /// THD at 100 Hz, 1 kHz and 10 kHz.
    pub thd_at: Vec<DistortionAt>,
    /// The reference input's own orders', as `SweepData::reference_harmonics` lists them;
    /// empty without.
    pub reference_harmonics: Vec<CurveReadings>,
    /// Every order that comes near the reference's own somewhere.
    pub near_reference: Vec<NearReference>,
    /// The lowest noise floor of the orders per column, dB re the fundamental: under it every
    /// order is within the noise. NaN where no order's floor was measured.
    pub lowest_floor: Vec<f32>,
    /// Each crosstalk input's, as `SweepData::crosstalk` lists them.
    pub crosstalk: Vec<CrosstalkReadings>,
}

/// The peaks an impulse response's dB views are relative to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IrPeak {
    /// The largest finite |sample|, in the samples' unit; `None` when every sample is zero.
    pub amplitude: Option<f64>,
    /// The highest finite value of the envelope; `None` without an envelope.
    pub etc: Option<Db>,
}
