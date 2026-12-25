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

/// Largest |crosstalk − true level| over 100 Hz – 10 kHz of a 20 Hz – 20 kHz sweep of `t`
/// seconds: the driven sound `d_ms` after the reference, a leak of a known level and tilt
/// `lead_ms` before it.
fn early_leak_error(t: f64, d_ms: f64, leads_ms: &[f64]) -> Vec<f64> {
    let s = spec(ess(20.0, 20_000.0, t));
    let samples = |ms: f64| (ms * 1e-3 * FS).round() as usize;
    let x = emitted(&s, 1, 0.37);
    let at = REF_DELAY + samples(d_ms);
    let reference = delayed(&x, REF_DELAY, REF_GAIN);
    let mut mic = delayed(&x, at, MIC_GAIN);
    Noise(11).add(&mut mic, 1e-6);
    let driven = analyse_recording(&s, &reference, &mic, 1).expect("driven");
    let leaked = tilt(&x);
    let gain = MIC_GAIN * 10f64.powf(LEAK_DB / 20.0);
    leads_ms
        .iter()
        .map(|&lead| {
            let mut undriven = delayed(&leaked, at - samples(lead), gain);
            Noise(23).add(&mut undriven, 1e-7);
            let r = analyse_crosstalk(&s, &reference, &mic, &undriven, 1, &driven).expect("xt");
            let f = driven.frequencies.iter().zip(&r.level_db);
            f.filter(|(f, _)| (100.0..=10_000.0).contains(*f))
                .map(|(f, l)| (l - LEAK_DB - tilt_db(*f)).abs())
                .fold(0.0, f64::max)
        })
        .collect()
}

/// A leak ahead of the driven sound, as an electrical one is of sound through the air, reads
/// at its level however far ahead, back to the moment the reference heard the play.
#[test]
fn a_leak_before_the_driven_sound_reads_at_its_level() {
    // The reach of a 1 s sweep: L·ln 2 less H2's window and the rise, 63 ms.
    for (t, d_ms) in [(1.0, 5.0), (1.0, 63.0), (2.0, 126.0)] {
        let leads = [0.0, 2.0, 5.0, d_ms];
        for (lead, e) in leads.iter().zip(early_leak_error(t, d_ms, &leads)) {
            assert!(
                e < 0.06,
                "{t} s, sound at {d_ms} ms, leak {lead} ms early: {e:.3} dB"
            );
        }
    }
}

/// The window opens no further back than the driven input's second harmonic: with the sound
/// later than that harmonic's lead, a leak distorted to H2 at −6 dB still reads as its
/// fundamental alone (a window reaching back to the reference reads 1 to 3 dB off).
#[test]
fn a_late_driven_sound_lets_no_harmonic_into_crosstalk() {
    let s = spec(ess(20.0, 20_000.0, 1.0));
    let x = emitted(&s, 1, 0.37);
    let at = REF_DELAY + (0.13 * FS) as usize;
    let reference = delayed(&x, REF_DELAY, REF_GAIN);
    let mut mic = delayed(&x, at, MIC_GAIN);
    Noise(11).add(&mut mic, 1e-6);
    let driven = analyse_recording(&s, &reference, &mic, 1).expect("driven");
    // H2 = ½·a2·A² re A.
    let leaked = poly(&x, 1.0 / amp(), 0.0);
    let gain = MIC_GAIN * 10f64.powf(LEAK_DB / 20.0);
    let undriven = delayed(&leaked, at, gain);
    let r = analyse_crosstalk(&s, &reference, &mic, &undriven, 1, &driven).expect("crosstalk");
    for (f, l) in driven.frequencies.iter().zip(&r.level_db) {
        // The H2 of fundamentals up to 20 kHz folds back at the sample rate, down to 8 kHz.
        if (200.0..=8_000.0).contains(f) {
            assert!((l - LEAK_DB).abs() < 0.06, "{f:.0} Hz: {l:.3} dB");
        }
    }
}
