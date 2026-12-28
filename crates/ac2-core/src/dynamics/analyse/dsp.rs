//! Envelope arithmetic of the dynamics analysis: the mixers, the one-period boxcar of the
//! fundamental, the 4-period Hann of the harmonics, and the thump low-pass.

use std::f64::consts::{PI, TAU};

use num_complex::Complex64;

use crate::weighting::Biquad;

/// Harmonics read besides the fundamental: `k = 2 ..= 5`.
pub(super) const HARMONICS: usize = 4;

/// Running sums are recomputed from scratch this often (samples): adding and subtracting
/// terms of order 1 for minutes would otherwise walk the sum by rounding.
const RESYNC: u32 = 4096;

/// Powers of `e^{−j2π/(4P)}`. Every mixer of the analysis is one: the carrier
/// (`e^{−j2πv/P}`), its harmonics, and the Hann window's two shifted copies
/// (`e^{−j2π(4k ∓ 1)v/(4P)}`). A mixer's phase depends only on the absolute sample index
/// modulo 4P, so blocks, steps and the streaming and per-step passes all share one phase.
#[derive(Debug, Clone)]
pub(super) struct Mixers {
    p: usize,
    tab: Vec<Complex64>,
}

impl Mixers {
    pub(super) fn new(p: usize) -> Self {
        let n = 4 * p;
        Self {
            p,
            tab: (0..n)
                .map(|m| Complex64::from_polar(1.0, -TAU * m as f64 / n as f64))
                .collect(),
        }
    }

    /// The carrier period, samples.
    pub(super) fn period(&self) -> usize {
        self.p
    }

    /// `e^{−j2π q v / (4P)}`.
    #[inline]
    pub(super) fn at(&self, q: usize, v: u64) -> Complex64 {
        let n = self.tab.len();
        self.tab[(q * (v % n as u64) as usize) % n]
    }

    /// The carrier mixer `e^{−j2πv/P}`.
    #[inline]
    pub(super) fn carrier(&self, v: u64) -> Complex64 {
        self.at(4, v)
    }
}

/// Samples addressed by absolute index: `x[i]` is sample `abs0 + i`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Signal<'a> {
    pub(super) x: &'a [f32],
    pub(super) abs0: u64,
}

impl Signal<'_> {
    #[inline]
    pub(super) fn get(&self, v: u64) -> f64 {
        f64::from(self.x[(v - self.abs0) as usize])
    }
}

/// The fundamental's complex envelope at `u`, scaled so its magnitude is the carrier's peak
/// amplitude: the signal mixed down and averaged over one period centred on `u` — `P + 1`
/// samples with half weight at both ends, so the window is symmetric about `u` (no group
/// delay) and still exactly one period long, which cancels the carrier's image and every
/// harmonic of a steady tone.
pub(super) fn centred_at(s: Signal<'_>, u: u64, mx: &Mixers) -> Complex64 {
    let h = (mx.p / 2) as u64;
    let mut acc = Complex64::new(0.0, 0.0);
    for v in u - h..=u + h {
        let w = if v == u - h || v == u + h { 0.5 } else { 1.0 };
        acc += mx.carrier(v) * (w * s.get(v));
    }
    acc * (2.0 / mx.p as f64)
}

/// [`centred_at`] sliding one sample at a time. It holds no reference to the audio, which
/// every call passes, so a pass can stop between blocks and resume on the same sums.
#[derive(Debug, Clone)]
pub(super) struct Boxcar {
    u: u64,
    /// Full-weight sum over `[u − P/2, u + P/2]`.
    sum: Complex64,
    since: u32,
}

impl Boxcar {
    pub(super) fn new(s: Signal<'_>, mx: &Mixers, u: u64) -> Self {
        let mut b = Self {
            u,
            sum: Complex64::new(0.0, 0.0),
            since: 0,
        };
        b.sync(s, mx);
        b
    }

    #[inline]
    fn term(s: Signal<'_>, mx: &Mixers, v: u64) -> Complex64 {
        mx.carrier(v) * s.get(v)
    }

    fn sync(&mut self, s: Signal<'_>, mx: &Mixers) {
        let h = (mx.p / 2) as u64;
        self.sum = (self.u - h..=self.u + h)
            .map(|v| Self::term(s, mx, v))
            .sum();
        self.since = 0;
    }

    /// The envelope at the current sample.
    #[inline]
    pub(super) fn value(&self, s: Signal<'_>, mx: &Mixers) -> Complex64 {
        let h = (mx.p / 2) as u64;
        (self.sum - 0.5 * (Self::term(s, mx, self.u - h) + Self::term(s, mx, self.u + h)))
            * (2.0 / mx.p as f64)
    }

    #[inline]
    pub(super) fn advance(&mut self, s: Signal<'_>, mx: &Mixers) {
        let h = (mx.p / 2) as u64;
        self.sum += Self::term(s, mx, self.u + h + 1) - Self::term(s, mx, self.u - h);
        self.u += 1;
        self.since += 1;
        if self.since >= RESYNC {
            self.sync(s, mx);
        }
    }
}

/// The complex envelopes of harmonics 2 … 5 under a Hann window of 4 periods centred on the
/// current sample, scaled to peak amplitude, sliding one sample at a time.
///
/// A centred Hann of length 4P is `w(m) = ½ + ¼(e^{jθm} + e^{−jθm})`, `θ = 2π/(4P)`, for
/// `m = v − u ∈ [−2P, 2P)` (zero at both ends), so the windowed mix is three plain running
/// sums: one at `k·f_c` and one a quarter of the carrier on either side. A Hann of 4 periods
/// puts the fundamental 4 bins from harmonic 2 and every other harmonic, on its zeros: a
/// steady fundamental leaks nothing, and a moving one far less than through a boxcar.
///
/// Halfway between two harmonics the same window is two bins from either, on the zeros of
/// both: what a steady tone and its harmonics leave there is nothing, and what is left is the
/// input's noise, in the bandwidth and at the time the harmonics are read in.
#[derive(Debug, Clone)]
pub(super) struct HannBank {
    u: u64,
    /// Per harmonic: the sums at `4k`, `4k − 1` and `4k + 1` quarter-carriers.
    sums: [[Complex64; 3]; HARMONICS],
    /// Table index of each mixer at `u − 2P`, which is also its index at `u + 2P`: the two
    /// samples entering and leaving the window are 4P apart, a whole period of every mixer.
    idx: [[usize; 3]; HARMONICS],
    /// The sums and indices the points halfway need besides ([`HALFWAY`]).
    halfway: [(Complex64, usize); HARMONICS + 1],
    since: u32,
}

/// Steps through the table of the points halfway above harmonics 2 … 5, `4k + 2`, and of the
/// last one's upper neighbour; the other neighbours are the harmonics' own.
const HALFWAY: [usize; HARMONICS + 1] = [10, 14, 18, 22, 23];

/// The mixers' steps through the table per sample: `4k`, `4k − 1`, `4k + 1`.
const fn steps(j: usize) -> [usize; 3] {
    let q = 4 * (j + 2);
    [q, q - 1, q + 1]
}

impl HannBank {
    pub(super) fn new(s: Signal<'_>, mx: &Mixers, u: u64) -> Self {
        let mut b = Self {
            u,
            sums: [[Complex64::new(0.0, 0.0); 3]; HARMONICS],
            idx: [[0; 3]; HARMONICS],
            halfway: [(Complex64::new(0.0, 0.0), 0); HARMONICS + 1],
            since: 0,
        };
        b.sync(s, mx);
        b
    }

    fn sync(&mut self, s: Signal<'_>, mx: &Mixers) {
        let two_p = 2 * mx.p as u64;
        let n = mx.tab.len() as u64;
        let first = self.u - two_p;
        let last = self.u + two_p;
        let index = |q: usize| ((q as u64 * (first % n)) % n) as usize;
        let sum = |q: usize| (first..last).map(|v| mx.at(q, v) * s.get(v)).sum();
        for j in 0..HARMONICS {
            for (m, q) in steps(j).into_iter().enumerate() {
                self.idx[j][m] = index(q);
                self.sums[j][m] = sum(q);
            }
        }
        self.halfway = HALFWAY.map(|q| (sum(q), index(q)));
        self.since = 0;
    }

    /// Peak amplitude of harmonics 2 … 5 around the current sample.
    #[inline]
    pub(super) fn value(&self, mx: &Mixers) -> [f64; HARMONICS] {
        // The window's Σw is 2P; a cosine of amplitude A mixes to A/2 · Σw = A·P.
        let rot = mx.at(1, self.u);
        let p = mx.p as f64;
        self.sums
            .map(|s| ((0.5 * s[0] + 0.25 * rot * s[1] + 0.25 * rot.conj() * s[2]) / p).norm())
    }

    /// The complex envelopes at 2½, 3½, 4½ and 5½ times the carrier, on [`Self::value`]'s scale.
    #[inline]
    pub(super) fn between(&self, mx: &Mixers) -> [Complex64; HARMONICS] {
        let rot = mx.at(1, self.u);
        let p = mx.p as f64;
        std::array::from_fn(|j| {
            let below = self.sums[j][2];
            let above = self
                .sums
                .get(j + 1)
                .map_or(self.halfway[HARMONICS].0, |s| s[1]);
            (0.5 * self.halfway[j].0 + 0.25 * rot * below + 0.25 * rot.conj() * above) / p
        })
    }

    #[inline]
    pub(super) fn advance(&mut self, s: Signal<'_>, mx: &Mixers) {
        let two_p = 2 * mx.p as u64;
        let n = mx.tab.len();
        let d = s.get(self.u + two_p) - s.get(self.u - two_p);
        for j in 0..HARMONICS {
            for (m, q) in steps(j).into_iter().enumerate() {
                let i = self.idx[j][m];
                self.sums[j][m] += mx.tab[i] * d;
                let next = i + q;
                self.idx[j][m] = if next >= n { next - n } else { next };
            }
        }
        for ((sum, i), q) in self.halfway.iter_mut().zip(HALFWAY) {
            *sum += mx.tab[*i] * d;
            let next = *i + q;
            *i = if next >= n { next - n } else { next };
        }
        self.u += 1;
        self.since += 1;
        if self.since >= RESYNC {
            self.sync(s, mx);
        }
    }
}

/// An 8th-order Butterworth low-pass at `fc`: four RBJ sections prewarped at the corner, one
/// per pole pair, `Q = 1 / (2 cos((2i + 1)π/16))`.
pub(super) fn butterworth_lowpass_8(fc: f64, fs: f64) -> [Biquad; 4] {
    let w0 = TAU * fc / fs;
    let (sin, cos) = w0.sin_cos();
    std::array::from_fn(|i| {
        let q = 1.0 / (2.0 * ((2 * i + 1) as f64 * PI / 16.0).cos());
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b0 = (1.0 - cos) / 2.0 / a0;
        Biquad::new(
            [b0, (1.0 - cos) / a0, b0],
            [-2.0 * cos / a0, (1.0 - alpha) / a0],
        )
    })
}

/// Runs `x` through a cascade.
#[inline]
pub(super) fn cascade(f: &mut [Biquad; 4], x: f64) -> f64 {
    f.iter_mut().fold(x, |y, b| b.process_sample(y))
}

/// Median; NaN sorts last, so a few NaN do not make it NaN.
pub(super) fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let m = v.len() / 2;
    let (_, x, _) = v.select_nth_unstable_by(m, f64::total_cmp);
    *x
}

/// The mean time of the step in `|X₁|` around `at`: the centroid of its rise over two
/// periods either side.
pub(super) fn rise_centroid(x: Signal<'_>, at: u64, p: u64, mx: &Mixers) -> f64 {
    let from = at - 2 * p;
    let mut b = Boxcar::new(x, mx, from);
    let first = b.value(x, mx).norm();
    let mut prev = first;
    let mut moment = 0.0;
    for u in from + 1..=at + 2 * p {
        b.advance(x, mx);
        let v = b.value(x, mx).norm();
        moment += (u as f64 - 0.5) * (v - prev);
        prev = v;
    }
    moment / (prev - first)
}

/// Noise alone passes [`carries_carrier`] and [`noise_reach`] with this probability: the
/// false-peak probability of the delay finder's detection floor (`delay::Tuning::p_fa`).
const CARRIER_FALSE_ALARM: f64 = 1e-3;

/// How many times its own estimate a mean noise power reaches with probability
/// [`CARRIER_FALSE_ALARM`], where the mean holds `n` independent powers and the estimate `m`.
/// Each is exponentially distributed, so the ratio of the two means is F-distributed with
/// `2n` and `2m` degrees of freedom; Paulson's approximation takes the cube root of each mean
/// for normal, and the ratio's quantile is the root `x³` of the quadratic that leaves.
pub(super) fn noise_reach(n: f64, m: f64) -> f64 {
    /// The normal distribution's 1 − 10⁻³ quantile.
    const Z: f64 = 3.0902;
    let (a, b) = (1.0 / (9.0 * n), 1.0 / (9.0 * m));
    let (p, q) = (1.0 - a, 1.0 - b);
    let lead = q * q - Z * Z * b;
    let root = p * q + (p * p * q * q - lead * (p * p - Z * Z * a)).sqrt();
    (root / lead).powi(3)
}

/// A burst's end and a rest's end are readings of the carrier only where the input holds it
/// steadily over this many periods up to there. An analogue mute leaves noise, which has a
/// level but no gain. Over 28 periods noise passes for a carrier, one time in a thousand,
/// with a mean turn of length √(ln 1000 / 28) = ½: halfway between noise's 0 and a carrier's 1.
pub(super) const CARRIER_PERIODS: u64 = 28;

/// One cycle of 50 Hz mains, s: over it the hum's phasors cancel, whatever its harmonics.
const HUM_SECONDS: f64 = 0.020;

/// The least periods hum is told from the carrier over: it cancels between them where the
/// carrier is itself as slow as the hum.
const HUM_PERIODS: u64 = 4;

/// The least |Σz| / Σ|z| of a carrier's phasors `z`, which all point one way: over 1.2 hum
/// cycles (60 Hz in [`HUM_SECONDS`]) hum leaves at most 0.23.
const HELD: f64 = 0.5;

/// Whether `x` holds the carrier steadily over `[from, to)`: its one-period phasors, a
/// period apart, turn by the same angle from each to the next. A carried sine does so at
/// any level, delay or gain reduction, so the mean of the unit turns has a length near 1.
/// Noise turns at random: over N independent turns the mean's length R has
/// P(R > r) ≈ e^{−N·r²}, so a length above √(ln(1/p)/N) is noise with probability p. With
/// too few periods to tell (that bound at 1 or more) the carrier counts as held: absence is
/// claimed only on evidence. A silent input carries nothing.
///
/// Mains hum turns steadily too: a period of a faster carrier sees a stretch of its slope,
/// whose phasor keeps its angle until the slope reverses. So the phasors must also point one
/// way ([`HELD`]) at the stretch's end, over [`CARRIER_PERIODS`] and over a hum cycle: the
/// shorter span sees a hum that a mute left late in the longer one, where the louder carrier
/// before it would outweigh it. A stretch shorter than a span is read on past `to`: the
/// carrier plays on there at another level, in the same phase. Hum within about 2 % of the
/// carrier's frequency (0.6 of a turn over 28 periods) is a carrier to this test.
pub(super) fn carries_carrier(x: Signal<'_>, from: u64, to: u64, fs: f64, mx: &Mixers) -> bool {
    let p = mx.period() as u64;
    let hum = ((HUM_SECONDS * fs).round() as u64).max(HUM_PERIODS * p);
    let points_one_way = |span: u64| {
        let lo = to.saturating_sub(span).max(from);
        if lo + span + p / 2 > x.abs0 + x.x.len() as u64 {
            // Not enough audio to tell.
            return true;
        }
        let (mut sum, mut total) = (Complex64::new(0.0, 0.0), 0.0);
        for u in (lo..lo + span).step_by(mx.period()) {
            let z = centred_at(x, u, mx);
            sum += z;
            total += z.norm();
        }
        sum.norm() > HELD * total
    };
    let z: Vec<Complex64> = (from..to)
        .step_by(mx.period())
        .map(|u| centred_at(x, u, mx))
        .collect();
    let mut sum = Complex64::new(0.0, 0.0);
    let mut n = 0usize;
    for w in z.windows(2) {
        let turn = w[1] * w[0].conj();
        let m = turn.norm();
        if m > 0.0 {
            sum += turn / m;
            n += 1;
        }
    }
    if n == 0 {
        // Periods read and every one silent: nothing is carried.
        return z.len() < 2;
    }
    let bound = ((1.0 / CARRIER_FALSE_ALARM).ln() / n as f64).sqrt();
    (bound >= 1.0 || sum.norm() / n as f64 > bound)
        && points_one_way(CARRIER_PERIODS * p)
        && points_one_way(hum)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(p: usize, n: usize, k: usize, amp: f64, phase: f64) -> Vec<f32> {
        (0..n)
            .map(|v| (amp * (TAU * (k * v) as f64 / p as f64 + phase).sin()) as f32)
            .collect()
    }

    #[test]
    fn boxcar_reads_the_peak_amplitude_and_ignores_harmonics() {
        let p = 48;
        let mx = Mixers::new(p);
        let mut x = tone(p, 4000, 1, 0.5, 0.3);
        for (a, b) in x.iter_mut().zip(tone(p, 4000, 3, 0.1, 1.0)) {
            *a += b;
        }
        let s = Signal { x: &x, abs0: 1000 };
        let mut b = Boxcar::new(s, &mx, 1100);
        for u in 1100..4000 {
            let direct = centred_at(s, u, &mx);
            assert!((b.value(s, &mx) - direct).norm() < 1e-9);
            assert!((direct.norm() - 0.5).abs() < 1e-6, "{}", direct.norm());
            b.advance(s, &mx);
        }
    }

    #[test]
    fn hann_bank_reads_harmonics_without_fundamental_leakage() {
        let p = 48;
        let mx = Mixers::new(p);
        let mut x = tone(p, 4000, 1, 1.0, 0.3);
        for (a, b) in x.iter_mut().zip(tone(p, 4000, 3, 0.01, 1.0)) {
            *a += b;
        }
        let s = Signal { x: &x, abs0: 0 };
        let mut h = HannBank::new(s, &mx, 500);
        for _ in 0..5000 - 500 - 4 * p - 1 {
            let v = h.value(&mx);
            assert!(v[0] < 1e-7 && v[2] < 1e-7 && v[3] < 1e-7, "{v:?}");
            assert!((v[1] - 0.01).abs() < 1e-7, "{v:?}");
            h.advance(s, &mx);
            if h.u + 2 * p as u64 >= 4000 {
                break;
            }
        }
    }

    /// Percentage points of the F distribution at 0.1 % (degrees of freedom twice the counts);
    /// the approximation is up to 9 % high for the fewest.
    #[test]
    fn noise_reach_is_the_f_distributions_tail() {
        for (n, m, table) in [
            (1.0, 4.0, 18.49),
            (4.0, 4.0, 12.05),
            (4.0, 10.0, 5.44),
            (5.0, 15.0, 4.24),
            (20.0, 20.0, 2.73),
        ] {
            let got = noise_reach(n, m);
            assert!(
                (got / table - 1.0).abs() < 0.1,
                "{n} {m}: {got}, table {table}"
            );
        }
    }

    /// Halfway between the harmonics a tone and its harmonics leave nothing, and white noise
    /// the power it leaves at the harmonics.
    #[test]
    fn halfway_between_harmonics_only_noise_is_left() {
        let p = 48;
        let mx = Mixers::new(p);
        let n = 48_000;
        let mut tones = vec![0f32; n];
        for (k, amp) in [(1, 0.5), (2, 0.1), (3, 0.05), (4, 0.02), (5, 0.1), (6, 0.1)] {
            for (a, b) in tones.iter_mut().zip(tone(p, n, k, amp, k as f64)) {
                *a += b;
            }
        }
        let dirt = noise(n, 1e-3, 5);
        let mean = |x: &[f32]| {
            let s = Signal { x, abs0: 0 };
            let mut b = HannBank::new(s, &mx, 500);
            let (mut on, mut off) = (0.0, 0.0);
            for _ in 500..n - 500 {
                on += b.value(&mx).iter().map(|v| v * v).sum::<f64>();
                off += b.between(&mx).iter().map(|z| z.norm_sqr()).sum::<f64>();
                b.advance(s, &mx);
            }
            (on / (n - 1000) as f64, off / (n - 1000) as f64)
        };
        assert!(mean(&tones).1 < 1e-14, "{:?}", mean(&tones));
        let (on, off) = mean(&dirt);
        assert!((10.0 * (on / off).log10()).abs() < 0.5, "{on} {off}");
    }

    /// Uniform noise in ±`amp` from a xorshift seeded with `seed`.
    fn noise(n: usize, amp: f64, seed: u64) -> Vec<f32> {
        let mut s = seed | 1;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (amp * ((s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0)) as f32
            })
            .collect()
    }

    #[test]
    fn noise_and_silence_carry_no_carrier_and_a_buried_tone_does() {
        let p = 48;
        let mx = Mixers::new(p);
        let n = 48_000;
        for seed in 1..20 {
            let x = noise(n, 0.01, seed);
            let s = Signal { x: &x, abs0: 0 };
            assert!(
                !carries_carrier(s, 100, n as u64 - 100, 48_000.0, &mx),
                "seed {seed}"
            );
        }
        let silent = vec![0.0f32; n];
        let s = Signal {
            x: &silent,
            abs0: 0,
        };
        assert!(!carries_carrier(s, 100, n as u64 - 100, 48_000.0, &mx));
        // A tone 10 dB under the noise's RMS still turns steadily from period to period.
        let mut x = noise(n, 0.01, 7);
        let rms = 0.01 / 3f64.sqrt();
        for (a, b) in x
            .iter_mut()
            .zip(tone(p, n, 1, rms * 0.316 * 2f64.sqrt(), 0.4))
        {
            *a += b;
        }
        let s = Signal { x: &x, abs0: 0 };
        assert!(carries_carrier(s, 100, n as u64 - 100, 48_000.0, &mx));
        // Too few periods to tell: not claimed absent.
        let x = noise(4 * p, 0.01, 3);
        let s = Signal { x: &x, abs0: 0 };
        assert!(carries_carrier(s, 30, 3 * p as u64, 48_000.0, &mx));
    }

    /// Mains hum of amplitude 1 at `f` Hz with `third` of its third and `second` of its second
    /// harmonic.
    fn hum(n: usize, fs: f64, f: f64, (second, third): (f64, f64), phase: f64) -> Vec<f64> {
        (0..n)
            .map(|v| {
                let a = TAU * f * v as f64 / fs + phase;
                a.sin() + second * (2.0 * a + 1.0).sin() + third * (3.0 * a + 0.5).sin()
            })
            .collect()
    }

    /// Hum and noise carry no carrier, over a rest's end, a burst's, or a burst shorter than a
    /// hum cycle, wherever its slope reverses; also where they began 25 ms before the end,
    /// after a burst 40 dB louder. A carrier does, however its gain moves, a little off its
    /// frequency, with a hum of twice its level under it.
    #[test]
    fn hum_carries_no_carrier_and_a_moving_one_does() {
        // 40 Hz, 100 Hz, 1 kHz, 4 kHz; 9.6 kHz.
        for (p, fs) in [
            (1200usize, 48_000.0),
            (480, 48_000.0),
            (48, 48_000.0),
            (12, 48_000.0),
            (20, 192_000.0),
        ] {
            let mx = Mixers::new(p);
            let n = 48_000 + 4 * p;
            let to = 40_000u64;
            let burst = (0.005 * fs) as u64;
            let near = n as u64 - 30 * p as u64 - 100;
            for f in [50.0, 60.0] {
                for harmonics in [(0.0, 0.0), (0.3, 0.0), (0.0, 0.5), (0.5, 1.0)] {
                    // The second harmonic of 50 Hz is the 100 Hz carrier.
                    if p == 480 && f == 50.0 && harmonics.0 > 0.0 {
                        continue;
                    }
                    for k in 0..24 {
                        let phase = TAU * f64::from(k) / 24.0;
                        let h = hum(n, fs, f, harmonics, phase);
                        let dirt = noise(n, 1e-3, k as u64 + 1);
                        let mut x: Vec<f32> = h
                            .iter()
                            .zip(&dirt)
                            .map(|(a, b)| 1e-3 * *a as f32 + 0.01 * b)
                            .collect();
                        let what = format!("{p} {f} {harmonics:?} {k}");
                        for (from, to) in [(10_000, to), (to - 28 * p as u64, to)] {
                            let s = Signal { x: &x, abs0: 0 };
                            assert!(!carries_carrier(s, from, to, fs, &mx), "{what} {from}");
                        }
                        let start = near.min(to);
                        let s = Signal { x: &x, abs0: 0 };
                        if p <= 48 {
                            assert!(!carries_carrier(s, start, start + burst, fs, &mx), "{what}");
                        }
                        let at = to as usize - (0.025 * fs) as usize;
                        for (v, a) in x[..at].iter_mut().zip(tone(p, at, 1, 0.1, 0.3)) {
                            *v += a;
                        }
                        let s = Signal { x: &x, abs0: 0 };
                        if p <= 48 {
                            assert!(!carries_carrier(s, 10_000, to, fs, &mx), "{what} late");
                        }
                    }
                }
            }
            for level in [0.5, 1e-4] {
                for ppm in [0.0, 100.0, -100.0] {
                    for (tau, what) in [(1e9, "steady"), (0.001, "1 ms"), (0.02, "20 ms")] {
                        for edge in [to - 100, to - 1000, 20_000] {
                            for k in 0..8 {
                                let h = hum(n, fs, 50.0, (0.0, 0.0), f64::from(k));
                                let x: Vec<f32> = (0..n)
                                    .map(|v| {
                                        let t = (v as f64 - edge as f64) / fs;
                                        // 40 dB of gain reduction taking hold from `edge` on.
                                        let gr = 40.0 * (1.0 - (-t.max(0.0) / tau).exp());
                                        let a = TAU * v as f64 / p as f64 * (1.0 + ppm * 1e-6);
                                        (level * 10f64.powf(-gr / 20.0) * a.sin()) as f32
                                            + if tau > 1.0 && p <= 48 {
                                                (2.0 * level * h[v]) as f32
                                            } else {
                                                0.0
                                            }
                                    })
                                    .collect();
                                let s = Signal { x: &x, abs0: 0 };
                                assert!(
                                    carries_carrier(s, 10_000, to, fs, &mx),
                                    "{p} {level} {ppm} {what} {edge} {k}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lowpass_is_3db_down_at_the_corner_and_48db_per_octave() {
        let fs = 48_000.0;
        let f = butterworth_lowpass_8(200.0, fs);
        let db = |hz: f64| {
            20.0 * f
                .iter()
                .map(|b| b.response(hz, fs))
                .fold(Complex64::new(1.0, 0.0), |a, b| a * b)
                .norm()
                .log10()
        };
        assert!((db(200.0) + 3.01).abs() < 0.05, "{}", db(200.0));
        assert!(db(10.0).abs() < 0.01);
        assert!((db(800.0) + 96.3).abs() < 1.5, "{}", db(800.0));
    }
}
