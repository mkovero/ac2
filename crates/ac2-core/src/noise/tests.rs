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
fn level(x: &[f64], window: Window) -> f64 {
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
    band_level(&s, band(FS, N, window))
}

/// White noise of variance σ² has a one-sided density σ²/(fs/2): its mean square in
/// `lo…hi` is σ²·(hi − lo)/(fs/2).
fn analytic(sigma: f64, (lo, hi): (f64, f64)) -> f64 {
    power_dbfs(sigma * sigma / (0.5 * FS) * (hi - lo))
}

#[test]
fn white_noise_reads_its_band_share() {
    let sigma = 0.01;
    let x = white(N * FRAMES, sigma);
    for window in [Window::Hann, Window::BlackmanHarris4] {
        let b = band(FS, N, window);
        assert_eq!(b, (20.0, 20_000.0));
        let got = level(&x, window);
        let want = analytic(sigma, b);
        assert!((got - want).abs() < 0.1, "{window:?}: {got} vs {want}");
    }
}

#[test]
fn a_sine_reads_its_level() {
    // Amplitude 0.1: −20 dBFS.
    let x: Vec<f64> = (0..N * FRAMES)
        .map(|i| 0.1 * (TAU * 1000.0 * i as f64 / FS).sin())
        .collect();
    for window in [Window::Hann, Window::BlackmanHarris4] {
        let got = level(&x, window);
        assert!((got + 20.0).abs() < 0.01, "{window:?}: {got}");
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
    let whole = band_level(&s, (0.0, 0.5 * FS));
    let ms = s.folded().iter().sum::<f64>() / (N as f64 * s.gains().sum_sq);
    assert!((whole - power_dbfs(ms)).abs() < 1e-9);
    // Two halves split mid-bin add up to the whole.
    let edge = 1000.3;
    let lo = 10f64.powf(band_level(&s, (0.0, edge)) / 10.0);
    let hi = 10f64.powf(band_level(&s, (edge, 0.5 * FS)) / 10.0);
    assert!((power_dbfs((lo + hi) / 2.0) - whole).abs() < 1e-9);
}
