//! [`InputContent::Tones`](super::InputContent::Tones): one sine per input, each at its own
//! frequency and level, so every input's meters and spectra carry a signal that tells the
//! inputs apart.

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
/// eight inputs, and 6 dB lower on the second 64 (where the frequencies repeat).
pub fn tone_dbfs(device_channel: u16) -> f64 {
    -12.0 - 4.0 * f64::from(device_channel % 8) - 6.0 * f64::from((device_channel / 64) % 2)
}

/// Per-input phasors, preallocated: [`Self::seek`] sets each to its exact phase at a block's
/// first frame (two trig calls per input per block), [`Self::next`] rotates it one sample
/// (four multiplies), so the per-sample cost stays far below a `sin` call while the phase
/// error cannot grow past one block.
pub(super) struct Tones {
    rate: u64,
    hz: Box<[u64]>,
    amp: Box<[f64]>,
    /// `cos ω`, `sin ω` per input.
    step: Box<[[f64; 2]]>,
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
            phase: vec![[1.0, 0.0]; inputs].into_boxed_slice(),
            hz,
            step,
        }
    }

    /// Places every phasor at sample index `n`.
    pub(super) fn seek(&mut self, n: u64) {
        for (p, &f) in self.phase.iter_mut().zip(self.hz.iter()) {
            // Whole cycles drop out: only `f·n mod rate` of the phase is left, exactly.
            let cycles =
                (u128::from(f) * u128::from(n) % u128::from(self.rate)) as f64 / self.rate as f64;
            let phi = std::f64::consts::TAU * cycles;
            *p = [phi.cos(), phi.sin()];
        }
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
        let pairs: std::collections::BTreeSet<(u32, i64)> = (0..128)
            .map(|c| (tone_hz(c), tone_dbfs(c) as i64))
            .collect();
        assert_eq!(pairs.len(), 128, "no two of 128 inputs alike");

        let rate = 96_000;
        let mut t = Tones::new(3, rate);
        let n0 = 123_456_789_u64;
        t.seek(n0);
        for k in 0..4096u64 {
            for i in 0..3 {
                let f = f64::from(tone_hz(i as u16));
                let want = 10f64.powf(tone_dbfs(i as u16) / 20.0)
                    * (std::f64::consts::TAU * f * ((n0 + k) as f64) / f64::from(rate)).sin();
                let got = f64::from(t.next(i));
                assert!(
                    (got - want).abs() < 1e-5,
                    "input {i} at {k}: {got} vs {want}"
                );
            }
        }
    }
}
