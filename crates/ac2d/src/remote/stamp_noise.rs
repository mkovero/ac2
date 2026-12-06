//! Capture-stamp noise for tests, as `ServoConfig::cross_rig()` models it: a first-order
//! Gauss–Markov wander of 33 µs sd and 100 s correlation time, and 7 µs of white noise on
//! each one-second stamp. A servo fed noiseless stamps cannot show a false engage or a rate
//! that moves.
//!
//! On top, optionally, the latency swings of a host whose audio callback's wake latency
//! changes level as its load changes: once an hour, at a random moment, a level of 50–110 µs
//! of either sign held for 5–79 s. The size is a scheduling delay of the order of a tenth of a
//! millisecond, the length that of a burst of other work on the host; neither clock moves.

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
    /// Seconds per frame, and time since the start, s.
    dt: f64,
    t: f64,
    /// Latency swings: the current hour's (from s, until s, level s), drawn as the hour
    /// begins.
    swings: Option<(f64, f64, f64)>,
    /// Swings come from this time on, s.
    swings_from: f64,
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
            dt,
            t: 0.0,
            swings: None,
            swings_from: 0.0,
        };
        // Started in its stationary spread, not at zero.
        n.wander_s = WANDER_SD_S * n.gaussian();
        n
    }

    /// With a wander of `sd_s` sd instead, the correlation time kept.
    pub(crate) fn wander(mut self, sd_s: f64) -> Self {
        self.drive_s = sd_s * (1.0 - self.keep * self.keep).sqrt();
        self.wander_s = sd_s * self.gaussian();
        self
    }

    /// With the hourly latency swings on top.
    pub(crate) fn swinging(mut self) -> Self {
        self.swings = Some((0.0, 0.0, 0.0));
        self
    }

    /// With the hourly latency swings on top from hour `hours` on, the stamps quiet before.
    pub(crate) fn swinging_from(mut self, hours: u32) -> Self {
        self.swings_from = f64::from(hours) * 3600.0;
        self.swinging()
    }

    /// The next frame's stamp error, s.
    pub(crate) fn next_s(&mut self) -> f64 {
        const HOUR: f64 = 3600.0;
        let t = self.t;
        self.t += self.dt;
        let level = match self.swings {
            None => 0.0,
            Some(mut w) => {
                if (t / HOUR).floor() != ((t - self.dt) / HOUR).floor() || t == 0.0 {
                    let size = (50.0 + 60.0 * self.uniform()) * 1e-6;
                    let sign = if self.uniform() < 0.5 { -1.0 } else { 1.0 };
                    let len = 5.0 + 74.0 * self.uniform();
                    let from = (t / HOUR).floor() * HOUR + (HOUR - len) * self.uniform();
                    w = (from, from + len, sign * size);
                    self.swings = Some(w);
                }
                if (w.0..w.1).contains(&t) && t >= self.swings_from {
                    w.2
                } else {
                    0.0
                }
            }
        };
        self.wander_s = self.keep * self.wander_s + self.drive_s * self.gaussian();
        self.wander_s + self.white_s * self.gaussian() + level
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
