//! Programmes through cables and a distorting device whose inputs carry noise.

use super::*;

/// Gaussian noise of `rms` from a xorshift seeded with `seed`.
fn noise(n: usize, rms: f64, seed: u64) -> impl Iterator<Item = f64> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut uniform = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    (0..n).map(move |_| {
        rms * (-2.0 * uniform().ln()).sqrt() * (std::f64::consts::TAU * uniform()).cos()
    })
}

fn noisy(x: &[f32], rms: f64, seed: u64) -> Vec<f32> {
    x.iter()
        .zip(noise(x.len(), rms, seed))
        .map(|(&v, n)| (f64::from(v) + n) as f32)
        .collect()
}

/// The programme as played, after 777 samples of silence, to the end of its last rest.
fn played(prog: &Programme) -> Vec<f32> {
    let lim = Limiter::new(prog, 100.0, 0.010, 0.040);
    let run = run(prog, &mut [lim], 256);
    assert!(run.result.is_ok(), "{:?}", run.result);
    run.reference
}

/// A programme from a pilot at −46 dBFS, and the gain of a half every path here has.
fn quiet_pilot(carrier: f64, onset: Onset) -> Programme {
    let mut cfg = config(carrier, onset, &[-16.0, -10.0], &[0.1, 0.3], 2.0);
    cfg.pilot_dbfs = -46.0;
    programme(&cfg, FS)
}
const GAIN: f64 = 0.5;

fn analyse(prog: &Programme, reference: &[f32], input: &[f32]) -> InputResult {
    let mut an = Analyser::new(prog, 1);
    if let Err(e) = an.push(reference, &[input]) {
        panic!("{e}");
    }
    match an.finish() {
        Ok(mut r) => r.inputs.remove(0),
        Err(e) => panic!("{e}"),
    }
}

/// A cable has no distortion, and its input's noise is not stated as one, in any window. The
/// louder noise lies over the floor of a burst's end too, which holds some of the burst's edge.
#[test]
fn a_cables_noise_is_no_distortion() {
    for (carrier, onset, rms) in [
        (1000.0, Onset::Zero, 1e-5),
        (1000.0, Onset::Zero, 2e-4),
        (100.0, Onset::Zero, 1e-5),
        (4000.0, Onset::Peak, 1e-5),
    ] {
        let prog = quiet_pilot(carrier, onset);
        let x = played(&prog);
        let y: Vec<f32> = x.iter().map(|v| v * GAIN as f32).collect();
        let (mut points, mut read) = (0, 0);
        for seed in 1..=5 {
            let r = analyse(&prog, &x, &noisy(&y, rms, seed));
            for (i, row) in r.rows.iter().enumerate() {
                assert_no_harmonics(row, &format!("{carrier} Hz, {rms}, seed {seed}, step {i}"));
            }
            points += r.envelopes.iter().map(Vec::len).sum::<usize>();
            read += r
                .envelopes
                .iter()
                .flatten()
                .filter(|q| !q.thd_db.is_nan())
                .count();
        }
        // One sample of noise in a thousand passes for more.
        assert!(
            read * 250 < points,
            "{carrier} Hz, {rms}: {read} of {points} points read a THD"
        );
    }
}

/// A second harmonic 8 dB over the noise of harmonics 2 to 5 together is stated, at its level
/// and the noise's, in every window; one no louder than that noise is not.
#[test]
fn distortion_over_the_noise_is_stated() {
    let prog = quiet_pilot(1000.0, Onset::Zero);
    let x = played(&prog);
    let p = f64::from(prog.period);
    // The windows, the level they are read at, and the noise.
    for (windows, dbfs, rms) in [
        ([0, 0], -10.0, 1e-5),
        ([1, 1], -10.0, 2e-4),
        ([2, 3], -46.0, 1e-5),
    ] {
        let peak = 10f64.powf(dbfs / 20.0);
        // The peak power of white noise under a Hann of 4 periods: 4σ²·Σw²/(Σw)², with
        // Σw² = 3P/2 and Σw = 2P.
        let noise = 4.0 * 1.5 * rms * rms / p / (GAIN * peak).powi(2);
        for (over, stated) in [(6.0, true), (1.0, false)] {
            // c·x² gives the second harmonic c·A/2 of the fundamental.
            let c = 2.0 * (over * noise).sqrt() / peak;
            let y: Vec<f32> = x
                .iter()
                .map(|&v| (GAIN * (f64::from(v) + c * f64::from(v).powi(2))) as f32)
                .collect();
            let want = 10.0 * ((over + 1.0) * noise).log10();
            for seed in 1..=5 {
                let r = analyse(&prog, &x, &noisy(&y, rms, seed));
                for w in windows {
                    let thd = r.rows[3].harmonics[w].thd;
                    let what = format!("window {w}, {over} times the noise, seed {seed}: {thd:?}");
                    match thd {
                        Reading::Db(v) => {
                            assert!(stated && (v - want).abs() < 1.0, "{what}, it is {want:.1}");
                        }
                        _ => assert!(!stated, "{what}, it is {want:.1}"),
                    }
                }
            }
        }
    }
}

/// Noise on the reference loop moves no edge off the programme, nor the time everything after
/// an edge is counted from: the limiter's highest sample lies where a clean loop has it.
#[test]
fn noise_on_the_reference_loop_moves_no_edge() {
    for (carrier, onset, rms) in [
        (1000.0, Onset::Zero, 1e-5),
        (1000.0, Onset::Zero, 3e-5),
        (1000.0, Onset::Peak, 1e-5),
        (100.0, Onset::Zero, 1e-5),
        (4000.0, Onset::Zero, 1e-5),
    ] {
        let prog = quiet_pilot(carrier, onset);
        let mut lim = [Limiter::new(&prog, THRESHOLD, 0.010, 0.040)];
        let clean = run(&prog, &mut lim, 256);
        let peaks = |r: &InputResult| -> Vec<f64> {
            let at = |q: &StepRow| q.overshoot.map_or(f64::NAN, |o| o.at * FS);
            r.rows.iter().map(at).collect()
        };
        let want = peaks(&result(&clean).inputs[0]);
        for seed in 1..=3 {
            let what = format!("{carrier} Hz {onset:?}, {rms}, seed {seed}");
            let reference = noisy(&clean.reference, rms, seed);
            let got = peaks(&analyse(&prog, &reference, &clean.outputs[0]));
            for (g, w) in got.iter().zip(&want) {
                assert_near(&what, *g, *w, 1.01);
            }
        }
    }
}

/// Two samples lost from the recording, or two repeated, put every edge after them two samples
/// off the programme: refused, whatever the noise.
#[test]
fn two_lost_samples_are_refused_through_the_noise() {
    let prog = quiet_pilot(1000.0, Onset::Zero);
    let x = played(&prog);
    // In the pilot, 1 s before the first burst.
    let at = 777 + (3.0 * FS) as usize;
    let mut lost = x.clone();
    lost.drain(at..at + 2);
    let mut repeated = x.clone();
    repeated.splice(at..at, [x[at - 2], x[at - 1]]);
    for rms in [0.0, 1e-5] {
        for seed in 1..=5 {
            for (y, off) in [(&lost, "-"), (&repeated, "+")] {
                let y = noisy(y, rms, seed);
                let r = Analyser::new(&prog, 1).push(&y, &[&y]);
                let want = format!("the first burst's start is {off}");
                assert!(
                    matches!(&r, Err(DynamicsError::Mismatch(m)) if m.contains(&want)),
                    "{want}, {rms}, seed {seed}: {r:?}"
                );
            }
        }
    }
}

/// `x` through the gain of a half and a square term whose second harmonic at a burst of
/// −10 dBFS lies `h2` dB re the fundamental.
fn squared(x: &[f32], h2: f64) -> Vec<f32> {
    // c·x² gives the second harmonic c·A/2 of a fundamental of peak A.
    let c = 2.0 * 10f64.powf((h2 + 10.0) / 20.0);
    x.iter()
        .map(|&v| (GAIN * (f64::from(v) + c * f64::from(v).powi(2))) as f32)
        .collect()
}

/// A steady distortion is stated at a burst's end however far under the burst's own edge it
/// lies: only the input's noise and arithmetic hide it.
#[test]
fn a_low_settled_distortion_is_stated() {
    for (carrier, onset) in [(1000.0, Onset::Zero), (4000.0, Onset::Peak)] {
        // 26 periods are the shortest burst whose last 10 % reaches back past the edge's
        // smear in the floor.
        for (burst, seeds) in [(26.0 / carrier, 1), (0.1, 3), (0.3, 3)] {
            let mut cfg = config(carrier, onset, &[-16.0, -10.0], &[burst], 2.0);
            cfg.pilot_dbfs = -46.0;
            let prog = programme(&cfg, FS);
            let x = played(&prog);
            for h2 in [-70.0, -80.0, -90.0] {
                let y = squared(&x, h2);
                for seed in 1..=seeds {
                    let thd = analyse(&prog, &x, &noisy(&y, 1e-6, seed)).rows[1].harmonics[1].thd;
                    // The noise lies 20 dB under the least of them.
                    assert!(
                        matches!(thd, Reading::Db(v) if (v - h2).abs() < 1.0),
                        "{carrier} Hz {onset:?}, {burst} s: {thd:?}, it is {h2} dB"
                    );
                }
            }
        }
    }
}

/// A burst whose last 10 % lies wholly within the reach of its edge still states a distortion
/// over that edge's floor.
#[test]
fn a_short_bursts_settled_distortion_is_still_stated() {
    for periods in [21.0, 25.0] {
        let cfg = config(1000.0, Onset::Zero, &[-10.0], &[periods / 1000.0], 2.0);
        let prog = programme(&cfg, FS);
        let x = played(&prog);
        let r = analyse(&prog, &x, &squared(&x, -40.0));
        let thd = r.rows[0].harmonics[1].thd;
        assert!(
            matches!(thd, Reading::Db(v) if (v + 40.0).abs() < 0.1),
            "{periods} periods: {thd:?}"
        );
    }
}

/// A steady distortion is stated at a burst's start however far under the burst's end edge it
/// lies, where that edge comes within the attack's 50 ms too.
#[test]
fn a_low_attack_distortion_is_stated() {
    for (carrier, onset, bursts) in [
        (1000.0, Onset::Zero, [0.012, 0.04, 0.052]),
        (4000.0, Onset::Peak, [0.003, 0.01, 0.05]),
    ] {
        for burst in bursts {
            let mut cfg = config(carrier, onset, &[-10.0], &[burst], 2.0);
            cfg.pilot_dbfs = -46.0;
            let prog = programme(&cfg, FS);
            let x = played(&prog);
            for h2 in [-70.0, -80.0, -90.0] {
                let y = noisy(&squared(&x, h2), 1e-6, 1);
                let thd = analyse(&prog, &x, &y).rows[0].harmonics[0].thd;
                // The noise lies 10 dB or more under the least of them.
                assert!(
                    matches!(thd, Reading::Db(v) if (v - h2).abs() < 1.0),
                    "{carrier} Hz {onset:?}, {burst} s: {thd:?}, it is {h2} dB"
                );
            }
        }
    }
}

/// A burst with few centres clear of its edges keeps them all, and still states a distortion
/// over its end edge's floor.
#[test]
fn a_short_bursts_attack_distortion_is_still_stated() {
    for periods in [7.0, 11.0] {
        let cfg = config(1000.0, Onset::Zero, &[-10.0], &[periods / 1000.0], 2.0);
        let prog = programme(&cfg, FS);
        let x = played(&prog);
        let r = analyse(&prog, &x, &squared(&x, -50.0));
        let thd = r.rows[0].harmonics[0].thd;
        assert!(
            matches!(thd, Reading::Db(v) if (v + 50.0).abs() < 0.1),
            "{periods} periods: {thd:?}"
        );
    }
}

/// A steady distortion at the pilot is stated in every rest however far under the next burst's
/// edge it lies, and in the last one, which no burst ends.
#[test]
fn a_low_distortion_at_rest_is_stated() {
    for (carrier, onset) in [
        (100.0, Onset::Zero),
        (1000.0, Onset::Zero),
        (4000.0, Onset::Peak),
    ] {
        for pilot in [-46.0, -60.0] {
            let mut cfg = config(carrier, onset, &[-10.0, -6.0], &[0.1], 2.0);
            cfg.pilot_dbfs = pilot;
            let prog = programme(&cfg, FS);
            let x = played(&prog);
            // Converters ring ahead of the next burst, over more periods the faster the carrier.
            let mut out = Converter::new(0.0);
            let rung: Vec<f32> = x.iter().chain(&[0.0; 64]).map(|&v| out.next(v)).collect();
            for (path, x) in [("bare", &x), ("converter", &rung)] {
                for h2 in [-50.0, -70.0, -80.0] {
                    // `squared` is told the level at a burst of −10 dBFS.
                    let y = noisy(&squared(x, h2 - 10.0 - pilot), 1e-8, 1);
                    let r = analyse(&prog, x, &y);
                    for (i, row) in r.rows.iter().enumerate() {
                        let thd = row.harmonics[3].thd;
                        assert!(
                            matches!(thd, Reading::Db(v) if (v - h2).abs() < 0.5),
                            "{carrier} Hz {onset:?}, pilot {pilot}, {path}, step {i}: {thd:?}, it is {h2} dB"
                        );
                    }
                }
            }
        }
    }
}
