//! The level a spectrum holds over the audio band: read when no generator
//! sine is read from the spectrum.

use serde::{Deserialize, Serialize};

use crate::model::FreqRange;

/// The spectrum's level over `band`. Read from the averaged power at full resolution
/// (before display smoothing and the display's tone-level or density scaling, so either
/// shows the same figure): the power of the bins in the band, each by the share of its
/// width inside, over the window's noise bandwidth.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecNoise {
    /// 20 Hz to the lower of 20 kHz and fs/2; the lower edge raised to the first bin above
    /// DC's main lobe when an FFT this short spreads DC past 20 Hz.
    pub band: FreqRange,
    /// The level, or why there is none yet.
    pub reading: NoiseReading,
}

/// The lowest level a noise reading carries, in its scale. Only a power of exactly zero
/// (digital silence) is lower: it is sent as this, never as −∞.
pub const NOISE_DB_MIN: f64 = -400.0;

/// The band's level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoiseReading {
    /// The average has filled.
    Read {
        /// Level over the band in the frame's `scale` (dBFS or dB SPL): calibration and
        /// mic curve applied as the spectrum shows them.
        level: f64,
    },
    /// The average has not filled since the measurement started, its average was reset or
    /// its input restarted: it holds fewer frames than its setting asks for.
    Settling,
}
