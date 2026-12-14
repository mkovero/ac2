//! Crosstalk of an undriven input re the driven one: a leak of the driven path at a known
//! level and tilt over a known noise, read through the driven input's linear window.

use super::*;

/// The leak's level re the driven path in its flat part.
const LEAK_DB: f64 = -60.0;
/// The leak's tilt: a one-pole high-pass at this corner.
const TILT_HZ: f64 = 300.0;

/// One-pole high-pass `a(1 − z⁻¹)/(1 − a·z⁻¹)` at `TILT_HZ`, and its exact gain.
fn tilt(x: &[f64]) -> Vec<f64> {
    dc_blocked(x, TILT_HZ)
}

fn tilt_db(f: f64) -> f64 {
    let a = 1.0 / (1.0 + TAU * TILT_HZ / FS);
    let z = Complex64::from_polar(1.0, -TAU * f / FS);
    20.0 * (a * (1.0 - z) / (1.0 - a * z)).norm().log10()
}

/// Reference, driven measurement and undriven input of one recording; `leak` scales the
/// undriven input's share of the driven path (0 = noise only).
fn recording(s: &SweepSpec, leak: f64, noise_rms: f64) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let (reference, mic) = record(s, 1, |x| x.to_vec(), 1e-6, 11);
    let x = emitted(s, 1, 0.37);
    let mut undriven = delayed(&tilt(&x), MIC_DELAY, MIC_GAIN * leak);
    Noise(23).add(&mut undriven, noise_rms);
    (reference, mic, undriven)
}

#[test]
fn a_leak_reads_at_its_level_and_tilt_above_its_floor() {
    let s = spec(ess(50.0, 6000.0, 1.0));
    let leak = 10f64.powf(LEAK_DB / 20.0);
    let (reference, mic, undriven) = recording(&s, leak, 1e-7);
    let driven = analyse_recording(&s, &reference, &mic, 1).expect("driven");
    let x = analyse_crosstalk(&s, &reference, &mic, &undriven, 1, &driven).expect("crosstalk");
    assert!(!x.clipped);
    let mut n = 0;
    for (i, &f) in driven.frequencies.iter().enumerate() {
        if !(100.0..=5000.0).contains(&f) {
            continue;
        }
        let (l, fl) = (x.level_db[i], x.floor_db[i]);
        let want = LEAK_DB + tilt_db(f);
        assert!(
            (l - want).abs() < 0.2,
            "{f:.0} Hz: {l:.2} dB, want {want:.2}"
        );
        assert!(is_valid(l, fl), "{f:.0} Hz: {l:.1} dB, floor {fl:.1}");
        n += 1;
    }
    assert!(n > 200, "{n} columns");
    // Outside the sweep nothing is read.
    let outside = driven
        .frequencies
        .iter()
        .position(|&f| f < 50.0)
        .expect("a low column");
    assert!(x.level_db[outside].is_nan() && x.floor_db[outside].is_nan());
}

#[test]
fn noise_alone_reads_below_its_floor_everywhere() {
    let s = spec(ess(50.0, 6000.0, 1.0));
    let (reference, mic, undriven) = recording(&s, 0.0, 1e-4);
    let driven = analyse_recording(&s, &reference, &mic, 1).expect("driven");
    let x = analyse_crosstalk(&s, &reference, &mic, &undriven, 1, &driven).expect("crosstalk");
    let measured: Vec<usize> = (0..x.level_db.len())
        .filter(|&i| x.level_db[i].is_finite())
        .collect();
    assert!(measured.len() > 300, "{} columns", measured.len());
    for &i in &measured {
        let (l, fl) = (x.level_db[i], x.floor_db[i]);
        assert!(
            !is_valid(l, fl),
            "{:.0} Hz: {l:.1} dB over floor {fl:.1}",
            driven.frequencies[i]
        );
    }
    // The floor is the noise's level in the linear window, not a bound far above it.
    let mut gap: Vec<f64> = measured
        .iter()
        .map(|&i| x.level_db[i] - x.floor_db[i])
        .collect();
    gap.sort_by(f64::total_cmp);
    let median = gap[gap.len() / 2];
    assert!(median.abs() < 1.5, "median level − floor {median:.2} dB");
}

#[test]
fn digital_silence_reads_at_the_floor_of_the_etc() {
    let s = spec(ess(50.0, 6000.0, 1.0));
    let (reference, mic, undriven) = recording(&s, 0.0, 0.0);
    let driven = analyse_recording(&s, &reference, &mic, 1).expect("driven");
    let x = analyse_crosstalk(&s, &reference, &mic, &undriven, 1, &driven).expect("crosstalk");
    let measured: Vec<usize> = (0..x.level_db.len())
        .filter(|&i| !x.level_db[i].is_nan())
        .collect();
    assert!(measured.len() > 300, "{} columns", measured.len());
    for i in measured {
        let (l, fl) = (x.level_db[i], x.floor_db[i]);
        assert_eq!(
            (l, fl),
            (crate::ir_view::FLOOR_DB, crate::ir_view::FLOOR_DB)
        );
        assert!(!is_valid(l, fl));
    }
}
