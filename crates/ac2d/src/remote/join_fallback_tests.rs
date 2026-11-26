//! An engaged rig's columns while its servo does not place them, and a step of system time on
//! either rig: a single-channel use of a remote input keeps the audio that arrives, and no
//! relation across the rigs is vouched for over what the servo did not place.

use super::*;
use crate::remote::track::ServoReport;

/// Seconds of column `col` in `blocks` that are gaps.
fn gap_s(blocks: &[Block], col: usize) -> f64 {
    let frames: u32 = blocks
        .iter()
        .flat_map(|b| b.marks.gaps(col).iter().map(|g| g.end - g.start))
        .sum();
    f64::from(frames) / f64::from(RATE)
}

fn counted(blocks: &[Block], col: usize) -> usize {
    blocks.iter().filter(|b| b.marks.counted(col)).count()
}

fn servo(p: &Pair) -> ServoReport {
    p.joiner.rigs[0]
        .track
        .report(p.joiner.latest)
        .servo
        .expect("started")
}

/// The hand-over takes the block from the count path: no gap, `count_placed` and no `tracked`
/// on it; the first block the servo places is `switched` (averages restart) and `tracked`.
#[test]
fn the_hand_over_block_is_counted_not_a_gap() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(0.5);
    let blocks = p.take();
    let hand = blocks
        .iter()
        .position(|b| b.marks.counted(1))
        .expect("handed over");
    for col in [1, 2] {
        assert!(blocks[hand].marks.gaps(col).is_empty(), "column {col}");
        assert_eq!(blocks[hand].marks.get(col).and_then(|m| m.tracked), None);
        assert!(
            !blocks[hand].marks.breaks(col),
            "the same ring as before engaging"
        );
        let next = blocks[hand + 1].marks.get(col).expect("marked");
        assert!(
            !next.count_placed && next.switched && next.tracked.is_some(),
            "{next:?}"
        );
        assert!(blocks[hand + 1].marks.breaks(col));
        // The count path's k was set at the anchor; the servo places by the clock, some
        // 7 ppm of the time since apart: the first block back carries that as a slip.
        assert!(next.slip.abs() < 20, "{}", next.slip);
    }
    assert_eq!(counted(&blocks[hand + 2..], 1), 0);
    assert_eq!(gap_s(&blocks, 1), 0.0);
}

/// Stamps stop, then the remote rig loses capture while they are stopped: the servo cannot
/// re-acquire its phase, and the columns come from the count path, as they did before any
/// tracking, the gap's own late run (the count path finding the new capture time) the only
/// audio missed. Stamps back: on the servo again.
#[test]
fn a_gap_while_stamps_are_stopped_leaves_the_columns_to_the_count_path() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(3.0);
    p.take();
    let from = p.remote;
    p.unstamped = Some(from..from + 40 * u64::from(RATE));
    p.run(5.0);
    p.gap = Some((p.remote + u64::from(THEIRS) * 4, 2400));
    p.run(30.0);
    let blocks = p.take();
    let s = servo(&p);
    assert!(s.engaged);
    assert_eq!(s.status.mode, ac2_resampler::servo::Mode::Acquiring);
    for col in [1, 2] {
        // Before any tracking the count path misses the 2400 lost samples' arrival for its
        // one-second dry run, then slips onto the new capture time.
        let g = gap_s(&blocks, col);
        assert!(g <= 1.2, "column {col}: {g} s of gap");
        assert!(counted(&blocks, col) > blocks.len() / 2, "column {col}");
        let tail = &blocks[blocks.len() - 40..];
        assert!(tail.iter().all(|b| b.marks.gaps(col).is_empty()));
        assert!(
            tail.iter()
                .all(|b| b.marks.get(col).is_some_and(|m| m.tracked.is_none())),
            "a counted column is not marked tracked"
        );
    }
    // Stamps back: re-acquired, the servo's again.
    p.run(10.0);
    p.take();
    p.run(5.0);
    let blocks = p.take();
    assert_eq!(counted(&blocks, 1), 0);
    assert_eq!(gap_s(&blocks, 1), 0.0);
    let (err, n) = worst(&p, &blocks, 1);
    assert!(n > 0 && err < 0.005, "{err}");
}

/// A rate step: while the servo re-acquires in full (23 s), the columns are counted, never
/// a gap.
#[test]
fn slow_a_rate_reacquire_leaves_the_columns_to_the_count_path() {
    let mut p = Pair::noisy(7.0, 5);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    p.step(12.6);
    let mut acquiring = 0;
    for _ in 0..120 {
        p.run(1.0);
        if p.joiner.rigs[0]
            .track
            .report(p.joiner.latest)
            .servo
            .is_some_and(|s| {
                s.status.mode == ac2_resampler::servo::Mode::Acquiring && s.reacquired == 1
            })
        {
            acquiring += 1;
        }
    }
    let blocks = p.take();
    assert_eq!(servo(&p).reacquired, 1);
    assert!(acquiring >= 15, "{acquiring} s acquiring");
    assert!(counted(&blocks, 1) > 0);
    // A whole minute and a half: the count path's own slips at most, never a lasting gap.
    assert!(gap_s(&blocks, 1) < 0.1, "{}", gap_s(&blocks, 1));
}

/// A step of system time under the servo's gate is not told from stamp wander: no step is
/// detected and the servo follows the line's ramp (peak 4/3 of the step) as phase, the
/// placement moved by under 2.5 times the step (36 µs at most measured for 20 µs), on
/// either rig.
#[test]
fn slow_a_small_step_of_system_time_is_followed_as_wander() {
    for on_a in [false, true] {
        let mut p = Pair::new(7.0);
        p.track();
        p.engage(100.0);
        p.run(2.0);
        p.take();
        let at = stamp(p.next as f64) + 1_000_000_000;
        let line = SteppedLine::new(at, 20_000);
        if on_a {
            p.a_line = Some(line);
        } else {
            p.b_line = Some(line);
        }
        for _ in 0..120 {
            p.run(1.0);
            assert!(!servo(&p).stepped, "on A: {on_a}");
        }
        let blocks = p.take();
        assert_eq!(gap_s(&blocks, 1), 0.0);
        assert_eq!(counted(&blocks, 1), 0);
        // 200 Hz moved by 50 µs errs by 0.063 in a sine of unit amplitude.
        let (err, _) = worst(&p, &blocks, 1);
        assert!(err < 0.063, "on A: {on_a}: {err}");
    }
}

/// A step of system time on either rig: detected within a few stamps, the estimate from
/// before it put back (no stamp of it taken for rate), the placement unvouched back past the
/// step, the stamps set aside while the stamp lines hold its ramp (the servo coasting, the
/// columns never a gap), then re-acquired in full on clean stamps, the engagement kept.
#[test]
fn slow_a_step_of_system_time_is_set_aside_until_the_lines_are_clean() {
    for (on_a, step_ns) in [
        (false, 2_000_000),
        (false, -2_000_000),
        (true, 2_000_000),
        (false, 1_000_000_000),
    ] {
        let mut p = Pair::new(7.0);
        p.track();
        p.engage(100.0);
        p.run(5.0);
        let at = stamp(p.next as f64) + 500_000_000;
        let line = SteppedLine::new(at, step_ns);
        if on_a {
            p.a_line = Some(line);
        } else {
            p.b_line = Some(line);
        }
        let case = format!("on A: {on_a}, {step_ns} ns");
        let mut seen = None;
        for t in 1..=15 {
            p.run(1.0);
            let s = servo(&p);
            if s.stepped {
                seen = Some((t, s));
                break;
            }
        }
        let (t, s) = seen.unwrap_or_else(|| panic!("{case}: no step seen"));
        assert!(s.unvouched_s >= t as f64, "{case}: {s:?}");
        assert!(s.engaged && s.reacquired == 0, "{case}: {s:?}");
        // Held for the lines' minute: coasting on the estimate from before the step, the
        // placement steered back to it from what the stamps before detection pulled it by.
        p.run(20.0);
        let blocks = p.take();
        assert_eq!(gap_s(&blocks, 1), 0.0, "{case}");
        p.run(20.0);
        let s = servo(&p);
        assert!(s.stepped, "{case}: {s:?}");
        let blocks = p.take();
        assert_eq!(gap_s(&blocks, 1), 0.0, "{case}");
        let (err, _) = worst(&p, &blocks, 1);
        assert!(err < 0.01, "{case}: coasting errs {err}");
        // The lines are clean a minute after detection: re-acquired on them in full (23 s),
        // rate and phase, the engagement kept.
        p.run(50.0);
        let s = servo(&p);
        assert!(!s.stepped, "{case}: {s:?}");
        assert_eq!(
            s.status.mode,
            ac2_resampler::servo::Mode::Tracking,
            "{case}"
        );
        assert!(s.engaged && s.reacquired == 1, "{case}: {s:?}");
        let rate = s.status.rate_ppm.expect("acquired");
        assert!((rate - 7.0).abs() < 0.5, "{case}: {rate}");
        let blocks = p.take();
        assert!(gap_s(&blocks, 1) < 0.1, "{case}: {}", gap_s(&blocks, 1));
    }
}
