//! Capture-stamp noise for tests, as `ServoConfig::cross_rig()` models it: a first-order
//! Gauss–Markov wander of 33 µs sd and 100 s correlation time, and 7 µs of white noise on
//! each one-second stamp. A servo fed noiseless stamps cannot show a false engage or a rate
//! that moves.

/// Stamp noise for frames of `frames` samples at `rate`.
#[derive(Debug, Clone)]
pub(crate) struct StampNoise {
    state: u64,
    spare: Option<f64>,
    wander_s: f64,
    /// Per frame: the wander's carry-over and its innovation sd, and the white sd that
    /// averages to the stamp's over a second of frames.
    keep: f64,
    drive_s: f64,
    white_s: f64,
}

const WANDER_SD_S: f64 = 33e-6;
const WANDER_TAU_S: f64 = 100.0;
const STAMP_WHITE_S: f64 = 7e-6;

impl StampNoise {
    pub(crate) fn new(seed: u64, rate: u32, frames: u32) -> Self {
        let dt = f64::from(frames) / f64::from(rate);
        let keep = (-dt / WANDER_TAU_S).exp();
        let mut n = Self {
            state: seed,
            spare: None,
            wander_s: 0.0,
            keep,
            drive_s: WANDER_SD_S * (1.0 - keep * keep).sqrt(),
            white_s: STAMP_WHITE_S * (1.0 / dt).max(1.0).sqrt(),
        };
        // Started in its stationary spread, not at zero.
        n.wander_s = WANDER_SD_S * n.gaussian();
        n
    }

    /// The next frame's stamp error, s.
    pub(crate) fn next_s(&mut self) -> f64 {
        self.wander_s = self.keep * self.wander_s + self.drive_s * self.gaussian();
        self.wander_s + self.white_s * self.gaussian()
    }

    fn uniform(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn gaussian(&mut self) -> f64 {
        if let Some(z) = self.spare.take() {
            return z;
        }
        let r = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        let theta = std::f64::consts::TAU * self.uniform();
        self.spare = Some(r * theta.sin());
        r * theta.cos()
    }
}
