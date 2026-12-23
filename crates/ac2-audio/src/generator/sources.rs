//! Simple signal sources for tests and checks.

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2, TAU};

use super::{SignalSource, SourceLevel};
use crate::rng::Rng;

/// A sine at a fixed frequency and peak amplitude. Mainly for tests and checks.
#[derive(Debug, Clone)]
pub struct Sine {
    phase: f64,
    step: f64,
    peak: f64,
}

impl Sine {
    /// Sine of `freq_hz` at `sample_rate`, peak amplitude `peak` (full scale = 1.0).
    pub fn new(freq_hz: f64, sample_rate: u32, peak: f64) -> Self {
        Self {
            phase: 0.0,
            step: TAU * freq_hz / f64::from(sample_rate.max(1)),
            peak,
        }
    }

    /// What the sine declares to its slot: RMS peak/√2, crest √2.
    pub fn level(&self) -> SourceLevel {
        SourceLevel::fixed(self.peak * FRAC_1_SQRT_2, SQRT_2)
    }
}

impl SignalSource for Sine {
    fn fill(&mut self, out: &mut [f32]) {
        for v in out {
            *v = (self.peak * self.phase.sin()) as f32;
            self.phase += self.step;
            if self.phase >= TAU {
                self.phase -= TAU;
            }
        }
    }

    fn sweeps(&self) -> bool {
        false
    }
}

/// Seeded Gaussian white noise at a given RMS. Mainly for tests and checks: broadband, so
/// a loopback correlation has one sharp peak.
#[derive(Debug, Clone)]
pub struct WhiteNoise {
    rng: Rng,
    rms: f64,
}

impl WhiteNoise {
    /// White noise with RMS `rms` (full scale = 1.0) from `seed`.
    pub fn new(rms: f64, seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            rms,
        }
    }
}

impl SignalSource for WhiteNoise {
    fn fill(&mut self, out: &mut [f32]) {
        for v in out {
            *v = (self.rms * self.rng.gaussian()) as f32;
        }
    }

    fn sweeps(&self) -> bool {
        false
    }
}
