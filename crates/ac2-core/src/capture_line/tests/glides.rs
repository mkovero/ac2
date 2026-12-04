//! Latency levels that move: steps glided onto, steps inside the opening, repeated steps,
//! and a drift slow enough to pass for a crystal.

use super::*;

/// When the floor shifts, s: after the sparsest setup's opening and settling.
const AT: f64 = 200.0;

/// Floor steps by `step` ns at `AT` and stays; returns the samples.
fn shifted(setup: Setup, step: f64, seed: u64, ppm: f64) -> Vec<Sample> {
    let mut l = setup.line();
    let mut rig = Rig::new(setup, 48_000, -3_000_000_000, seed);
    run(&mut l, &mut rig, AT + 400.0, |t| {
        let floor = if t >= AT { FLOOR + step } else { FLOOR };
        (floor, LATE, ppm)
    })
}

/// Checks one level shift: glide speed and slew, arrival, no overshoot, honest uncertainty
/// against the old level until the line has settled on the new one, and the glide kept in
/// the accepted figure.
fn level_shift_seeded(setup: Setup, step: f64, seed: u64) {
    let s = shifted(setup, step, seed, 5.0);
    let noise = 6.0 * LATE / setup.wakes_per_s();
    let pre = s.iter().find(|s| s.t >= AT - 1.0).expect("in range").err;
    let glide: Vec<_> = s.iter().filter(|s| s.t >= AT - 1.0).collect();
    // Largest change of the line against truth in one second (ns/s, i.e. ppb of rate),
    // and of that rate from one second to the next (ppm/s): the true rate is constant, so
    // these are the line's own moves. Each rate belongs to the middle of its second.
    let mut peak_rate = 0.0f64;
    let mut peak_slew = 0.0f64;
    let mut prev_rate: Option<(f64, f64)> = None;
    for w in glide.windows(2) {
        let dt = w[1].t - w[0].t;
        let rate = (w[1].err - w[0].err) / dt;
        let mid = 0.5 * (w[0].t + w[1].t);
        peak_rate = peak_rate.max(rate.abs());
        if let Some((p, pmid)) = prev_rate {
            peak_slew = peak_slew.max((rate - p).abs() / (mid - pmid) * 1e-3);
        }
        prev_rate = Some((rate, mid));
    }
    let within = glide
        .iter()
        .find(|s| s.t > AT && (s.err - pre - step).abs() < 10_000.0 + noise)
        .expect("reaches the new level")
        .t
        - AT;
    let overshoot = glide
        .iter()
        .map(|s| (s.err - pre) * step.signum() - step.abs())
        .fold(f64::NEG_INFINITY, f64::max);
    // Honesty: until the line is settled again, the uncertainty covers the error against
    // the old level; ever after, against the nearer level.
    let resettled = glide
        .iter()
        .find(|s| s.t > AT + within && s.fig.is_some_and(|f| f.mode == LineMode::Settled))
        .map_or(f64::INFINITY, |s| s.t);
    let left = glide
        .iter()
        .any(|s| s.fig.is_some_and(|f| f.mode == LineMode::Gliding));
    let mut margin = f64::INFINITY;
    let mut worst = None;
    for s in &glide {
        let old = (s.err - pre).abs();
        let new = (s.err - pre - step).abs();
        let owed = if s.t < resettled { old } else { old.min(new) };
        if s.unc - owed < margin {
            margin = s.unc - owed;
            worst = Some((s.t, owed, s.unc, s.fig.map(|f| f.mode)));
        }
    }
    if margin < 0.0 {
        println!("dishonest: {worst:?}");
    }
    let last = s.last().expect("in range");
    let end = last.fig.expect("a line");
    println!(
        "{:.0} Hz / {}: shift {step:+.0} ns: within 10 µs after {within:.0} s, settled again \
         at {resettled:.0} s, peak line move {peak_rate:.0} ns/s, peak rate change \
         {peak_slew:.4} ppm/s, overshoot {overshoot:.0} ns, smallest uncertainty margin \
         {margin:.0} ns, accepted glide {:.0} ns, final uncertainty {:.0} ns",
        setup.fs, setup.block, end.accepted_glide_ns, end.uncertainty_ns
    );
    assert!(margin >= 0.0, "dishonest by {margin} ns");
    assert!(left, "never left settled");
    assert_eq!(end.mode, LineMode::Settled);
    assert!(
        (end.accepted_glide_ns - step.abs()).abs() < 0.1 * step.abs() + noise,
        "accepted {}",
        end.accepted_glide_ns
    );
    assert!((last.err - pre - step).abs() < 3_000.0 + noise);
    if setup.wakes_per_s() >= 300.0 {
        // Slew 0.05 ppm/s with the braking curve planned at half of it: a 100 µs glide
        // peaks near √(2 · 0.025 ppm/s · 100 µs) ≈ 2.2 ppm, i.e. 2.2 µs per second.
        assert!(peak_rate < 3_000.0, "peak {peak_rate} ns/s");
        // Stamps are whole ns: ±1 ns on each of three samples a second apart reads as up
        // to 0.002 ppm/s of slew on top of the limit's 0.05.
        assert!(
            peak_slew <= 0.0525,
            "rate changed {peak_slew} ppm in a second"
        );
        assert!(
            (40.0..150.0).contains(&within),
            "within 10 µs after {within} s"
        );
        assert!(overshoot < 3_000.0, "overshoot {overshoot} ns");
    }
}

#[test]
fn floor_rising_100_us_is_glided_onto_with_honest_uncertainty() {
    for seed in 1..=16u64 {
        level_shift_seeded(DENSE, 100_000.0, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    }
}

#[test]
fn floor_falling_100_us_is_glided_onto_with_honest_uncertainty() {
    for seed in 1..=16u64 {
        level_shift_seeded(DENSE, -100_000.0, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    }
}

#[test]
fn floor_shift_is_glided_onto_at_every_block_setup() {
    // With about ten wakes a second each floor scatters by tens of µs, so the quiet region
    // widens to what eight floors resolve; a 100 µs shift still leaves it.
    for setup in SETUPS {
        for seed in 1..=4u64 {
            level_shift_seeded(setup, 100_000.0, seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        }
    }
}

#[test]
fn floor_shift_that_returns_after_10_s_barely_moves_the_line() {
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 0, 0x1234_5678_9abc_def1);
    let s = run(&mut l, &mut rig, 300.0, |t| {
        let floor = if (100.0..110.0).contains(&t) {
            FLOOR + 100_000.0
        } else {
            FLOOR
        };
        (floor, LATE, 0.0)
    });
    let pre = s.iter().find(|s| s.t >= 99.0).expect("in range").err;
    let peak = s
        .iter()
        .filter(|s| s.t >= 99.0)
        .map(|s| (s.err - pre).abs())
        .fold(0.0, f64::max);
    let f = last_fig(&s);
    println!(
        "returning shift: peak line excursion {peak:.0} ns, accepted glide {:.0} ns",
        f.accepted_glide_ns
    );
    assert!(peak < 10_000.0, "peak {peak} ns");
    assert!(f.accepted_glide_ns < 10_000.0);
    assert!(honesty_margin(&s[..100]) >= 0.0);
}

/// A floor shift of `step` at `at` s after `rig`'s start, at 5 ppm, for 2000 s.
fn opening_shift(l: &mut CaptureLine, rig: &mut Rig, at: f64, step: f64) -> Vec<Sample> {
    let t0 = rig.t();
    run(l, rig, 2_000.0, move |t| {
        let floor = if t - t0 >= at { FLOOR + step } else { FLOOR };
        (floor, LATE, 5.0)
    })
}

fn report_opening_shift(what: &str, s: &[Sample], step: f64) {
    let t0 = s[0].t;
    let opened = first_line(s) - t0;
    let first_rate = s.iter().find_map(|s| s.fig).expect("opens").rate_ppm;
    let f = last_fig(s);
    let lag = s
        .iter()
        .rev()
        .take(100)
        .map(|s| (s.err - step).abs())
        .fold(0.0, f64::max);
    let peak = s
        .iter()
        .filter(|s| s.fig.is_some())
        .map(|s| (s.err - step).abs())
        .fold(0.0, f64::max);
    println!(
        "{what} {step:+.0} ns: opened after {opened:.0} s at {first_rate:.3} ppm, peak |err| \
         {peak:.0} ns, last 100 s |err| ≤ {lag:.0} ns, rate {:.3} ppm",
        f.rate_ppm
    );
    // The opening slid past the step: it opens on the new level at the right rate.
    assert!((first_rate - 5.0).abs() < 0.5, "opened at {first_rate} ppm");
    assert!(lag < 3_000.0, "lag {lag} ns");
    assert!((f.rate_ppm - 5.0).abs() < 0.1, "rate {} ppm", f.rate_ppm);
    assert!(honesty_margin(s) >= 0.0);
}

#[test]
fn floor_shift_inside_the_opening_is_not_taken_as_rate() {
    for step in [100_000.0, -100_000.0] {
        let mut l = DENSE.line();
        let mut rig = Rig::new(DENSE, 0, 0, 0x7777_1111_2222_3333);
        let s = opening_shift(&mut l, &mut rig, 4.0, step);
        report_opening_shift("shift at 4 s", &s, step);
    }
}

#[test]
fn floor_shift_5_s_after_reset_is_not_taken_as_rate() {
    for step in [100_000.0, -100_000.0] {
        let mut l = DENSE.line();
        let mut rig = Rig::new(DENSE, 0, 0, 0x7777_4444_5555_6666);
        run(&mut l, &mut rig, 30.0, |_| (FLOOR, LATE, 5.0));
        l.reset();
        rig.frame = 1 << 40;
        let s = opening_shift(&mut l, &mut rig, 5.0, step);
        report_opening_shift("shift 5 s after reset", &s, step);
    }
}

#[test]
fn two_shifts_30_s_apart_stay_in_the_accepted_glide() {
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 0, 0x2222_3333_4444_5555);
    let s = run(&mut l, &mut rig, 900.0, |t| {
        let floor =
            FLOOR + 100_000.0 * (f64::from(u8::from(t >= 100.0)) + f64::from(u8::from(t >= 130.0)));
        (floor, LATE, -8.0)
    });
    let f = last_fig(&s);
    let at_400 = s
        .iter()
        .find(|s| s.t >= 400.0)
        .and_then(|s| s.fig)
        .expect("a line");
    println!(
        "two shifts: accepted glide {:.0} ns at 400 s, {:.0} ns at 900 s; uncertainty {:.0} \
         ns at 900 s, mode {:?}",
        at_400.accepted_glide_ns, f.accepted_glide_ns, f.uncertainty_ns, f.mode
    );
    // The short-term figure has long forgotten both; the accepted glide has not.
    assert_eq!(f.mode, LineMode::Settled);
    assert!(f.uncertainty_ns < 10_000.0);
    assert!((f.accepted_glide_ns - 200_000.0).abs() < 20_000.0);
    assert_eq!(f.accepted_glide_ns, at_400.accepted_glide_ns);
}

#[test]
fn latency_drifting_100_us_over_300_s_is_taken_as_rate_a_known_limit() {
    // Wakes alone cannot tell this from a crystal 0.33 ppm off: the floor moves as a line
    // would. The rate estimate absorbs it, the line follows with no steering, and neither
    // the short-term uncertainty nor the accepted glide shows it. The rate figure is off by
    // the drift's 0.33 ppm while it lasts, and its own uncertainty does not cover that.
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 0, 0x3333_4444_5555_6666);
    let drift = |t: f64| 100_000.0 * ((t - 100.0) / 300.0).clamp(0.0, 1.0);
    let s = run(&mut l, &mut rig, 600.0, move |t| {
        (FLOOR + drift(t), LATE, 12.0)
    });
    let mid = s
        .iter()
        .find(|s| s.t >= 300.0)
        .and_then(|s| s.fig)
        .expect("a line");
    let f = last_fig(&s);
    let max_unc = s
        .iter()
        .filter(|s| s.t >= 100.0)
        .filter_map(|s| s.fig)
        .map(|f| f.uncertainty_ns)
        .fold(0.0, f64::max);
    let followed = s.last().expect("in range").err;
    println!(
        "latency drift 100 µs / 300 s: rate {:.3} ± {:.3} ppm mid-drift (crystal 12), line \
         moved {followed:.0} ns with it, largest uncertainty {max_unc:.0} ns, accepted glide \
         {:.0} ns, mode mid-drift {:?}",
        mid.rate_ppm, mid.rate_uncertainty_ppm, f.accepted_glide_ns, mid.mode
    );
    assert!((mid.rate_ppm - 12.333).abs() < 0.1, "rate {}", mid.rate_ppm);
    assert!((followed - 100_000.0).abs() < 5_000.0);
    assert!(max_unc < 50_000.0);
    assert!(f.accepted_glide_ns < 10_000.0);
}
