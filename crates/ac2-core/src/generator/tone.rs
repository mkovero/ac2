//! The frequency of a playing sine, changed from any thread without a new source.

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{GeneratorError, check_freq};

/// Thread-safe handle on a sine's frequency. A change only replaces the phase increment the
/// generator adds per sample, taken at its next [`super::Generator::fill`]: the phase runs
/// on from where it is, so the waveform has no step and its amplitude (and with it the
/// level and the peak the output limit admitted) stays exactly as it was.
#[derive(Debug, Clone)]
pub struct ToneControl {
    /// Phase increment per sample, radians, as f64 bits.
    inc: Arc<AtomicU64>,
    fs: f64,
}

impl ToneControl {
    pub(super) fn new(freq_hz: f64, fs: f64) -> Self {
        Self {
            inc: Arc::new(AtomicU64::new((TAU * freq_hz / fs).to_bits())),
            fs,
        }
    }

    /// The phase increment per sample now set.
    #[inline]
    pub(super) fn inc(&self) -> f64 {
        f64::from_bits(self.inc.load(Ordering::Acquire))
    }

    /// Plays the sine at `freq_hz` from the next block on; refuses a frequency the
    /// generator would refuse to start with (not finite, not above 0, not below fs/2).
    pub fn set_freq_hz(&self, freq_hz: f64) -> Result<(), GeneratorError> {
        check_freq(freq_hz, self.fs)?;
        self.inc
            .store((TAU * freq_hz / self.fs).to_bits(), Ordering::Release);
        Ok(())
    }

    /// The frequency now set, Hz.
    pub fn freq_hz(&self) -> f64 {
        self.inc() * self.fs / TAU
    }
}
