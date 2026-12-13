use super::*;
use crate::spectrum::{Averaging, SpectrumAnalyzer, SpectrumConfig};
use std::f64::consts::TAU;

const FS: f64 = 48_000.0;
const N: usize = 8192;
const FRAMES: usize = 64;

/// Deterministic Gaussian noise (xorshift64* + Box–Muller); statistics only.
struct Gauss(u64);
impl Gauss {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn next(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }
}

fn white(len: usize, sigma: f64) -> Vec<f64> {
    let mut g = Gauss(0x9E37_79B9_7F4A_7C15);
    (0..len).map(|_| sigma * g.next()).collect()
}

/// `x` through an analyzer averaging every frame, then the band level read.
fn level(x: &[f64], window: Window, weighting: Option<Weighting>) -> f64 {
    let mut a = SpectrumAnalyzer::new(SpectrumConfig {
        fs: FS,
        n: N,
        hop: N,
        window,
        averaging: Averaging::Fifo { frames: FRAMES },
        peak_hold: None,
    })
    .expect("config");
    a.push(x);
    let s = a.average().expect("a spectrum");
    band_level(&s, band(FS, N, window), weighting)
}

/// White noise of variance σ² has a one-sided density σ²/(fs/2): its mean square in
/// `lo…hi` is σ²·(hi − lo)/(fs/2), and weighted the same density times ∫ 10^(A(f)/10) df.
fn analytic(sigma: f64, (lo, hi): (f64, f64), weighting: Option<Weighting>) -> f64 {
    let density = sigma * sigma / (0.5 * FS);
    let ms = match weighting {
        None => density * (hi - lo),
        Some(w) => {
            // Midpoint rule on a log axis, 0.01 % steps: the weighting is smooth there.
            let steps = 200_000;
            let r = (hi / lo).ln() / steps as f64;
            (0..steps)
                .map(|i| {
                    let f = lo * ((i as f64 + 0.5) * r).exp();
                    10f64.powf(w.analytic_db(f) / 10.0) * f * r
                })
                .sum::<f64>()
                * density
        }
    };
    power_dbfs(ms)
}

#[test]
fn white_noise_reads_its_band_share() {
    let sigma = 0.01;
    let x = white(N * FRAMES, sigma);
    for window in [Window::Hann, Window::BlackmanHarris4] {
        let b = band(FS, N, window);
        assert_eq!(b, (20.0, 20_000.0));
        let got = level(&x, window, None);
        let want = analytic(sigma, b, None);
        assert!((got - want).abs() < 0.1, "{window:?}: {got} vs {want}");
    }
}

#[test]
fn a_weighted_white_noise_reads_the_weighting_integral() {
    let sigma = 0.01;
    let x = white(N * FRAMES, sigma);
    for window in [Window::Hann, Window::BlackmanHarris4] {
        let b = band(FS, N, window);
        let got = level(&x, window, Some(Weighting::A));
        let want = analytic(sigma, b, Some(Weighting::A));
        assert!((got - want).abs() < 0.1, "{window:?}: {got} vs {want}");
    }
}

#[test]
fn a_sine_at_1_khz_reads_its_level_weighted_or_not() {
    // Amplitude 0.1: −20 dBFS. A is 0 dB at 1 kHz by definition.
    let x: Vec<f64> = (0..N * FRAMES)
        .map(|i| 0.1 * (TAU * 1000.0 * i as f64 / FS).sin())
        .collect();
    for window in [Window::Hann, Window::BlackmanHarris4] {
        for w in [None, Some(Weighting::A)] {
            let got = level(&x, window, w);
            assert!((got + 20.0).abs() < 0.01, "{window:?} {w:?}: {got}");
        }
    }
}

#[test]
fn the_band_ends_at_half_the_rate_and_starts_above_dc_s_lobe() {
    assert_eq!(band(22_050.0, 65_536, Window::Hann), (20.0, 11_025.0));
    // 20 Hz bins or finer resolve the edge.
    assert_eq!(band(FS, 2400, Window::BlackmanHarris4), (20.0, 20_000.0));
    // 1024 points at 48 kHz: 46.875 Hz bins, Hann's DC lobe ends at bin 2.
    let (lo, _) = band(FS, 1024, Window::Hann);
    assert!((lo - 1.5 * 46.875).abs() < 1e-9, "{lo}");
}

#[test]
fn the_band_counts_every_bin_by_its_share() {
    // Over 0…fs/2 every bin counts whole: Parseval's windowed mean square.
    let x = white(N * 4, 0.1);
    let mut a = SpectrumAnalyzer::new(SpectrumConfig {
        fs: FS,
        n: N,
        hop: N,
        window: Window::Hann,
        averaging: Averaging::Fifo { frames: 4 },
        peak_hold: None,
    })
    .expect("config");
    a.push(&x);
    let s = a.average().expect("a spectrum");
    let whole = band_level(&s, (0.0, 0.5 * FS), None);
    let ms = s.folded().iter().sum::<f64>() / (N as f64 * s.gains().sum_sq);
    assert!((whole - power_dbfs(ms)).abs() < 1e-9);
    // Two halves split mid-bin add up to the whole.
    let edge = 1000.3;
    let lo = 10f64.powf(band_level(&s, (0.0, edge), None) / 10.0);
    let hi = 10f64.powf(band_level(&s, (edge, 0.5 * FS), None) / 10.0);
    assert!((power_dbfs((lo + hi) / 2.0) - whole).abs() < 1e-9);
}
