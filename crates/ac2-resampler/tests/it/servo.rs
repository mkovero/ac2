//! The clock servo against the simulated rig (`servo_sim`): the figures measured on the rigs
//! as the noise, the truth known exactly. Each assertion message carries the measured value;
//! the bounds sit about 1.5 times above the worst of the seeds.

use ac2_resampler::servo::Mode;

use crate::servo_sim::{Run, Sim, mean_sd};

pub fn go(sim: &Sim) -> Run {
    let mut servo = ac2_resampler::servo::Servo::new(sim.cfg, crate::servo_sim::FS).unwrap();
    crate::servo_sim::run(sim, &mut servo).0
}

pub const SEEDS: [u64; 5] = [1, 2, 3, 4, 5];
/// The stamp wander on the two hosts measured: hardware PTP, software PTP.
pub const WANDERS: [f64; 2] = [15.5e-6, 27.8e-6];

fn stamps_only(seed: u64, wander: f64) -> Sim {
    let mut sim = Sim::stamps_only(seed, 3600.0);
    sim.wander_sd_s = wander;
    sim
}

/// Largest |a − b| over blocks both handed, seconds.
pub fn max_diff(a: &Run, b: &Run) -> f64 {
    a.recs
        .iter()
        .zip(&b.recs)
        .filter_map(|(x, y)| Some((x.err_s? - y.err_s?).abs()))
        .fold(0.0, f64::max)
}

/// The CM4-like device (+7 ppm, 0.25 ppm/h) for an hour on stamps alone, five seeds at each
/// host's wander. Worst over the seeds (µs, ppm, ppm/s): at 15.5 µs, error sd 13.0, peak to
/// peak 52, mean 17.8, rate sd 0.041, step change 0.025; at 27.8 µs, 18.1, 76, 20.0, 0.045,
/// 0.034. Acquired after 11.3 s.
#[test]
fn stamps_only_over_seeds_and_both_wanders() {
    // Per wander: error sd, peak-to-peak, |mean|, rate sd, step change per second.
    let bounds = [
        (20e-6, 78e-6, 27e-6, 0.062, 0.037),
        (27e-6, 114e-6, 30e-6, 0.068, 0.05),
    ];
    for (&wander, &(b_sd, b_pp, b_mean, b_rate, b_step)) in WANDERS.iter().zip(&bounds) {
        for seed in SEEDS {
            let r = go(&stamps_only(seed, wander));
            let acquired = r.first_block_after(0.0).unwrap();
            let (mean, sd) = mean_sd(&r.errors(300.0));
            let pp = r.peak_to_peak(300.0);
            let (_, rate_sd) = mean_sd(&r.rate_errors(300.0));
            let step = r.step_change_per_s(300.0);
            let last = r.recs.last().unwrap().status;
            println!(
                "wander {:.1} µs seed {seed}: acquired {acquired:.1} s, error {:+.2} ± {:.2} µs, \
                 p-p {:.1} µs, rate sd {rate_sd:.3} ppm, step ≤ {step:.4} ppm/s",
                wander * 1e6,
                mean * 1e6,
                sd * 1e6,
                pp * 1e6,
            );
            let what = format!("wander {:.1} µs seed {seed}", wander * 1e6);
            assert!(acquired <= 17.0, "{what}: acquired after {acquired} s");
            assert!(sd <= b_sd, "{what}: error sd {:.2} µs", sd * 1e6);
            assert!(pp <= b_pp, "{what}: peak-to-peak {:.1} µs", pp * 1e6);
            assert!(mean.abs() <= b_mean, "{what}: mean {:.2} µs", mean * 1e6);
            assert!(rate_sd <= b_rate, "{what}: rate sd {rate_sd:.3} ppm");
            assert!(step <= b_step, "{what}: step change {step:.4} ppm/s");
            assert_eq!(last.mode, Mode::Tracking);
        }
    }
}

/// The stamps-only time constant: every stamp suddenly reads 100 µs late, and the output
/// follows it to 63 % in about three minutes (184–186 s), at a stamp per block or a stamp a
/// second: the stamp gate, which takes the step's first stamps as outliers, delays that by
/// under two seconds.
#[test]
fn stamps_only_follow_a_step_in_about_three_minutes() {
    let mut t63s = Vec::new();
    for (every, gate) in [(1, 4.0), (10, 4.0), (1, 1e3), (10, 1e3)] {
        let sim = |step: bool| {
            let mut sim = Sim::stamps_only(1, 2000.0);
            sim.stamp_every = every;
            sim.stamp_step = step.then_some((1200.0, 100e-6));
            sim.cfg.stamp_gate = gate;
            sim
        };
        let (a, b) = (go(&sim(false)), go(&sim(true)));
        let t63 = a
            .recs
            .iter()
            .zip(&b.recs)
            .find(|(x, y)| x.t >= 1200.0 && (x.err_s.unwrap() - y.err_s.unwrap()).abs() >= 63e-6)
            .map(|(x, _)| x.t - 1200.0)
            .unwrap();
        let outliers = b
            .recs
            .iter()
            .filter(|r| r.stamp == Some(ac2_resampler::servo::StampUse::Outlier))
            .count();
        println!(
            "stamp every {every} blocks, gate {gate}: 63 % after {t63:.1} s, {outliers} stamps \
             gated"
        );
        assert!((150.0..=220.0).contains(&t63), "63 % after {t63:.1} s");
        assert!(gate > 100.0 || outliers > 0);
        t63s.push(t63);
    }
    for (gated, free) in [(t63s[0], t63s[2]), (t63s[1], t63s[3])] {
        assert!(
            (gated - free).abs() <= 2.0,
            "gated {gated:.1} s, ungated {free:.1} s"
        );
    }
}
