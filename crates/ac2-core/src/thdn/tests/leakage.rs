//! Steady sines with ordinary distortion where few cycles fill the block: the harmonics'
//! leakage into the unwindowed fit moves it from block to block
//! ([`crate::sine_fit::SineFit::leakage`]), and the gates must not take that for a moving
//! sine.

use super::*;
use crate::sine_fit::FitError;

/// What the analyzer said after each fit over `seconds` of `x(i)`, past its settling.
pub(super) fn verdicts(
    fs: f64,
    n: usize,
    f0: f64,
    seconds: f64,
    x: impl Fn(usize) -> f64,
) -> Vec<Result<Thdn, ThdnUnreadable>> {
    let averaging = Averaging::Fifo { frames: 8 };
    let hop = n / 8;
    let mut spectrum = SpectrumAnalyzer::new(SpectrumConfig {
        fs,
        n,
        hop,
        window: Window::Hann,
        averaging,
        peak_hold: None,
    })
    .expect("spectrum");
    let mut thdn = ThdnAnalyzer::new(ThdnConfig {
        fs,
        n,
        hop,
        every: EVERY,
        averaging,
    })
    .expect("thdn");
    thdn.set_tone(Some(f0), 0);
    let len = (seconds * fs) as usize;
    let step = EVERY * hop;
    let mut out = Vec::new();
    let mut buf = vec![0.0; step];
    for start in (0..len).step_by(step) {
        for (k, v) in buf.iter_mut().enumerate() {
            *v = x(start + k);
        }
        spectrum.push_with(&buf, |h| thdn.frame(h));
        // The first two fits settle (no previous fit to agree with).
        if start >= n + 3 * step {
            out.push(thdn.reading().expect("a tone"));
        }
    }
    out
}

/// A sine at `f0` with H2 and H3 at `dbc` each.
pub(super) fn distorted(f0: f64, dbc: f64, fs: f64) -> impl Fn(usize) -> f64 {
    let a = 0.5;
    let h = a * 10f64.powf(dbc / 20.0);
    move |i| {
        let c = f0 / fs * i as f64;
        let p = TAU * (c - c.round());
        a * (p + 0.3).cos() + h * (2.0 * p + 1.1).cos() + h * (3.0 * p + 2.3).cos()
    }
}

fn reads_every_fit(fs: f64, n: usize, f0: f64, dbc: f64) {
    let v = verdicts(fs, n, f0, 6.0, distorted(f0, dbc, fs));
    assert!(v.len() >= 8, "{}", v.len());
    // H2 and H3 at `dbc` each: THD+N is their sum.
    let want = dbc + 10.0 * 2f64.log10();
    for r in &v {
        match r {
            Ok(r) => assert!(
                (db(r.ratio) - want).abs() < 0.05,
                "{f0} Hz: {} vs {want}",
                db(r.ratio)
            ),
            Err(e) => panic!("{f0} Hz at {n}/{fs}: {e:?}"),
        }
    }
}

#[test]
fn twenty_one_and_twenty_five_hertz_with_harmonics_read() {
    for f0 in [21.0, 25.0] {
        reads_every_fit(FS, N, f0, -30.0);
    }
}

#[test]
fn sixty_three_hertz_on_a_short_fft_reads() {
    reads_every_fit(48_000.0, 8192, 63.0, -30.0);
}

/// H2 as strong as the sine itself pulls each fit by hundreds of ppm at 20.5 Hz: still the
/// generator's sine.
#[test]
fn a_heavily_distorted_low_sine_is_still_the_generators() {
    let f0 = 20.5;
    let x = move |i: usize| {
        let c = f0 / FS * i as f64;
        let p = TAU * (c - c.round());
        0.5 * (p + 0.3).cos() + 0.5 * (2.0 * p + 1.1).cos()
    };
    for r in verdicts(FS, N, f0, 6.0, x) {
        assert!(
            !matches!(r, Err(ThdnUnreadable::OffNominal { .. })),
            "{r:?}"
        );
    }
}

/// The allowance is small where many cycles fill the block: at 1 kHz with −60 dBc
/// harmonics a 0.1 Hz retune is still refused, by the prediction or by the rate.
#[test]
fn a_retune_with_harmonics_is_not_steady() {
    let at = (3.0 * FS) as usize;
    let h = 0.5 * 10f64.powf(-60.0 / 20.0);
    // Phase-continuous, as a generator retunes.
    let x = move |i: usize| {
        let c = if i < at {
            1000.0 / FS * i as f64
        } else {
            1000.0 / FS * at as f64 + 1000.1 / FS * (i - at) as f64
        };
        let p = TAU * (c - c.round());
        0.5 * (p + 0.3).cos() + h * (2.0 * p + 1.1).cos() + h * (3.0 * p + 2.3).cos()
    };
    let v = verdicts(FS, N, 1000.0, 5.0, x);
    assert!(v[..2].iter().all(Result::is_ok), "{v:?}");
    assert!(
        v.iter()
            .any(|r| matches!(r, Err(ThdnUnreadable::NotSteady { .. }))),
        "{v:?}"
    );
}

/// Hum 20 dB above the sine, 7 bins from it: the fit cannot settle on one sine there,
/// which is not "no sine".
#[test]
fn a_fit_beside_strong_hum_is_not_no_sine() {
    let df = FS / N as f64;
    let rows = [1000.0, 0.05, 0.2, 1000.0 + 7.0 * df, 0.5, 1.1];
    let x = crate::sine_fit::tests::synth(&rows, N, FS);
    assert_eq!(
        sine_fit::fit(
            &x,
            FS,
            FitStart {
                f: 1000.0,
                rho: 0.0
            }
        )
        .err(),
        Some(FitError::NotConverged)
    );
    let v = verdicts(FS, N, 1000.0, 4.0, tones(&rows));
    assert!(
        v.iter()
            .all(|r| matches!(r, Err(ThdnUnreadable::NotSteady { .. }))),
        "{v:?}"
    );
}
