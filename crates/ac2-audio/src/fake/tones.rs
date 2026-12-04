//! [`InputContent::Tones`](super::InputContent::Tones): one sine per input, each at its own
//! frequency and level, so every input's meters and spectra carry a signal that tells the
//! inputs apart.
//!
//! A tone is a frequency in device samples: `f` cycles per `rate` samples of the device's
//! own clock, so in host time a device `ppm` fast plays it at `f · (1 + ppm·1e-6)`.

/// Inputs whose tones are all distinct ([`tone_hz`], [`tone_dbfs`]); a device with tones has
/// at most this many.
pub const TONE_INPUTS: u16 = 1024;

/// Frequency of input `device_channel`'s tone, Hz: eight steps an octave up from 40 Hz,
/// repeating every 64 inputs. An integer, so the phase at any sample index is exact in
/// integer arithmetic however long the device runs.
pub fn tone_hz(device_channel: u16) -> u32 {
    let k = f64::from(device_channel % 64) / 8.0;
    (40.0 * k.exp2()).round() as u32
}

/// Highest [`tone_hz`]: inputs need a rate above twice this.
pub const TONE_MAX_HZ: u32 = 9_390;

/// Peak level of input `device_channel`'s tone, dBFS: −12 dB, 4 dB lower per input over
/// eight inputs, and 2 dB lower for each further 64 (where the frequencies repeat): down to
/// −70 dBFS on input 1024, and every one of [`TONE_INPUTS`] a (frequency, level) of its own.
pub fn tone_dbfs(device_channel: u16) -> f64 {
    -12.0 - 4.0 * f64::from(device_channel % 8) - 2.0 * f64::from(device_channel / 64)
}

/// Per-input phasors, preallocated. Each input keeps its phase as an exact integer,
/// `f·n mod rate`, advanced block by block; [`Self::begin`] sets the phasor from it (two
/// trig calls per input per block) and [`Self::next`] rotates it one sample (four
/// multiplies), so the per-sample cost stays far below a `sin` call while the rotation's
/// rounding cannot build up past one block.
pub(super) struct Tones {
    rate: u64,
    hz: Box<[u64]>,
    amp: Box<[f64]>,
    /// `cos ω`, `sin ω` per input.
    step: Box<[[f64; 2]]>,
    /// `f·n mod rate` per input at sample index `next`.
    whole: Box<[u64]>,
    /// The sample index `whole` is at.
    next: Option<u64>,
    /// `cos φ`, `sin φ` per input, at the next sample.
    phase: Box<[[f64; 2]]>,
}

impl Tones {
    pub(super) fn new(inputs: usize, rate: u32) -> Self {
        let ch = |i: usize| u16::try_from(i).unwrap_or(u16::MAX);
        let hz: Box<[u64]> = (0..inputs).map(|i| u64::from(tone_hz(ch(i)))).collect();
        let step = hz
            .iter()
            .map(|&f| {
                let w = std::f64::consts::TAU * f as f64 / f64::from(rate);
                [w.cos(), w.sin()]
            })
            .collect();
        Self {
            rate: u64::from(rate),
            amp: (0..inputs)
                .map(|i| 10f64.powf(tone_dbfs(ch(i)) / 20.0))
                .collect(),
            whole: vec![0; inputs].into_boxed_slice(),
            next: None,
            phase: vec![[1.0, 0.0]; inputs].into_boxed_slice(),
            hz,
            step,
        }
    }

    /// Starts a run of `frames` samples at index `start`: the phasors at `start`, the
    /// integer phases moved on to `start + frames`. Only a start other than where the last
    /// run ended (lost frames) recomputes the integer phases from the index.
    pub(super) fn begin(&mut self, start: u64, frames: u64) {
        if self.next != Some(start) {
            for (w, &f) in self.whole.iter_mut().zip(self.hz.iter()) {
                *w = (u128::from(f) * u128::from(start) % u128::from(self.rate)) as u64;
            }
        }
        for ((p, w), &f) in self
            .phase
            .iter_mut()
            .zip(self.whole.iter_mut())
            .zip(self.hz.iter())
        {
            let phi = std::f64::consts::TAU * *w as f64 / self.rate as f64;
            *p = [phi.cos(), phi.sin()];
            // f < rate and frames ≪ 2^32: the product fits.
            *w = (*w + f * (frames % self.rate)) % self.rate;
        }
        self.next = Some(start + frames);
    }

    /// Input `i`'s sample at the current index; moves its phasor one sample on.
    pub(super) fn next(&mut self, i: usize) -> f32 {
        let [c, s] = self.phase[i];
        let [wc, ws] = self.step[i];
        self.phase[i] = [c * wc - s * ws, c * ws + s * wc];
        (self.amp[i] * s) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_are_distinct_below_their_bound_and_exact() {
        let hz: Vec<u32> = (0..64).map(tone_hz).collect();
        assert_eq!(hz[0], 40);
        assert_eq!(*hz.iter().max().expect("tones"), TONE_MAX_HZ);
        assert!(hz.windows(2).all(|w| w[0] < w[1]), "{hz:?}");
        let pairs: std::collections::BTreeSet<(u32, i64)> = (0..TONE_INPUTS)
            .map(|c| (tone_hz(c), tone_dbfs(c) as i64))
            .collect();
        assert_eq!(pairs.len(), usize::from(TONE_INPUTS), "no two inputs alike");
        assert_eq!(tone_dbfs(TONE_INPUTS - 1), -70.0);

        let rate = 96_000;
        let mut t = Tones::new(3, rate);
        let want = |i: usize, n: u64| {
            let f = f64::from(tone_hz(i as u16));
            10f64.powf(tone_dbfs(i as u16) / 20.0)
                * (std::f64::consts::TAU * f * (n as f64) / f64::from(rate)).sin()
        };
        // Consecutive blocks carry the integer phase on; a gap (lost frames) re-seeks.
        let mut n = 123_456_789_u64;
        for (block, gap) in [(256u64, 0u64), (256, 0), (100, 0), (256, 777), (256, 0)] {
            n += gap;
            t.begin(n, block);
            for k in 0..block {
                for i in 0..3 {
                    let got = f64::from(t.next(i));
                    let w = want(i, n + k);
                    assert!(
                        (got - w).abs() < 1e-5,
                        "input {i} at {}: {got} vs {w}",
                        n + k
                    );
                }
            }
            n += block;
        }
    }
}
