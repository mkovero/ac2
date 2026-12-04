//! A steady or slowly changing clock under unchanged latency, at each block setup.

use super::*;

/// Steady device 37 ppm slow, unchanged floor, for `seconds`.
fn steady_run(setup: Setup, seconds: f64, seed: u64) -> Vec<Sample> {
    let mut l = setup.line();
    let mut rig = Rig::new(setup, 1_000, 7_000_000_000, seed);
    run(&mut l, &mut rig, seconds, |_| (FLOOR, LATE, 37.0))
}

#[test]
fn steady_floor_is_tracked_honestly_at_every_block_setup() {
    for setup in SETUPS {
        let s = steady_run(setup, 300.0, 0x2545_f491_4f6c_dd1d);
        let opened = first_line(&s);
        let settled = first_settled(&s);
        let after: Vec<_> = s.iter().filter(|s| s.t >= settled).collect();
        let max_err = after.iter().map(|s| s.err_ref.abs()).fold(0.0, f64::max);
        let margin = honesty_margin(&s);
        let f = last_fig(&s);
        // Once settled the line does not flicker out of it under an unchanged floor.
        let unsettled = after
            .iter()
            .filter(|s| s.fig.is_some_and(|f| f.mode != LineMode::Settled))
            .count();
        // The least-late of n wakes of mean lateness L is late by about L / n, and the
        // line sits on the mean of the bucket floors.
        let floor_late = LATE / setup.wakes_per_s();
        println!(
            "{:.0} Hz / {}: opened {opened:.0} s, settled {settled:.0} s, max |err| {max_err:.0} \
             ns, rate {:.3} ± {:.3} ppm, uncertainty {:.0} ns, spread {:.0} ns, lateness \
             {:.0} ns, honesty margin {margin:.0} ns, unsettled after {unsettled}",
            setup.fs,
            setup.block,
            f.rate_ppm,
            f.rate_uncertainty_ppm,
            f.uncertainty_ns,
            f.floor_spread_ns,
            f.mean_lateness_ns.unwrap_or(f64::NAN),
        );
        assert!(margin >= 0.0, "dishonest by {margin} ns");
        assert_eq!(unsettled, 0);
        assert!(
            max_err < 3_000.0 + 6.0 * floor_late,
            "max error {max_err} ns"
        );
        assert!(
            (f.rate_ppm - 37.0).abs() <= f.rate_uncertainty_ppm,
            "rate {} ± {}",
            f.rate_ppm,
            f.rate_uncertainty_ppm
        );
        // One one-second bucket's n wakes: their mean lateness scatters by LATE / √n.
        let late = f.mean_lateness_ns.expect("tracked bucket");
        let wakes = setup.wakes_per_s();
        assert!(
            (late - LATE).abs() < 4.0 * LATE / wakes.sqrt() + floor_late,
            "lateness {late}"
        );
    }
}

#[test]
fn first_figure_withholds_lateness_taken_against_nominal() {
    let s = steady_run(DENSE, 20.0, 0x1111_2222_3333_4444);
    let first = s.iter().find_map(|s| s.fig).expect("opens");
    assert_eq!(first.mean_lateness_ns, None);
    assert_eq!(first.mode, LineMode::Opening);
    assert!(last_fig(&s).mean_lateness_ns.is_some());
}

#[test]
fn lateness_burst_over_an_unchanged_floor_does_not_move_the_line() {
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 1_000, 0xdead_beef_cafe_f00d);
    let s = run(&mut l, &mut rig, 200.0, |t| {
        let late = if (100.0..105.0).contains(&t) {
            3.0 * LATE
        } else {
            LATE
        };
        (FLOOR, late, -12.0)
    });
    let before = s.iter().find(|s| s.t >= 99.0).expect("in range").err;
    let moved = s
        .iter()
        .filter(|s| s.t >= 99.0)
        .map(|s| (s.err - before).abs())
        .fold(0.0, f64::max);
    // Thrice the lateness lifts each bucket floor by about 2 · LATE / n (1.3 µs here):
    // real evidence for five seconds, which the line may follow that far and no further.
    let lift = 2.0 * LATE / DENSE.wakes_per_s();
    println!("burst: line moved at most {moved:.0} ns, floors lifted by about {lift:.0} ns");
    assert!(moved < lift + 1_000.0, "moved {moved} ns");
}

/// A device whose rate follows `ppm(t)` under an unchanged floor; returns the samples.
fn clock_run(setup: Setup, seconds: f64, seed: u64, ppm: impl Fn(f64) -> f64) -> Vec<Sample> {
    let mut l = setup.line();
    let mut rig = Rig::new(setup, 0, 0, seed);
    run(&mut l, &mut rig, seconds, |t| (FLOOR, LATE, ppm(t)))
}

/// Largest |lag| over samples in `[from, to)`, and the rate error at the end.
fn lag_and_rate(s: &[Sample], from: f64, to: f64, ppm_end: f64) -> (f64, f64) {
    let lag = s
        .iter()
        .filter(|s| (from..to).contains(&s.t))
        .map(|s| s.err_ref.abs())
        .fold(0.0, f64::max);
    (lag, last_fig(s).rate_ppm - ppm_end)
}

#[test]
fn crystal_ramp_below_half_the_slew_limit_is_followed_with_a_small_settled_lag() {
    // 0.025 ppm/s for 120 s: the settled lag is ρ · 8 s · 8 s ≈ 1.6 µs.
    let s = clock_run(DENSE, 400.0, 0x0bad_cafe_0bad_cafe, |t| {
        20.0 + 0.025 * (t - 100.0).clamp(0.0, 120.0)
    });
    let (during, _) = lag_and_rate(&s, 160.0, 220.0, 23.0);
    let (after, rate_err) = lag_and_rate(&s, 300.0, 400.0, 23.0);
    let margin = honesty_margin(&s);
    println!(
        "ramp 0.025 ppm/s: lag {during:.0} ns late in the ramp, {after:.0} ns after, rate error \
         {rate_err:.3} ppm, honesty margin {margin:.0} ns"
    );
    assert!(during < 4_000.0, "lag {during} ns");
    assert!(after < 3_000.0, "lag {after} ns");
    assert!(rate_err.abs() < 0.15, "rate error {rate_err} ppm");
    assert!(margin >= 0.0);
}

#[test]
fn crystal_ramp_at_the_slew_limit_is_followed_with_a_lag_that_grows_while_it_lasts() {
    // 0.05 ppm/s for 60 s: the line's rate may change no faster than this, so it cannot
    // also catch up the shortfall it built while its estimate responded.
    for setup in SETUPS {
        let s = clock_run(setup, 500.0, 0x0bad_f00d_0bad_f00d, |t| {
            20.0 + 0.05 * (t - 100.0).clamp(0.0, 60.0)
        });
        let (peak, _) = lag_and_rate(&s, 100.0, 300.0, 23.0);
        let peak_at = s
            .iter()
            .filter(|s| (100.0..300.0).contains(&s.t))
            .max_by(|a, b| a.err_ref.abs().total_cmp(&b.err_ref.abs()))
            .expect("in range")
            .t;
        let (after, rate_err) = lag_and_rate(&s, 400.0, 500.0, 23.0);
        let margin = honesty_margin(&s);
        println!(
            "{:.0} Hz / {}: ramp 0.05 ppm/s for 60 s: peak lag {peak:.0} ns at {peak_at:.0} s, \
             {after:.0} ns from 400 s, rate error {rate_err:.3} ppm, honesty margin {margin:.0} ns",
            setup.fs, setup.block
        );
        let floor_late = LATE / setup.wakes_per_s();
        assert!(peak < 40_000.0 + 6.0 * floor_late, "peak lag {peak} ns");
        assert!(after < 3_000.0 + 6.0 * floor_late, "lag {after} ns");
        assert!(rate_err.abs() < 0.3, "rate error {rate_err} ppm");
        assert!(margin >= 0.0);
    }
}

#[test]
fn crystal_ramp_of_0_03_ppm_per_s_ends_on_the_right_rate_and_lag() {
    let s = clock_run(DENSE, 500.0, 0x0303_0303_0303_0303, |t| {
        20.0 + 0.03 * (t - 100.0).clamp(0.0, 60.0)
    });
    let (peak, _) = lag_and_rate(&s, 100.0, 300.0, 21.8);
    let (after, rate_err) = lag_and_rate(&s, 300.0, 500.0, 21.8);
    let settled_again = s
        .iter()
        .filter(|s| s.t > 160.0)
        .find(|s| s.err_ref.abs() < 2_000.0)
        .expect("closes")
        .t;
    println!(
        "ramp 0.03 ppm/s: peak lag {peak:.0} ns, within 2 µs from {settled_again:.0} s, \
         {after:.0} ns from 300 s, rate error {rate_err:.3} ppm"
    );
    assert!(after < 3_000.0, "lag {after} ns");
    assert!(rate_err.abs() < 0.15);
    assert!(honesty_margin(&s) >= 0.0);
}

#[test]
fn crystal_rate_step_of_2_ppm_ends_on_the_right_rate_and_lag() {
    let s = clock_run(DENSE, 600.0, 0x0202_0202_0202_0202, |t| {
        if t < 100.0 { 5.0 } else { 7.0 }
    });
    let (peak, _) = lag_and_rate(&s, 100.0, 600.0, 7.0);
    let back = s
        .iter()
        .filter(|s| s.t > 100.0)
        .rev()
        .find(|s| s.err_ref.abs() > 3_000.0)
        .map_or(100.0, |s| s.t);
    let (after, rate_err) = lag_and_rate(&s, 400.0, 600.0, 7.0);
    println!(
        "rate step 2 ppm: peak lag {peak:.0} ns, within 3 µs for good from {back:.0} s, \
         {after:.0} ns from 400 s, rate error {rate_err:.3} ppm"
    );
    assert!(after < 3_000.0, "lag {after} ns");
    assert!(rate_err.abs() < 0.15);
    assert!(honesty_margin(&s) >= 0.0);
}

#[test]
fn sparse_wakes_at_37_ppm_reach_the_right_rate_with_small_lag() {
    // About ten wakes a second: each floor scatters by tens of µs, so the opening
    // gathers for longer and the rate estimate is corrected from the floor's motion.
    let setup = SETUPS[1];
    let s = steady_run(setup, 800.0, 0x4141_4141_4141_4141);
    let opened = first_line(&s);
    let f = last_fig(&s);
    let lag = s
        .iter()
        .filter(|s| s.t >= 600.0)
        .map(|s| s.err_ref.abs())
        .fold(0.0, f64::max);
    println!(
        "44.1 kHz / 4096: opened {opened:.0} s, lag {lag:.0} ns over the last 200 s, rate {:.3} \
         ± {:.3} ppm",
        f.rate_ppm, f.rate_uncertainty_ppm
    );
    assert!(
        lag < 6.0 * LATE / setup.wakes_per_s() + 3_000.0,
        "lag {lag}"
    );
    assert!((f.rate_ppm - 37.0).abs() < 0.5);
    assert!(honesty_margin(&s) >= 0.0);
}

#[test]
fn a_day_at_frame_counts_past_1e10_keeps_nanosecond_resolution() {
    // 48 kHz in 1024-frame blocks at the full lateness: 47 wakes a second, so each floor
    // scatters by about 5 µs.
    let setup = SETUPS[2];
    let mut l = setup.line();
    let mut rig = Rig::new(
        setup,
        10_000_000_000,
        500_000_000_000_000,
        0x0123_4567_89ab_cdef,
    );
    let mut max_err = 0.0f64;
    let mut margin = f64::INFINITY;
    let mut next = 0.0;
    while rig.t() < 86_400.0 {
        // A diurnal swing of ±0.5 ppm.
        let ppm = 10.0 + 0.5 * (rig.t() * std::f64::consts::TAU / 86_400.0).sin();
        let w = rig.wake(FLOOR, LATE);
        l.observe(rig.frame, w);
        if rig.t() >= next {
            next += 1.0;
            rig.tick();
            if l.capture_ns(rig.frame).is_some() {
                let e = rig.err(&l, FLOOR + rig.least());
                margin = margin.min(l.uncertainty_at(rig.frame).expect("a line") - e.abs());
                if rig.t() > 300.0 {
                    max_err = max_err.max(e.abs());
                }
            }
        }
        rig.advance(setup.block, ppm);
    }
    let f = figures(&l).expect("a line");
    println!(
        "day: frame {}, max |err| {max_err:.0} ns, rate {:.3} ppm, uncertainty {:.0} ns, \
         honesty margin {margin:.0} ns, mode {:?}",
        rig.frame, f.rate_ppm, f.uncertainty_ns, f.mode
    );
    assert!(max_err < 30_000.0, "max error {max_err} ns");
    assert!(margin >= 0.0);
    // Frame-to-frame steps at 4e9 frames past the start: nominal 20 833.33 ns ± ppm, to
    // the ns.
    let f0 = rig.frame;
    let c0 = l.capture_ns(f0).expect("a line");
    let per = (l.capture_ns(f0 + 4096).expect("a line") - c0) as f64 / 4096.0;
    assert!(
        (per / (1e9 / setup.fs) - 1.0 - 10e-6).abs() < 1e-6,
        "{per} ns per frame"
    );
    for k in 1..=4096u64 {
        let c = l.capture_ns(f0 + k).expect("a line");
        let want = c0 as f64 + k as f64 * per;
        assert!((c as f64 - want).abs() <= 1.0, "frame +{k}: {c} vs {want}");
    }
}

#[test]
fn reset_forgets_the_line_and_reopens() {
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 0, 0x5555_aaaa_3333_cccc);
    run(&mut l, &mut rig, 30.0, |_| (FLOOR, LATE, 37.0));
    assert_eq!(figures(&l).expect("a line").mode, LineMode::Settled);
    l.reset();
    assert!(l.capture_ns(rig.frame).is_none());
    assert_eq!(
        l.state(),
        CaptureLineState::Gathering {
            buckets: 0,
            needed: 8,
            dropped: 0
        }
    );
    // The device reopened: count restarts at 0, the host clock carries on.
    rig.frame = 0;
    let s = run(&mut l, &mut rig, 60.0, |_| (FLOOR, LATE, 37.0));
    let t0 = s[0].t;
    let opened = first_line(&s) - t0;
    let settled = first_settled(&s) - t0;
    println!("reset: line again after {opened:.0} s, settled after {settled:.0} s");
    assert!(settled <= 25.0);
    assert!(s.last().expect("in range").err_ref.abs() < 3_000.0);
}

#[test]
fn the_line_is_small_and_fixed_size() {
    let size = std::mem::size_of::<CaptureLine>();
    println!("CaptureLine: {size} bytes");
    assert!(size <= 13 * 1024, "{size} bytes");
}
