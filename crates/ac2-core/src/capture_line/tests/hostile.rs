//! Input the callback should never give, stalls, and the stamp's continuity under all of
//! it.

use super::*;

#[test]
fn hostile_frames_and_wakes_never_panic() {
    let nominal = 1e9 / DENSE.fs;
    let mut l = DENSE.line();
    let mut rng = Rng(0x0ddb_a110_ddba_1100);
    let wakes = [
        i64::MIN,
        i64::MIN + 1,
        i64::MAX,
        i64::MAX - 1,
        0,
        -1,
        1_000_000_000,
    ];
    let mut frame = 1u64 << 40;
    let mut host = 1_000_000_000i64;
    for i in 0..400_000u64 {
        let r = rng.next();
        // Mostly sane blocks, so lines do open, with every kind of garbage among them.
        let (f, w) = if r < 0.9 {
            frame += DENSE.block;
            host += (DENSE.block as f64 * nominal) as i64;
            (frame, host + rng.exp(LATE) as i64)
        } else if r < 0.92 {
            (frame.wrapping_add(1 << 50), host)
        } else if r < 0.93 {
            (u64::MAX - (i % 3), host)
        } else if r < 0.94 {
            (frame.wrapping_sub(1 << 30), host)
        } else if r < 0.95 {
            (i % 5, wakes[(i % 7) as usize])
        } else if r < 0.97 {
            (frame, host)
        } else {
            (frame, wakes[(i % 7) as usize])
        };
        l.observe(f, w);
        for probe in [f, frame, 0, u64::MAX, f.wrapping_add(1 << 50)] {
            let _ = l.capture_ns(probe);
            let _ = l.uncertainty_at(probe);
        }
        let _ = l.state();
        if i % 50_000 == 0 {
            l.reset();
        }
    }
    // Garbage between resets leaves nothing behind: a clean run opens and settles.
    l.reset();
    let mut rig = Rig::new(DENSE, 5, 1, 0x1357_9bdf_2468_ace0);
    let s = run(&mut l, &mut rig, 40.0, |_| (FLOOR, LATE, 3.0));
    assert_eq!(last_fig(&s).mode, LineMode::Settled);
}

#[test]
fn repeated_extreme_wakes_on_one_frame_never_panic() {
    let mut l = DENSE.line();
    for i in 0..2_000_000u64 {
        let w = if i % 2 == 0 { i64::MAX } else { i64::MIN };
        // The same frame for a whole bucket, then the next, so buckets do close.
        l.observe(i / 1_000 * 96_000, w);
        let _ = l.capture_ns(i);
        let _ = l.uncertainty_at(u64::MAX);
    }
    let _ = l.state();
}

/// Frames before the bucket being filled are counted; frames further than the gap bound
/// either way start gathering again.
#[test]
fn dropped_and_far_frames_are_counted_or_regathered() {
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 1 << 30, 0, 0x2468_1357_aaaa_5555);
    run(&mut l, &mut rig, 20.0, |_| (FLOOR, LATE, 0.0));
    let w = rig.wake(FLOOR, LATE);
    // A block a little back: dropped.
    for _ in 0..3 {
        l.observe(rig.frame - 3 * 96_000, w);
    }
    assert_eq!(figures(&l).expect("a line").dropped, 3);
    // A capture time for a frame of an earlier bucket is not answered.
    assert!(l.capture_ns(rig.frame - 2 * 96_000).is_none());
    assert!(l.capture_ns(rig.frame).is_some());
    // Further back than the gap bound: a discontinuity, gathering again from there.
    let gap = (l.max_gap_s() * DENSE.fs) as u64;
    l.observe(rig.frame - 2 * gap, w);
    assert!(matches!(l.state(), CaptureLineState::Gathering { .. }));
    // And forward past it from that new start: again.
    l.observe(rig.frame + 2 * gap, w);
    assert!(matches!(
        l.state(),
        CaptureLineState::Gathering { buckets: 0, .. }
    ));
}

#[test]
fn a_60_s_stall_is_carried_over_with_uncertainty_growing_and_a_long_one_regathers() {
    for setup in [DENSE, SETUPS[1]] {
        let mut l = setup.line();
        let mut rig = Rig::new(setup, 0, 0, 0xfeed_face_dead_beef);
        let steady = |_: f64| (FLOOR, LATE, 15.0);
        run(&mut l, &mut rig, 200.0, steady);
        let before = l.uncertainty_at(rig.frame).expect("a line");
        // The callback stalls for 60 s while the device counts on, then resumes.
        let resume = rig.frame + (60.0 * setup.fs) as u64;
        let stale = l.uncertainty_at(resume).expect("a line");
        while rig.frame < resume {
            rig.advance(setup.block, 15.0);
        }
        // Read before the resumed block closes the stalled bucket.
        let err = rig.err(&l, FLOOR + rig.least()).abs();
        let s = run(&mut l, &mut rig, 200.0, steady);
        let after = s
            .iter()
            .skip(20)
            .map(|s| s.err_ref.abs())
            .fold(0.0, f64::max);
        println!(
            "{:.0} Hz / {}: uncertainty {before:.0} ns before the stall, {stale:.0} ns at \
             its end (error then {err:.0} ns); max |err| {after:.0} ns from 20 s after",
            setup.fs, setup.block
        );
        assert!(stale > before + 50_000.0, "stale {stale}");
        assert!(stale >= err);
        assert!(honesty_margin(&s) >= 0.0);
        assert!(after < 3_000.0 + 6.0 * LATE / setup.wakes_per_s());
        assert_ne!(last_fig(&s).mode, LineMode::Opening);
        // Longer than the gap bound: nothing of the window is left to carry it over.
        let gone = rig.frame + ((l.max_gap_s() + 10.0) * setup.fs) as u64;
        while rig.frame < gone {
            rig.advance(setup.block, 15.0);
        }
        l.observe(rig.frame, rig.wake(FLOOR, LATE));
        assert!(matches!(l.state(), CaptureLineState::Gathering { .. }));
    }
}

/// Wild but continuous-count input, with stalls and far and backward frames mixed in: the
/// stamp of a block never moves by more than a ns when its own observation is applied
/// (the line changes rate only at a bucket's first frame, where it is continuous), and
/// consecutive stamps are within the rate limit of nominal spacing.
#[test]
fn no_observation_sequence_makes_capture_time_step_or_go_back() {
    let nominal = 1e9 / DENSE.fs;
    let max_rate = 300e-6;
    for seed in 1..=8u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut l = DENSE.line();
        let mut frame = 1u64 << 33;
        let mut host = 1_000_000_000i64;
        let mut prev: Option<(u64, i64)> = None;
        let mut worst_jump = 0i64;
        for _ in 0..200_000 {
            let r = rng.next();
            // Blocks sometimes skipped, a stall now and then, wakes with wild latency
            // levels jumping by milliseconds, up to 2 ms early or 20 ms late of nominal,
            // and the odd far or backward frame.
            let skip = if r < 0.0005 {
                (30.0 * DENSE.fs) as u64 / DENSE.block
            } else if r < 0.01 {
                1 + (rng.next() * 3.0) as u64
            } else {
                1
            };
            frame += DENSE.block * skip;
            host += ((DENSE.block * skip) as f64 * nominal) as i64;
            let level = if rng.next() < 0.5 {
                0.0
            } else {
                3_000_000.0 * rng.next()
            };
            let wake = host + (level + rng.exp(500_000.0) - 2_000_000.0 * rng.next()) as i64;
            let f = match rng.next() {
                x if x < 0.0005 => frame.wrapping_sub(DENSE.block * 4),
                x if x < 0.0007 => frame + (1 << 45),
                _ => frame,
            };
            let before = l.capture_ns(f);
            l.observe(f, wake);
            let Some(c) = l.capture_ns(f) else {
                prev = None;
                continue;
            };
            if f != frame {
                // A far frame restarted gathering, or a backward one was dropped.
                prev = None;
                continue;
            }
            if let Some(b) = before {
                worst_jump = worst_jump.max((c - b).abs());
                assert!((c - b).abs() <= 1, "seed {seed}: stamp moved {} ns", c - b);
            }
            assert!(l.capture_ns(f + 1).expect("a line") > c);
            if let Some((pf, pc)) = prev {
                let span = (f - pf) as f64 * nominal;
                let dev = (c - pc) as f64 - span;
                assert!(
                    dev.abs() <= max_rate * span + 1.0,
                    "seed {seed}: {dev} ns off nominal over {span} ns"
                );
            }
            prev = Some((f, c));
        }
        if let Some(f) = figures(&l) {
            assert!(f.rate_ppm.abs() <= 300.0);
        }
        assert!(worst_jump <= 1);
    }
}

#[test]
fn the_cost_of_a_bucket_close_is_small() {
    // Not a benchmark: an order of magnitude, printed, with a ceiling far above it.
    let mut l = DENSE.line();
    let mut rig = Rig::new(DENSE, 0, 0, 0xc0c0_c0c0_c0c0_c0c0);
    run(&mut l, &mut rig, 100.0, |_| (FLOOR, LATE, 1.0));
    let per_bucket = (DENSE.fs as u64).div_ceil(DENSE.block);
    let (mut close, mut other) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let (mut nc, mut no) = (0u32, 0u32);
    for i in 0..per_bucket * 200 {
        let w = rig.wake(FLOOR, LATE);
        let t = std::time::Instant::now();
        l.observe(rig.frame, w);
        let d = t.elapsed();
        if rig.frame % 96_000 < DENSE.block {
            close += d;
            nc += 1;
        } else {
            other += d;
            no += 1;
        }
        rig.advance(DENSE.block, 1.0);
        let _ = i;
    }
    let close = close / nc.max(1);
    let other = other / no.max(1);
    println!("observe: {other:?} a block, {close:?} for a block that closes a bucket");
    assert!(close < std::time::Duration::from_millis(1));
}
