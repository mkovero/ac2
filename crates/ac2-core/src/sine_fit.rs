//! Least-squares fit of one steady sine to a block of samples (IEEE 1057, extended by a
//! linear frequency change), and where such a fit starts.
//!
//! # Model
//! With t = n − (N−1)/2 the sample's time from the block's centre and u = t / ((N−1)/2) in
//! [−1, 1], the block is modelled as
//!
//! ```text
//! x[n] ≈ a·cos φ + b·sin φ + C,   φ = 2π (f·t/fs + ρ·(t² − mean t²) / (2·fs²))
//! ```
//!
//! f is the frequency at the centre, ρ its rate of change (Hz/s). Centring t makes the
//! frequency column orthogonal to the phase columns to first order, and taking the mean of
//! t² out of the quadratic term makes the chirp column orthogonal to DC and to the
//! frequency column; scaling t to u keeps every column of one magnitude.
//!
//! # Iteration
//! For the start's (f, ρ) the model is linear in (a, b, C): one pass sums its 3×3 normal
//! equations. Then each pass sums the residual's products with the five columns (cos φ,
//! sin φ, 1, and the phase derivative times u and v = u² − mean u²) and takes a
//! Gauss–Newton step with the normal matrix's diagonal, which is known in closed form; its
//! other entries are of order 1/(2π·cycles), so the steps converge from within ~0.3 bin,
//! quadratically at first and then linearly at that small rate, to where the residual is
//! orthogonal to every column: the least-squares fit. A step that moves the phase and the
//! amplitudes by less than [`CONVERGED_RAD`] ends the iteration.
//!
//! # Arithmetic
//! The phase is evaluated in cycles and reduced to a fraction before it is multiplied by
//! 2π, every [`ANCHOR`] samples; in between it advances by complex rotation. f64 rounding
//! then leaves ~10⁻¹¹ rad of phase error at 20 kHz in a 65 536-sample block, a residual near
//! −225 dBc, and less at lower frequencies. The sums are blocked (per anchor, then per run
//! of anchors) so their rounding grows with the block sizes, not with N.

use std::f64::consts::{PI, TAU};

#[cfg(test)]
pub(crate) mod tests;

/// Fewest cycles of the sine in a block for a fit: below it the frequency, chirp and DC
/// columns are too nearly collinear for the fit to tell them apart.
pub const MIN_CYCLES: f64 = 8.0;

/// A cold start searches for the sine within this relative distance of the nominal
/// frequency (and at least [`START_MIN_BINS`]): two free-running ±100 ppm crystals differ
/// by up to 200 ppm, with half again as margin.
pub const START_PPM: f64 = 300e-6;

/// A cold start's search reaches at least this many bins either side of the nominal, so a
/// sine just past [`START_PPM`] of it is still found and can be told apart.
pub const START_MIN_BINS: f64 = 2.0;

/// The largest bin of a cold start must stand this much above the spectrum's median
/// power, dB, to count as a sine.
pub const PEAK_OVER_MEDIAN_DB: f64 = 40.0;

/// Largest frequency change a clock makes, relative per second: a crystal moves at most
/// ~1 ppm/°C and its case at most ~1 °C/s even at power-up, so ≤ ~1 ppm/s, with ×10
/// margin. Faster is a stimulus changing (a sweep, a retune), not a clock.
pub const CHIRP_MAX: f64 = 10e-6;

/// Gauss–Newton steps before a fit is given up. A steady sine takes 2–6; a second tone of
/// similar level beside it slows the convergence, and takes up to ~25.
const MAX_ITERATIONS: u32 = 32;

/// A step that moves the phase (rad, anywhere in the block) and the amplitudes (re the
/// amplitude) by less than this ends the iteration. What is left after it is that step
/// times the convergence rate (≲ 1/(2π·cycles)), ~10⁻¹² and below the arithmetic floor.
const CONVERGED_RAD: f64 = 1e-10;

/// Samples between exact phase evaluations. Each rotation in between adds a few ulps of
/// error; over 32 steps that is ~10⁻¹⁴ rad, below the rounding of the exact phase itself.
const ANCHOR: usize = 32;

/// Anchors summed into one partial sum before it joins the total.
const RUN: usize = 64;

/// Which parameters the fit frees besides the amplitudes and DC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// Frequency fitted, ρ held at the start's.
    FourParameter,
    /// Frequency and its linear change fitted.
    FiveParameter,
}

/// Where a fit starts: frequency at the block's centre (Hz) and its rate of change (Hz/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitStart {
    pub f: f64,
    pub rho: f64,
}

/// Why a block could not be fitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitError {
    /// Fewer than [`MIN_CYCLES`] cycles of the start frequency in the block, or a start
    /// frequency at or above fs/2 or not positive.
    TooFewCycles,
    /// The normal equations are singular (no sine there to fit).
    Degenerate,
    /// The steps did not settle within the iteration limit, or left the band.
    NotConverged,
}

impl std::fmt::Display for FitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FitError::TooFewCycles => "too few cycles in the block",
            FitError::Degenerate => "no sine to fit",
            FitError::NotConverged => "the fit did not converge",
        })
    }
}

impl std::error::Error for FitError {}

/// A fitted sine: a·cos φ + b·sin φ + C over the block (module documentation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SineFit {
    /// Frequency at the block's centre, Hz.
    pub f: f64,
    /// Rate of change of the frequency, Hz/s.
    pub rho: f64,
    /// Peak amplitude √(a² + b²).
    pub amplitude: f64,
    /// Phase of the cosine at the block's centre, rad.
    pub phase: f64,
    /// DC.
    pub dc: f64,
    /// Gauss–Newton passes taken.
    pub iterations: u32,
    a: f64,
    b: f64,
    fs: f64,
    n: usize,
}

impl SineFit {
    /// Mean square of the sine, A²/2.
    pub fn power(&self) -> f64 {
        0.5 * self.amplitude * self.amplitude
    }

    /// Writes `x` less the fitted sine and DC into `out` (both the block's length) and
    /// returns the mean square of what is left.
    ///
    /// # Panics
    /// If `x` or `out` is not the length of the fitted block.
    pub fn subtract_into(&self, x: &[f64], out: &mut [f64]) -> f64 {
        assert_eq!(x.len(), self.n, "block length");
        assert_eq!(out.len(), self.n, "block length");
        let (a, b, dc) = (self.a, self.b, self.dc);
        let mut sums = Blocked::<1>::default();
        Phase::new(self.n, self.fs, self.f, self.rho).run(|i, c, s, _, _| {
            let r = x[i] - (a * c + b * s + dc);
            out[i] = r;
            sums.add(|acc| acc[0] += r * r);
        });
        sums.total()[0] / self.n as f64
    }

    /// The signal-to-noise ratio a residual of mean square `residual` leaves: A²/2 over
    /// it.
    fn snr(&self, residual: f64) -> f64 {
        if residual > 0.0 {
            self.power() / residual
        } else {
            f64::INFINITY
        }
    }

    /// Standard deviation of `f` (Hz) with `residual` (mean square) as white noise around
    /// the sine: the Cramér–Rao bound √(12 / ((2π)²·SNR·N³))·fs.
    pub fn sigma_f(&self, residual: f64) -> f64 {
        let n = self.n as f64;
        (12.0 / (TAU * TAU * self.snr(residual) * n.powi(3))).sqrt() * self.fs
    }

    /// Standard deviation of `rho` (Hz/s), likewise: a quadratic phase coefficient c₂ (rad
    /// per sample²) is bound by √(180 / (SNR·N⁵)), and ρ = c₂·fs²/π.
    pub fn sigma_rho(&self, residual: f64) -> f64 {
        let n = self.n as f64;
        (180.0 / (self.snr(residual) * n.powi(5))).sqrt() * self.fs * self.fs / PI
    }

    /// Standard deviation of `amplitude` with white noise of mean square `residual`:
    /// √(2σ²/N).
    pub fn sigma_amplitude(&self, residual: f64) -> f64 {
        (2.0 * residual / self.n as f64).sqrt()
    }

    /// The block's duration T, s.
    pub fn duration_s(&self) -> f64 {
        self.n as f64 / self.fs
    }

    /// How far the residual of mean square `residual` can have pulled the fit, when it is
    /// not white but tones (harmonics) a whole number of cycles from the sine.
    ///
    /// The fit is unwindowed: a component of relative amplitude α at Δ bins from the sine
    /// projects onto each column through the rectangular window's transform of that
    /// column. Integrating by parts once, the projection is set by the column's values at
    /// the block's ends over πΔ, divided by the column's mean square:
    ///
    /// - cos φ, sin φ (amplitude, phase): ends 1, mean square 1/2 against the component's
    ///   own 1/2, so δA/A and δφ₀ ≤ α/(πΔ);
    /// - frequency, phase slope u: ends ±1, mean u² = 1/3, so δφ₁ ≤ 3α/(πΔ);
    /// - chirp, v = u² − 1/3: ends 2/3, mean v² = 4/45, so δφ₂ ≤ 7.5α/(πΔ).
    ///
    /// Where in that range the bias falls is set by the component's phase against the
    /// block's ends, which moves from one block to the next: fits of a steady sine with
    /// ordinary distortion disagree by this much where few cycles fill the block. A
    /// harmonic k lies Δ = (k−1)·cycles away, and over any set of them
    /// Σ αₖ/(k−1) ≤ √(Σ αₖ²)·π/√6 < √(2r) (Cauchy–Schwarz, r the residual re the sine's
    /// power), so √(2r)/(π·cycles) bounds the sum for all harmonics at once. Broadband
    /// noise in the residual only widens the bound; a residual closer than one harmonic
    /// spacing (wander, modulation) is the gates' own business, not this bound's.
    pub fn leakage(&self, residual: f64) -> Leakage {
        let n = self.n as f64;
        let h = (n - 1.0) / 2.0;
        let cycles = self.f * n / self.fs;
        let r = if self.power() > 0.0 {
            residual / self.power()
        } else {
            f64::INFINITY
        };
        let s = (2.0 * r).sqrt() / (PI * cycles);
        Leakage {
            amplitude: self.amplitude * s,
            f: 3.0 * s * self.fs / (TAU * h),
            rho: 7.5 * s * self.fs * self.fs / (PI * h * h),
        }
    }
}

/// The most a residual of tones can have biased a fit ([`SineFit::leakage`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leakage {
    /// Of the amplitude, in its units.
    pub amplitude: f64,
    /// Of the frequency, Hz.
    pub f: f64,
    /// Of the rate of change, Hz/s.
    pub rho: f64,
}

/// Fits a sine with a linear frequency change to `x` at `fs` from `start`
/// ([`Model::FiveParameter`]).
pub fn fit(x: &[f64], fs: f64, start: FitStart) -> Result<SineFit, FitError> {
    fit_model(x, fs, start, Model::FiveParameter)
}

/// Fits `model` to `x` at `fs` from `start`. No allocation.
pub fn fit_model(x: &[f64], fs: f64, start: FitStart, model: Model) -> Result<SineFit, FitError> {
    let n = x.len();
    if !(start.f.is_finite() && start.f > 0.0 && start.f < 0.5 * fs)
        || start.f * n as f64 / fs < MIN_CYCLES
    {
        return Err(FitError::TooFewCycles);
    }
    let nf = n as f64;
    let h = (nf - 1.0) / 2.0;
    // Phase change per unit of φ₁ (the frequency's phase at u = 1) and of φ₂ (the chirp's).
    let per_f = TAU * h / fs;
    let per_rho = PI * h * h / (fs * fs);
    let phase = Phase::new(n, fs, start.f, start.rho);
    // Normal-matrix diagonal of the phase columns: their sums of squares over the block
    // re that of a cosine column, mean u² and mean v², from the moments of t.
    let mean_u2 = phase.mean_u2;
    let mean_t4 = (nf * nf - 1.0) * (3.0 * nf * nf - 7.0) / 240.0;
    let mean_v2 = (mean_t4 / h.powi(4) - mean_u2 * mean_u2).max(f64::MIN_POSITIVE);
    let (mut f, mut rho) = (start.f, start.rho);
    let (mut a, mut b, mut dc) = linear(x, &phase).ok_or(FitError::Degenerate)?;
    for iteration in 1..=MAX_ITERATIONS {
        let amp = a.hypot(b);
        if !(amp.is_finite() && amp > 0.0) {
            return Err(FitError::Degenerate);
        }
        let (pa, pb) = (b / amp, -a / amp);
        let mut sums = Blocked::<5>::default();
        Phase::new(n, fs, f, rho).run(|i, c, s, u, v| {
            let r = x[i] - (a * c + b * s + dc);
            let d = pa * c + pb * s;
            sums.add(|acc| {
                acc[0] += r * c;
                acc[1] += r * s;
                acc[2] += r;
                acc[3] += r * d * u;
                acc[4] += r * d * v;
            });
        });
        let g = sums.total();
        // Gauss–Newton with the normal matrix's diagonal: its other entries are sums of
        // cos 2φ, sin 2φ or odd powers of u, of order 1/(2π·cycles) re the diagonal, so
        // the steps converge (linearly at that rate) to the point where every column is
        // orthogonal to the residual, the least-squares fit.
        let half = 0.5 * nf;
        let (da, db, ddc) = (g[0] / half, g[1] / half, g[2] / nf);
        let d_phi1 = g[3] / (amp * half * mean_u2);
        let d_phi2 = match model {
            Model::FiveParameter => g[4] / (amp * half * mean_v2),
            Model::FourParameter => 0.0,
        };
        a += da;
        b += db;
        dc += ddc;
        f += d_phi1 / per_f;
        rho += d_phi2 / per_rho;
        if !(f.is_finite() && f > 0.0 && f < 0.5 * fs && rho.is_finite()) {
            return Err(FitError::NotConverged);
        }
        // v = u² − mean u² reaches 2/3 in magnitude at the block's ends.
        let moved = d_phi1
            .abs()
            .max(d_phi2.abs() * (2.0 / 3.0))
            .max(da.hypot(db) / amp);
        if moved < CONVERGED_RAD {
            return Ok(SineFit {
                f,
                rho,
                amplitude: a.hypot(b),
                phase: b.atan2(a),
                dc,
                iterations: iteration,
                a,
                b,
                fs,
                n,
            });
        }
    }
    Err(FitError::NotConverged)
}

/// The least-squares a, b and C of the model at `phase`'s (f, ρ): its 3×3 normal
/// equations summed in one pass. `None` when they are singular.
fn linear(x: &[f64], phase: &Phase) -> Option<(f64, f64, f64)> {
    let mut sums = Blocked::<8>::default();
    phase.run(|i, c, s, _, _| {
        let xi = x[i];
        sums.add(|acc| {
            acc[0] += c * c;
            acc[1] += c * s;
            acc[2] += c;
            acc[3] += s * s;
            acc[4] += s;
            acc[5] += xi * c;
            acc[6] += xi * s;
            acc[7] += xi;
        });
    });
    let t = sums.total();
    let nf = x.len() as f64;
    let g = [[t[0], t[1], t[2]], [t[1], t[3], t[4]], [t[2], t[4], nf]];
    let p = solve3(g, [t[5], t[6], t[7]])?;
    Some((p[0], p[1], p[2]))
}

/// Solves the symmetric positive definite 3×3 system `a`·x = `y` by Cholesky on the
/// diagonally scaled matrix; `None` when it is not positive definite.
#[allow(clippy::needless_range_loop)] // Cholesky reads clearest by its indices.
fn solve3(a: [[f64; 3]; 3], y: [f64; 3]) -> Option<[f64; 3]> {
    let mut d = [0.0; 3];
    for i in 0..3 {
        if !(a[i][i] > 0.0 && a[i][i].is_finite()) {
            return None;
        }
        d[i] = 1.0 / a[i][i].sqrt();
    }
    let mut l = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..=i {
            let mut s = a[i][j] * d[i] * d[j];
            for k in 0..j {
                s -= l[i][k] * l[j][k];
            }
            if i == j {
                // A pivot this small relative to 1 (the scaled diagonal) is a column the
                // others already span.
                if s <= 1e-13 {
                    return None;
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    let mut z = [0.0; 3];
    for i in 0..3 {
        let mut s = y[i] * d[i];
        for k in 0..i {
            s -= l[i][k] * z[k];
        }
        z[i] = s / l[i][i];
    }
    let mut out = [0.0; 3];
    for i in (0..3).rev() {
        let mut s = z[i];
        for k in i + 1..3 {
            s -= l[k][i] * out[k];
        }
        out[i] = s / l[i][i];
    }
    Some([out[0] * d[0], out[1] * d[1], out[2] * d[2]])
}

/// cos φ and sin φ of the model's phase at every sample, with u and v.
struct Phase {
    n: usize,
    h: f64,
    /// f/fs, cycles per sample.
    alpha: f64,
    /// ρ/(2 fs²), cycles per sample².
    beta: f64,
    /// mean t² over the block.
    mean_t2: f64,
    /// mean u² over the block.
    mean_u2: f64,
}

/// The fractional part of `c` cycles in (−½, ½].
fn frac(c: f64) -> f64 {
    c - c.round()
}

impl Phase {
    fn new(n: usize, fs: f64, f: f64, rho: f64) -> Self {
        let nf = n as f64;
        let h = (nf - 1.0) / 2.0;
        Self {
            n,
            h,
            alpha: f / fs,
            beta: rho / (2.0 * fs * fs),
            mean_t2: (nf * nf - 1.0) / 12.0,
            mean_u2: if n > 1 {
                (nf + 1.0) / (3.0 * (nf - 1.0))
            } else {
                0.0
            },
        }
    }

    /// Calls `each(i, cos φ, sin φ, u, v)` for every sample in order.
    #[inline(always)]
    fn run(&self, mut each: impl FnMut(usize, f64, f64, f64, f64)) {
        // The chirp's second difference of phase, the same for every sample.
        let (vs, vc) = (TAU * frac(2.0 * self.beta)).sin_cos();
        let inv_h = if self.h > 0.0 { 1.0 / self.h } else { 0.0 };
        let mut start = 0;
        while start < self.n {
            let end = (start + ANCHOR).min(self.n);
            let t = start as f64 - self.h;
            // Each term reduced on its own: a product of up to ~10⁴ cycles keeps its
            // fraction to the rounding of that product.
            let cyc = frac(self.alpha * t) + frac(self.beta * (t * t - self.mean_t2));
            let (mut zs, mut zc) = (TAU * frac(cyc)).sin_cos();
            let step = frac(self.alpha) + frac(self.beta * (2.0 * t + 1.0));
            let (mut ws, mut wc) = (TAU * frac(step)).sin_cos();
            for i in start..end {
                let u = (i as f64 - self.h) * inv_h;
                each(i, zc, zs, u, u * u - self.mean_u2);
                let (c, s) = (zc * wc - zs * ws, zc * ws + zs * wc);
                zc = c;
                zs = s;
                let (c, s) = (wc * vc - ws * vs, wc * vs + ws * vc);
                wc = c;
                ws = s;
            }
            start = end;
        }
    }
}

/// Sums of K quantities, blocked: each anchor's terms are summed on their own, runs of
/// anchors into a partial sum, partial sums into the total, so the rounding grows with
/// the block sizes rather than with the number of samples.
struct Blocked<const K: usize> {
    anchor: [f64; K],
    run: [f64; K],
    total: [f64; K],
    in_anchor: usize,
    in_run: usize,
}

impl<const K: usize> Default for Blocked<K> {
    fn default() -> Self {
        Self {
            anchor: [0.0; K],
            run: [0.0; K],
            total: [0.0; K],
            in_anchor: 0,
            in_run: 0,
        }
    }
}

impl<const K: usize> Blocked<K> {
    #[inline(always)]
    fn add(&mut self, f: impl FnOnce(&mut [f64; K])) {
        f(&mut self.anchor);
        self.in_anchor += 1;
        if self.in_anchor == ANCHOR {
            self.flush_anchor();
        }
    }

    fn flush_anchor(&mut self) {
        for (r, a) in self.run.iter_mut().zip(&mut self.anchor) {
            *r += *a;
            *a = 0.0;
        }
        self.in_anchor = 0;
        self.in_run += 1;
        if self.in_run == RUN {
            for (t, r) in self.total.iter_mut().zip(&mut self.run) {
                *t += *r;
                *r = 0.0;
            }
            self.in_run = 0;
        }
    }

    fn total(mut self) -> [f64; K] {
        self.flush_anchor();
        for (t, r) in self.total.iter_mut().zip(&self.run) {
            *t += *r;
        }
        self.total
    }
}

/// The start of a fit from the folded power spectrum `power` (bins 0..=N/2) of the block
/// through a Hann window: the largest bin within the search window around `nominal`
/// ([`START_PPM`], at least [`START_MIN_BINS`]), standing [`PEAK_OVER_MEDIAN_DB`] above
/// the spectrum's median and a local maximum, refined to ~0.01 bin by the three-bin Hann
/// interpolation. `None` when no bin there is such a peak. `scratch` holds the median's working copy (any
/// capacity; it grows once to the bin count).
pub fn cold_start(
    power: &[f64],
    n: usize,
    fs: f64,
    nominal: f64,
    scratch: &mut Vec<f64>,
) -> Option<FitStart> {
    let bins = power.len();
    if bins < 4 {
        return None;
    }
    let df = fs / n as f64;
    let c = nominal / df;
    let reach = (START_PPM * c).max(START_MIN_BINS);
    let lo = ((c - reach).ceil().max(1.0)) as usize;
    let hi = ((c + reach).floor() as usize).min(bins - 2);
    if lo > hi {
        return None;
    }
    let (k, peak) = (lo..=hi)
        .map(|k| (k, power[k]))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    scratch.clear();
    scratch.extend_from_slice(&power[1..bins - 1]);
    let mid = scratch.len() / 2;
    let (_, median, _) = scratch.select_nth_unstable_by(mid, f64::total_cmp);
    let median = *median;
    if peak.is_nan() || peak <= median * 10f64.powf(PEAK_OVER_MEDIAN_DB / 10.0) {
        return None;
    }
    // A sine inside the search peaks inside it; a largest bin that still rises toward
    // the bin beyond it is the skirt of a tone outside the search.
    if power[k - 1] > peak || power[k + 1] > peak {
        return None;
    }
    // Hann's transform near its peak: the two largest neighbours' magnitudes give the
    // offset as (2γ − β)/(β + γ) toward the larger one.
    let (left, mid, right) = (power[k - 1].sqrt(), peak.sqrt(), power[k + 1].sqrt());
    let delta = if right > left {
        (2.0 * right - mid) / (mid + right)
    } else {
        -(2.0 * left - mid) / (mid + left)
    };
    Some(FitStart {
        f: (k as f64 + delta.clamp(-1.0, 1.0)) * df,
        rho: 0.0,
    })
}
