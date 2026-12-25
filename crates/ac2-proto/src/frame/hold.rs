//! What a measurement's live curve has been at since its hold began (`hold/<meas>/<kind>`):
//! the peak hold, or the band between its lowest and highest levels. Column `i` is column
//! `i` of the measurement's live frame of the same `grid_id`.

use serde::{Deserialize, Serialize};

use crate::model::{CalStatus, LevelScale, SpecLevel};
use crate::topic::HoldKind;
use crate::units::MeasId;

use super::schema::{level_unit, spec_unit};
use super::{FrameData, Unit};

/// What the levels of a spectrum's or an RTA's curve are: levels read under another reading
/// are of another quantity, so the hold starts over with it and is drawn over no other.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldReading {
    /// Unit of the levels.
    pub scale: LevelScale,
    /// Tone level or density; `None` for an RTA's band power.
    pub level: Option<SpecLevel>,
    /// Calibration applied.
    pub cal: CalStatus,
    /// A mic curve was subtracted.
    pub mic_curve: bool,
}

impl HoldReading {
    /// The reading of a live curve's levels; `None` for every frame but a spectrum's and an
    /// RTA's (a transfer function's magnitude is a ratio).
    pub fn of(d: &FrameData) -> Option<Self> {
        match d {
            FrameData::Spec(f) => Some(Self {
                scale: f.meta.scale,
                level: Some(f.meta.level),
                cal: f.meta.cal,
                mic_curve: f.meta.mic_curve,
            }),
            FrameData::Rta(f) => Some(Self {
                scale: f.meta.scale,
                level: None,
                cal: f.meta.cal,
                mic_curve: f.meta.mic_curve,
            }),
            _ => None,
        }
    }
}

/// Hold metadata.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldMeta {
    /// Which hold; the topic's.
    pub hold: HoldKind,
    /// What the levels are; `None` for a transfer function's magnitude, dB.
    pub reading: Option<HoldReading>,
    /// The coherence mask the band's levels were taken under: columns below it were left
    /// out. `None`: every column was taken. Always `None` for a peak hold, which stays when
    /// the mask changes, and for a spectrum or an RTA, which have no coherence.
    pub blank_below: Option<f64>,
}

impl HoldMeta {
    pub(super) fn unit(&self) -> Unit {
        match self.reading {
            None => Unit::Db,
            Some(HoldReading {
                scale,
                level: Some(level),
                ..
            }) => spec_unit(scale, level),
            Some(r) => level_unit(r.scale),
        }
    }
}

/// Hold frame.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldFrame {
    /// Measurement.
    pub meas: MeasId,
    /// Metadata.
    pub meta: HoldMeta,
    /// Highest level per column; NaN where none was taken.
    pub hi: Vec<f32>,
    /// Lowest level per column; present exactly for [`HoldKind::MinMax`].
    pub lo: Option<Vec<f32>>,
}
