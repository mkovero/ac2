use super::*;
use crate::harmonics::{read_harmonics, snap_to_bin};
use crate::spectrum::{Averaging, SpectrumAnalyzer, SpectrumConfig};
use std::f64::consts::TAU;

const WINDOWED: [Window; 3] = [Window::Hann, Window::BlackmanHarris4, Window::FlatTop];

/// Deterministic uniform numbers (xorshift64*).
struct Random(u64);
impl Random {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn within(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.uniform()
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (TAU * self.uniform()).cos()
    }
}

fn amp(level_db: f64) -> f64 {
    10f64.powf(level_db / 20.0)
}

/// A spectrum under test.
#[derive(Debug, Clone, Copy)]
struct Through {
    fs: f64,
    n: usize,
    window: Window,
    /// Frames averaged, an eighth of `n` apart; 1: none.
    frames: usize,
}

impl Through {
    /// The tones `(Hz, dBFS)` in white noise at `noise` dBFS, read as the sine `f0`.
    fn read(self, f0: f64, tones: &[(f64, f64)], noise: f64, seed: u64) -> (Harmonics, Vec<Alone>) {
        let mut r = Random(seed | 1);
        let mut a = SpectrumAnalyzer::new(SpectrumConfig {
            fs: self.fs,
            n: self.n,
            hop: self.n / 8,
            window: self.window,
            averaging: Averaging::Fifo {
                frames: self.frames,
            },
            peak_hold: None,
        })
        .expect("config");
        let tones: Vec<_> = tones
            .iter()
            .map(|&(f, db)| (f / self.fs, 2f64.sqrt() * amp(db), r.uniform()))
            .collect();
        let x: Vec<f64> = (0..self.n + (self.frames - 1) * self.n / 8)
            .map(|i| {
                tones
                    .iter()
                    .map(|(f, a, p)| a * (TAU * (f * i as f64 + p).fract()).sin())
                    .sum::<f64>()
                    + amp(noise) * r.gauss()
            })
            .collect();
        a.push(&x);
        let s = a.average().expect("frames");
        let h = read_harmonics(&s, self.window, f0, 10).expect("readable");
        let (_, alone) = judge_alone(&s, self.window, &h, SineAt::NotFitted);
        (h, alone)
    }
}

/// The spectra a sine is read through: every window with a lobe, short and long, two rates,
/// one frame and sixteen.
fn throughs() -> impl Iterator<Item = Through> {
    WINDOWED.into_iter().flat_map(|window| {
        [(48_000.0, 4096), (48_000.0, 16_384), (96_000.0, 8192)]
            .into_iter()
            .flat_map(move |(fs, n)| {
                [1, 16].map(|frames| Through {
                    fs,
                    n,
                    window,
                    frames,
                })
            })
    })
}

fn worst(alone: &[Alone]) -> f64 {
    alone.iter().map(|a| a.excess_db).fold(0.0, f64::max)
}

/// A device's second and third harmonic from -20 to -100 dBc over noise are its sine's,
/// on a bin and between bins, and so is the sine.
#[test]
fn a_devices_own_harmonics_are_alone() {
    let (mut seed, mut top) = (1, 0.0_f64);
    for t in throughs() {
        for f in [
            160.0 * t.fs / 48_000.0,
            440.0,
            1000.0,
            snap_to_bin(1000.0, t.fs, t.n),
            3150.3,
        ] {
            for db in [-20.0, -40.0, -60.0, -80.0, -100.0] {
                for noise in [-140.0, -100.0, -60.0] {
                    seed += 1;
                    let tones = [(f, -20.0), (2.0 * f, db - 20.0), (3.0 * f, db - 26.0)];
                    let (h, alone) = t.read(f, &tones, noise, seed);
                    let e = worst(&alone);
                    assert!(
                        e < 0.1,
                        "{t:?} {f} Hz, {db} dBc in {noise}: {alone:?} {h:?}"
                    );
                    top = top.max(e);
                }
            }
        }
    }
    println!("most excess of a lone tone: {top:.4} dB");
}

/// Mains hum and its harmonics beside a 1 kHz sine, and the sidebands hum leaves around the
/// sine and its harmonics, take no reading away: each is well under the tone beside it.
#[test]
fn hum_and_intermodulation_leave_the_harmonics_alone() {
    let mut top = 0.0_f64;
    for (seed, t) in throughs().enumerate() {
        for mains in [50.0, 60.0] {
            let mut tones = vec![(1000.0, -20.0), (2000.0, -70.0), (3000.0, -80.0)];
            for k in 1..=60 {
                tones.push((f64::from(k) * mains, -75.0 - 20.0 * f64::from(k).log10()));
            }
            for (f, db) in [(1000.0, -90.0), (2000.0, -90.0), (3000.0, -100.0)] {
                for d in [mains, 2.0 * mains] {
                    tones.extend([(f - d, db), (f + d, db)]);
                }
            }
            let (_, alone) = t.read(1000.0, &tones, -120.0, seed as u64);
            let low: Vec<_> = alone.into_iter().filter(|a| a.order <= 3).collect();
            assert!(
                low.len() == 3 && worst(&low) < 0.2,
                "{t:?} {mains} Hz: {low:?}"
            );
            top = top.max(worst(&low));
        }
    }
    println!("most excess beside hum and its sidebands: {top:.3} dB");
}

/// Another tone near the sine or near its second harmonic, at any level: where it moves the
/// reading by more than a decibel the lobe says it is not alone.
#[test]
fn a_reading_another_tone_moves_is_not_alone() {
    let mut r = Random(0x0AC2_1223);
    let (mut told, mut silent, mut worst_silent) = (0, 0, 0.0_f64);
    for i in 0..3000 {
        let t = Through {
            fs: 48_000.0,
            n: 4096,
            window: WINDOWED[i % 3],
            frames: 16,
        };
        let bin = t.fs / t.n as f64;
        let order = 1 + i % 2;
        let apart = r.within(1.0, 9.0) * if r.uniform() < 0.5 { -1.0 } else { 1.0 };
        let f = r.within(80.0, 90.0) * bin;
        let level = [-30.0, -82.0][order - 1];
        let tones = [
            (f, -30.0),
            (2.0 * f, -82.0),
            (
                order as f64 * f + apart * bin,
                level + r.within(-30.0, 40.0),
            ),
        ];
        let (h, alone) = t.read(f, &tones, -130.0, i as u64);
        let read = match order {
            1 => h.fundamental,
            _ => h.harmonics[0].power,
        };
        let off = (10.0 * read.log10() - level).abs();
        let resolved = order == 1 || h.harmonics[0].resolved;
        let Some(a) = alone.iter().find(|a| a.order as usize == order) else {
            assert!(!resolved, "{t:?}");
            continue;
        };
        if a.doubt() >= 1.0 {
            told += 1;
        } else {
            silent += 1;
            worst_silent = worst_silent.max(off);
            assert!(
                off < 1.1,
                "{t:?} {apart:.2} bins off, {tones:?}: {off:.2} dB, {a:?}"
            );
        }
    }
    println!("{told} told, {silent} not; at most {worst_silent:.2} dB off untold");
    assert!(told > 500 && silent > 500);
}

/// A tone 30 dB louder whose lobe stands clear of the sine's leaves the sine its reading, at any
/// phase between the two; one that reaches into it does not.
#[test]
fn a_louder_tone_clear_of_the_lobe_leaves_the_reading() {
    let t = Through {
        fs: 48_000.0,
        n: 65_536,
        window: Window::Hann,
        frames: 1,
    };
    let f = 1285.0;
    for (apart, clear) in [(-6.8, true), (-2.7, false)] {
        for seed in 0..60 {
            let tones = [(f, -42.0), (f + apart * t.fs / t.n as f64, -12.0)];
            let (h, alone) = t.read(f, &tones, -100.0, seed * 7919);
            let off = (10.0 * h.fundamental.log10() + 42.0).abs();
            let at = format!("{apart} bins, seed {seed}: {off:.3} dB off, {:?}", alone[0]);
            assert_eq!(alone[0].doubt() < 1.0, clear, "{at}");
            assert!(!clear || off < 0.05, "{at}");
        }
    }
}
