//! An engaged rig's columns while its servo does not place them, and a step of system time on
//! either rig: a single-channel use of a remote input keeps the audio that arrives, and no
//! relation across the rigs is vouched for over what the servo did not place.

use super::*;
use crate::remote::track::ServoReport;

/// Seconds of column `col` in `blocks` that are gaps.
pub(super) fn gap_s(blocks: &[Block], col: usize) -> f64 {
    let frames: u32 = blocks
        .iter()
        .flat_map(|b| b.marks.gaps(col).iter().map(|g| g.end - g.start))
        .sum();
    f64::from(frames) / f64::from(RATE)
}

/// Blocks of column `col` in `blocks` marked with a slip: after the hand-over, the input's
/// map is the servo's, which a counted stretch never moves.
pub(super) fn slips(blocks: &[Block], col: usize) -> usize {
    blocks
        .iter()
        .filter(|b| b.marks.get(col).is_some_and(|m| m.slip != 0))
        .count()
}

/// Both inputs of the rig change paths at the same blocks: a transfer function between them
/// restarts once, on both sides at once, and the two stay where they were against each
/// other (one servo places them both).
fn together(blocks: &[Block]) {
    let path = |b: &Block, col| {
        b.marks
            .get(col)
            .map(|m| (m.count_placed, m.switched, m.slip, m.tracked))
    };
    for b in blocks {
        assert_eq!(path(b, 1), path(b, 2), "block at {}", b.start_sample);
    }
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
    // The inputs anchor on the first block.
    let anchored = 0;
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
        // The count path's k was set at the anchor; the servo places by the clock, 7 ppm
        // of the time since apart (the remote rig's index ahead: k smaller): the first
        // block back carries that as a slip, to the sample.
        let since = (blocks[hand + 1].start_sample - anchored) as f64;
        let drift = -7e-6 * since;
        assert!(
            next.slip != 0 && (next.slip as f64 - drift).abs() <= 1.0,
            "{} against {drift:.2}",
            next.slip
        );
    }
    assert_eq!(counted(&blocks[hand + 2..], 1), 0);
    assert_eq!(gap_s(&blocks, 1), 0.0);
    together(&blocks);
}

/// A stall on the link past the link offset: the frames come after their blocks, so neither
/// the servo's place nor the count path's ring holds them. The column stays the servo's, a
/// gap, marked tracked: no change of path for a block neither path has.
#[test]
fn a_frame_later_than_the_link_offset_leaves_the_column_on_the_servo() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    for _ in 0..(RATE / OURS) {
        p.push_with(BlockFlags::NONE, false);
    }
    p.run(3.0);
    let blocks = p.take();
    for col in [1, 2] {
        assert!(
            gap_s(&blocks, col) > 0.0,
            "column {col}: the stall is a gap"
        );
        assert_eq!(counted(&blocks, col), 0, "column {col}");
        assert_eq!(slips(&blocks, col), 0, "column {col}");
        assert!(
            blocks.iter().all(|b| b
                .marks
                .get(col)
                .is_some_and(|m| !m.switched && m.tracked.is_some())),
            "column {col}"
        );
    }
}

/// The shift, samples, that best lays column `col` of `b` onto the signal at the remote
/// rig's true sample time, and the worst error left at it, over the block's frames that are
/// not gaps.
fn shift_of(p: &Pair, b: &Block, col: usize) -> (f64, f32) {
    let gaps = b.marks.gaps(col);
    let frames: Vec<usize> = (0..b.frames as usize)
        .filter(|&f| !gaps.iter().any(|g| g.contains(&(f as u32))))
        .collect();
    assert!(frames.len() > b.frames as usize / 2, "{gaps:?}");
    (-300..=300)
        .map(|j| {
            let d = f64::from(j) * 0.005;
            let err = frames
                .iter()
                .map(|&f| {
                    let want = value(p.remote_at(b.start_sample + f as u64) + d);
                    (b.data[3 * f + col] - want).abs()
                })
                .fold(0.0f32, f32::max);
            (d, err)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("shifts")
}

/// The source's frame edge a few samples past this rig's block end: the count path holds the
/// block with the frame before it, the servo's kernel reads past the edge into the next. That
/// frame held up on the link beyond the margin leaves the servo short for the block alone,
/// and the column falls back on the ring: the count path's map follows the servo to the
/// nearest sample, so the block lies within half a sample of its true time, whole samples
/// unresampled. The frame came after a block that read it: late, though the count path had
/// all it needed. Held up past the next block's release as well, that block is the count
/// path's too (its ring short of it, a gap), and each frame either block read counts late once.
#[test]
fn a_frame_the_kernel_alone_reads_late_falls_back_on_the_ring_and_counts_late() {
    // This rig's capture of the source's index moved on by `edge` samples: the source's
    // frame edges land 9 and 19 samples past this rig's block ends on the count path's map
    // once engaged (the drift since the anchor takes the rest).
    for (edge, held_s, n) in [
        (20.0, 0.02, 1),
        (30.0, 0.02, 1),
        (20.0, 0.05, 2),
        (30.0, 0.05, 2),
    ] {
        let mut p = Pair::new(7.0);
        p.origin.1 = edge;
        p.track();
        p.engage(100.0);
        p.run(2.0);
        p.take();
        let (inputs, _) = p.report().expect("reported");
        let steady = inputs[0].arrival_margin.expect("margin").0;
        assert_eq!(inputs[0].late_frames, 0);
        // The frames handed on until 320 samples into this rig's next block, the rest held
        // up `held_s` past the margin.
        let until = p.next + ((steady + held_s) * f64::from(RATE)) as u64;
        p.send(p.next + 320);
        while p.next < until {
            p.push_with(BlockFlags::NONE, false);
        }
        p.run(1.0);
        let blocks = p.take();
        let by_count: Vec<usize> = (0..blocks.len())
            .filter(|&j| blocks[j].marks.counted(1))
            .collect();
        assert_eq!(by_count.len(), n, "edge {edge}, {held_s} s: {by_count:?}");
        let last = by_count[0] + n - 1;
        assert_eq!(by_count[n - 1], last, "edge {edge}: one stretch");
        for &j in &by_count {
            assert_eq!(blocks[j].marks.get(1).and_then(|m| m.tracked), None);
        }
        // The first lacks only what the kernel reads past its end: the ring holds it whole.
        assert!(blocks[by_count[0]].marks.gaps(1).is_empty(), "edge {edge}");
        let (d, err) = shift_of(&p, &blocks[by_count[0]], 1);
        // Within half a sample (plus the scan's step) of the true time, as a whole-sample
        // copy: a 200 Hz sine off by 0.01 sample errs by 3e-4.
        assert!(
            d.abs() <= 0.505 && err < 5e-4,
            "edge {edge}: {d} samples, {err}"
        );
        // Back on the servo with the next block, its map unmoved.
        let back = blocks[last + 1].marks.get(1).expect("marked");
        assert!(
            back.switched && back.tracked.is_some() && !back.count_placed,
            "{back:?}"
        );
        assert_eq!(slips(&blocks, 1), 0);
        let (inputs, _) = p.report().expect("reported");
        // Late: the frames the released blocks read that came after. Held up past one
        // release, the next frame only, which the kernel alone read past the block's end.
        // Past two, the second block read a period of this rig further, its kernel's
        // lookahead with it: from the next frame's edge (9 or 19 samples past the first
        // block's end) to 1024 + 28 samples past it, five of the source's 256-sample frames,
        // each counted once. They came at once, before one release: one block marked late.
        let want = if n == 1 { 1 } else { 5 };
        assert_eq!(
            inputs[0].late_frames, want,
            "edge {edge}, {held_s} s: {:?}",
            inputs[0]
        );
        let marked = blocks
            .iter()
            .filter(|b| b.marks.get(1).is_some_and(|m| m.late))
            .count();
        assert_eq!(marked, 1, "edge {edge}, {held_s} s");
        assert_eq!(inputs[0].slips, 0);
        together(&blocks);
    }
}

/// A source's own IO restart longer than the link offset, its index counting on over the
/// loss: the frames after it come as late as the loss on the count path's old map, which is
/// the source's loss, not the link's: none counts late (a late frame reads as a link offset
/// too small), whether the loss is shorter or longer than the dry run that slips the map, and
/// whether the input is on the servo or in a counted stretch.
#[test]
fn a_long_source_restart_is_not_late() {
    for counted_stretch in [true, false] {
        for loss_s in [0.5, 1.5, 3.0] {
            let mut p = Pair::new(7.0);
            p.track();
            p.engage(100.0);
            p.run(3.0);
            p.take();
            let case = format!("{loss_s} s, counted stretch {counted_stretch}");
            if counted_stretch {
                // Stamps stopped and a loss the index counts: the servo cannot take its phase
                // back, so the columns are the count path's when the restart comes.
                let from = p.remote;
                p.unstamped = Some(from..from + 40 * u64::from(RATE));
                p.run(3.0);
                p.gap = Some((p.remote + u64::from(THEIRS) * 4, 2400));
                p.run(5.0);
                let before = p.take();
                assert!(p.joiner.inputs[0].counted, "{case}");
                let tail = &before[before.len() - 100..];
                assert_eq!(counted(tail, 1), tail.len(), "{case}");
            }
            let lost = (loss_s * f64::from(RATE)) as u64;
            p.restart = Some((p.remote + u64::from(THEIRS) * 4, lost));
            p.run(10.0);
            let blocks = p.take();
            for i in &p.joiner.inputs {
                assert_eq!(i.late, 0, "{case}: slot {}", i.slot);
            }
            let late = blocks
                .iter()
                .filter(|b| b.marks.get(1).is_some_and(|m| m.late))
                .count();
            assert_eq!(late, 0, "{case}");
        }
    }
}

/// The link's delay rising for good past the link offset in a counted stretch, no gap on the
/// source: the ring runs
/// dry, the frames that came after their blocks are late, then the map slips onto their
/// arrival. From the slip on the frames come in time for the new map: none is late.
#[test]
fn a_dry_ring_slip_in_a_counted_stretch_ends_the_lateness() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(3.0);
    let from = p.remote;
    // Stamps stopped and a loss the index counts: the servo cannot take its phase back, so
    // the columns are the count path's.
    p.unstamped = Some(from..from + 60 * u64::from(RATE));
    p.run(5.0);
    p.gap = Some((p.remote + u64::from(THEIRS) * 4, 2400));
    p.run(5.0);
    assert!(p.joiner.inputs[0].counted, "a counted stretch");
    p.take();
    p.transit += 0.3 * f64::from(RATE);
    let k = |p: &Pair| p.joiner.inputs.iter().map(|i| i.k).collect::<Vec<_>>();
    let late = |p: &Pair| p.joiner.inputs.iter().map(|i| i.late).sum::<u64>();
    let was = k(&p);
    let until = p.next + 5 * u64::from(RATE);
    while k(&p) == was && p.next < until {
        p.push();
    }
    assert_ne!(k(&p), was, "the ring ran dry and slipped");
    let at_slip = late(&p);
    assert!(at_slip > 0, "the frames that came after their blocks");
    p.run(5.0);
    assert_eq!(late(&p), at_slip, "late after the slip");
    let blocks = p.take();
    assert_eq!(counted(&blocks, 1), blocks.len());
}

/// Stamps stop, then the remote rig loses capture while they are stopped: the servo cannot
/// re-acquire its phase, and the columns come from the count path, as they did before any
/// tracking. Stamps back: on the servo again.
#[test]
fn a_gap_while_stamps_are_stopped_leaves_the_columns_to_the_count_path() {
    for counts_loss in [true, false] {
        gap_while_stamps_are_stopped(counts_loss);
    }
}

fn gap_while_stamps_are_stopped(counts_loss: bool) {
    eprintln!("the index counting the loss: {counts_loss}");
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(3.0);
    p.take();
    let from = p.remote;
    p.unstamped = Some(from..from + 40 * u64::from(RATE));
    p.run(5.0);
    let at = p.remote + u64::from(THEIRS) * 4;
    if counts_loss {
        p.gap = Some((at, 2400));
    } else {
        p.restart = Some((at, 2400));
    }
    p.run(30.0);
    let blocks = p.take();
    together(&blocks);
    let s = servo(&p);
    assert!(s.engaged);
    assert_eq!(s.status.mode, ac2_resampler::servo::Mode::Acquiring);
    for col in [1, 2] {
        // The 2400 lost samples are a gap where the index counts them. Where it counts on
        // over them, the count path, as before any tracking, misses their arrival for its
        // one-second dry run, then slips onto the new capture time.
        let g = gap_s(&blocks, col);
        let most = if counts_loss { 0.06 } else { 1.2 };
        assert!(g <= most, "column {col}: {g} s of gap");
        assert_eq!(slips(&blocks, col), 0, "column {col}");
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
    assert_eq!(slips(&blocks, 1), 0);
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
    // The drift over the counted stretch moved the counted audio only.
    assert_eq!(slips(&blocks, 1), 0);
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

/// A step of system time on either rig, a minute into tracking (the cross-rate windows then
/// count, and hold the step's ramp from its first stamp): detected within a few stamps, the
/// estimate from before it put back (no stamp of it taken for rate, no re-acquire on the
/// windows), the placement unvouched back past the step, the stamps set aside while the
/// stamp lines hold its ramp (the servo coasting, the columns never a gap), then re-acquired
/// in full on clean stamps, the engagement kept.
#[test]
fn slow_a_step_of_system_time_is_set_aside_until_the_lines_are_clean() {
    for (on_a, step_ns) in [(false, 2_000_000), (false, -2_000_000), (true, 2_000_000)] {
        set_aside(on_a, step_ns);
    }
}

/// Steps that move the 40 s window past its bound within one or two stamps (from about
/// 6 ms): still set aside as a step, never a re-acquire on the windows' ramp; either way
/// round, and a second where the audio it needs is still held.
#[test]
fn slow_a_large_step_of_system_time_is_set_aside_not_reacquired() {
    for (on_a, step_ns) in [
        (false, 50_000_000),
        (true, -50_000_000),
        (false, 1_000_000_000),
    ] {
        set_aside(on_a, step_ns);
    }
}

/// A step of 50 ms the other way round: the placement moves into audio still arriving,
/// within what the link offset and the resampler's history hold.
#[test]
fn slow_a_step_into_audio_still_arriving_is_set_aside_then_tracked() {
    for (on_a, step_ns) in [(true, 50_000_000), (false, -50_000_000)] {
        set_aside(on_a, step_ns);
    }
}

fn set_aside(on_a: bool, step_ns: i64) {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(60.0);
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
    // Held for the lines' minute: the servo coasts and places nothing used; the columns
    // are the count path's exact samples, never a gap, never marked tracked.
    p.take();
    p.run(40.0);
    let s = servo(&p);
    assert!(s.stepped, "{case}: {s:?}");
    let blocks = p.take();
    assert_eq!(gap_s(&blocks, 1), 0.0, "{case}");
    assert_eq!(counted(&blocks, 1), blocks.len(), "{case}");
    assert!(
        blocks.iter().all(|b| b
            .marks
            .get(1)
            .is_some_and(|m| m.tracked.is_none() && m.slip == 0)),
        "{case}"
    );
    // The hold over: the servo acquires afresh, *measuring*, not a minute without stamps.
    p.run(25.0);
    let report = p.joiner.rigs[0].track.report(p.joiner.latest);
    let s = report.servo.expect("started");
    assert!(
        !s.stepped && s.since_stamp_s.is_none_or(|t| t < 10.0),
        "{case}: {s:?}"
    );
    assert_eq!(
        crate::remote::tracked::tracked_relation(
            ac2_proto::model::PeerRelation::Agree,
            true,
            Some(&report),
            RIG
        ),
        ac2_proto::model::PeerRelation::Measuring,
        "{case}"
    );
    // The lines are clean a minute after detection: re-acquired on them in full (23 s),
    // rate and phase, the engagement kept; back on the servo with no slip (the input's map
    // never moved).
    p.run(25.0);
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
    assert!(
        blocks
            .iter()
            .all(|b| b.marks.get(1).is_none_or(|m| m.slip == 0)),
        "{case}"
    );
    // The stamps map both rigs' system times: a step that stands moves where the servo
    // places the input by the step, here within the audio held of it: back on the servo,
    // tracked to the end.
    let back = blocks
        .iter()
        .position(|b| b.marks.get(1).is_some_and(|m| m.switched))
        .unwrap_or_else(|| panic!("{case}: not back on the servo"));
    assert!(
        blocks[back..]
            .iter()
            .all(|b| b.marks.get(1).is_some_and(|m| m.tracked.is_some())),
        "{case}"
    );
    let report = p.joiner.rigs[0].track.report(p.joiner.latest);
    assert_eq!(
        crate::remote::tracked::tracked_relation(
            ac2_proto::model::PeerRelation::Agree,
            true,
            Some(&report),
            RIG
        ),
        ac2_proto::model::PeerRelation::Tracked,
        "{case}"
    );
}

/// Starts tracking the rig's stream again once it is a new one with every input on system
/// time, as the control thread does.
pub(super) fn follow(p: &mut Pair, tracked: &mut u32) {
    let stream = p.joiner.rigs[0].track.report(p.joiner.latest).stream;
    // As the control thread: every input the source captures on system time.
    if stream != *tracked
        && p.joiner
            .inputs
            .iter()
            .filter(|i| i.audio != ac2_proto::model::RemoteAudio::NotCaptured)
            .all(|i| i.anchor == Some(ac2_proto::model::Anchor::SystemTime))
    {
        p.joiner.track(RIG, stream);
        *tracked = stream;
    }
}

/// What a step that stands came to.
#[derive(Debug)]
struct Stood {
    reanchors: u32,
    relations: Vec<ac2_proto::model::PeerRelation>,
    anchor: Option<ac2_proto::model::Anchor>,
    gap_s: f64,
    slips: usize,
    tracked_at_end: bool,
    /// Frames counted late, every input.
    late: u64,
}

/// A step of system time that stands, a minute into tracking: the relation each second
/// (changes only), how often the inputs re-anchored, and what the column lost.
fn stands(on_a: bool, step_ns: i64, secs: u32) -> Stood {
    stands_from(Pair::new(7.0), on_a, step_ns, secs, |_| {})
}

/// [`stands`] from pair `p`, `each` run on it every second.
fn stands_from(
    mut p: Pair,
    on_a: bool,
    step_ns: i64,
    secs: u32,
    mut each: impl FnMut(&mut Pair),
) -> Stood {
    let mut tracked = p.track();
    p.engage(100.0);
    p.run(60.0);
    p.take();
    let line = SteppedLine::new(stamp(p.next as f64) + 500_000_000, step_ns);
    if on_a {
        p.a_line = Some(line);
    } else {
        p.b_line = Some(line);
    }
    let first = tracked;
    let mut relations = Vec::new();
    let mut streams = 0;
    let mut blocks = Vec::new();
    for _ in 0..secs {
        each(&mut p);
        p.run(1.0);
        follow(&mut p, &mut tracked);
        let report = p.joiner.rigs[0].track.report(p.joiner.latest);
        streams = report.stream - first;
        let r = crate::remote::tracked::tracked_relation(
            ac2_proto::model::PeerRelation::Agree,
            true,
            Some(&report),
            RIG,
        );
        if relations.last() != Some(&r) {
            relations.push(r);
        }
        blocks.extend(p.take());
    }
    Stood {
        reanchors: streams,
        relations,
        anchor: p.joiner.inputs[0].anchor,
        gap_s: gap_s(&blocks, 1),
        slips: slips(&blocks, 1),
        tracked_at_end: blocks
            .last()
            .and_then(|b| b.marks.get(1))
            .is_some_and(|m| m.tracked.is_some()),
        late: p.joiner.inputs.iter().map(|i| i.late).sum(),
    }
}

/// The relation never reads Tracked again once the step is seen, it passes through
/// `NotPlaced` where the servo placed the input (`placed`), and the inputs re-anchor once, on arrival, saying how far apart the clocks
/// now are (`by`, s: positive, the remote rig's audio placed in the future); the count path
/// kept the column throughout but for the re-anchor's own second.
fn reanchored(st: &Stood, by: f64, placed: bool, case: &str) {
    use ac2_proto::model::{Anchor, ArrivalReason, CantTellReason, PeerRelation};
    assert_eq!(st.reanchors, 1, "{case}: {st:?}");
    assert!(
        !st.relations[1..].contains(&PeerRelation::Tracked),
        "{case}: {st:?}"
    );
    assert_eq!(
        st.relations.contains(&PeerRelation::CantTell {
            reason: CantTellReason::NotPlaced { rig: RIG }
        }),
        placed,
        "{case}: {st:?}"
    );
    let Some(Anchor::Arrival {
        reason: ArrivalReason::ClocksDisagree { by: got },
    }) = st.anchor
    else {
        panic!("{case}: {st:?}");
    };
    // Less the link offset the audio may lie within.
    assert!(
        (got.0 - by).abs() < 0.1 + by.abs() * 1e-9,
        "{case}: {} s against {by} s",
        got.0
    );
    assert!(st.gap_s < 1.2, "{case}: {st:?}");
    assert_eq!(st.slips, 1, "{case}: {st:?}");
    assert!(!st.tracked_at_end, "{case}: {st:?}");
}

/// A step of a second, a minute into tracking, that puts the audio the servo needs a second
/// in the future (this rig's clock forward, or the remote rig's back): set aside, acquired
/// afresh, then placed past every sample that arrived. The inputs re-anchor on their own,
/// once, and now name the clocks a second apart; the column lost only the re-anchor's own
/// second. The other way round, a second into the audio held: tracked again, no re-anchor.
#[test]
fn slow_a_step_of_a_second_that_stands_reanchors_or_tracks_unattended() {
    for (on_a, ns) in [(true, 1_000_000_000i64), (false, -1_000_000_000)] {
        let case = format!("on A: {on_a}, {ns} ns");
        reanchored(&stands(on_a, ns, 150), -0.935, true, &case);
    }
    for (on_a, ns) in [(true, -1_000_000_000i64), (false, 1_000_000_000)] {
        let st = stands(on_a, ns, 120);
        let case = format!("on A: {on_a}, {ns} ns");
        assert_eq!(st.reanchors, 0, "{case}: {st:?}");
        assert_eq!(
            st.relations.last(),
            Some(&ac2_proto::model::PeerRelation::Tracked),
            "{case}: {st:?}"
        );
        assert!(
            st.tracked_at_end && st.gap_s == 0.0 && st.slips == 0,
            "{case}: {st:?}"
        );
    }
}

/// A system clock stepped by a year (a meter without a clock battery, then NTP): the stamps
/// place the remote capture before this rig's stream began (set aside at once), or a year
/// ahead (set aside once its ramp has passed, acquired afresh, placed before the rig's
/// first sample). Either way the inputs re-anchor once, on arrival a year apart, and stay.
#[test]
fn slow_a_step_of_a_year_reanchors_once() {
    const YEAR_NS: i64 = 31_536_000_000_000_000;
    let st = stands(true, YEAR_NS, 120);
    reanchored(&st, -31_535_999.935, false, "A a year forward");
    let st = stands(false, YEAR_NS, 240);
    reanchored(&st, 31_535_999.96, true, "B a year forward");
}

/// B's stamps stepped ten minutes ahead with an hour of its stream in: the servo, acquired
/// afresh, asks for B's samples of ten minutes back, before what its resampler holds (the
/// `Head` pull), so the inputs re-anchor on arrival the step apart.
#[test]
fn slow_a_step_ahead_of_what_arrived_reanchors() {
    let st = stands_from(
        Pair::new(7.0).head_start(3600.0),
        false,
        600_000_000_000,
        300,
        |_| {},
    );
    use ac2_proto::model::{Anchor, ArrivalReason, CantTellReason, PeerRelation};
    assert_eq!((st.reanchors, st.slips), (1, 1), "{st:?}");
    assert!(
        st.relations.contains(&PeerRelation::CantTell {
            reason: CantTellReason::NotPlaced { rig: RIG }
        }),
        "{st:?}"
    );
    let Some(Anchor::Arrival {
        reason: ArrivalReason::ClocksDisagree { by },
    }) = st.anchor
    else {
        panic!("{st:?}");
    };
    assert!((by.0 - 600.0).abs() < 0.1, "{st:?}");
    assert!(st.gap_s < 1.2, "{st:?}");
}

/// A step to the arrival margin's edge (A 70 ms forward, B 70 ms back): the servo places the
/// audio again inside what arrived, never a re-anchor.
#[test]
fn slow_a_step_to_the_margins_edge_is_tracked_without_reanchor() {
    for (on_a, step, case) in [
        (true, 70_000_000, "A +70 ms"),
        (false, -70_000_000, "B -70 ms"),
    ] {
        let st = stands(on_a, step, 150);
        assert_eq!((st.reanchors, st.slips), (0, 0), "{case}: {st:?}");
        assert_eq!(st.gap_s, 0.0, "{case}: {st:?}");
        assert!(st.tracked_at_end, "{case}: {st:?}");
    }
}

/// A step past the arrival margin (A 90 ms forward, B 90 ms back): the servo places part of
/// each block beyond what arrived while the count path holds all of it. The block is the
/// count path's, so the column loses only the re-anchor's own second, and the placement the
/// servo cannot keep whole reads `NotPlaced` until the inputs re-anchor.
#[test]
fn slow_a_step_past_the_margin_loses_no_audio_to_short_pulls() {
    use ac2_proto::model::{CantTellReason, PeerRelation};
    for (on_a, step, case) in [
        (true, 90_000_000, "A +90 ms"),
        (false, -90_000_000, "B -90 ms"),
    ] {
        let st = stands(on_a, step, 150);
        assert_eq!(st.reanchors, 1, "{case}: {st:?}");
        assert!(st.gap_s < 1.2, "{case}: {st:?}");
        let not_placed = PeerRelation::CantTell {
            reason: CantTellReason::NotPlaced { rig: RIG },
        };
        assert!(st.relations.contains(&not_placed), "{case}: {st:?}");
        // The servo's short pulls read audio the count map never said had arrived: none of
        // the frames came late for a released block.
        assert_eq!(st.late, 0, "{case}: {st:?}");
    }
}

/// A step the servo cannot place, with the link stalling half a second every ten: the
/// count path's ring runs dry at each stall, so its placement is no evidence and the inputs
/// never re-anchor while the stalls go on; once they stop, the inputs re-anchor.
#[test]
fn slow_a_link_that_stalls_holds_off_a_reanchor() {
    let stall = |until: u32| {
        let mut n = 0u32;
        move |p: &mut Pair| {
            if n < until && n.is_multiple_of(10) {
                for _ in 0..RATE / 2 / OURS {
                    p.push_with(BlockFlags::NONE, false);
                }
            }
            n += 1;
        }
    };
    let st = stands_from(Pair::new(7.0), false, 5_000_000_000, 150, stall(u32::MAX));
    assert_eq!(st.reanchors, 0, "stalling: {st:?}");
    let st = stands_from(Pair::new(7.0), false, 5_000_000_000, 250, stall(120));
    assert_eq!(st.reanchors, 1, "stalls stopped: {st:?}");
}

/// The link's delay up for good to where the servo's kernel lacks only its lookahead past
/// each block while the count path holds the block whole: B's frame edge in that window,
/// every block of the stretch falls back on the ring, and every one read a frame that came
/// after it. The map follows the servo through the stretch, so each block is late against
/// the servo's read, its margin the servo's (negative), and the last of them still lies
/// within half a sample of its true time. Edge offset `edge` puts the window at the start.
fn a_lasting_delay_in_the_window(ppm: f64, edge: f64, secs: u32) {
    let mut p = Pair::new(ppm);
    p.origin.1 = edge;
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    // 25 ms past the steady arrival margin at this offset of the edge.
    p.transit += 0.0758 * f64::from(RATE);
    let mut blocks = Vec::new();
    let mut margins = Vec::new();
    for _ in 0..secs {
        p.run(1.0);
        let got = p.take();
        if got.iter().any(|b| b.marks.counted(1)) {
            margins.push(p.joiner.inputs[0].margins.back().expect("margin").1);
        }
        blocks.extend(got);
    }
    let by_count: Vec<usize> = (0..blocks.len())
        .filter(|&j| blocks[j].marks.counted(1))
        .collect();
    let (first, last) = (by_count[0], by_count[by_count.len() - 1]);
    assert_eq!(by_count.len(), last - first + 1, "{ppm} ppm: one stretch");
    assert!(by_count.len() > 300, "{ppm} ppm: {} blocks", by_count.len());
    assert!(last + 1 < blocks.len(), "{ppm} ppm: the stretch ended");
    let back = blocks[last + 1].marks.get(1).expect("marked");
    assert!(back.switched && back.tracked.is_some(), "{back:?}");
    // Each block's late frame comes before the next release, and the mark goes on the block
    // released after it came: the stretch's blocks from the second on, and the servo's first.
    for (j, b) in blocks.iter().enumerate().take(last + 2).skip(first) {
        let late = b.marks.get(1).is_some_and(|m| m.late);
        assert_eq!(
            late,
            j > first,
            "{ppm} ppm: block {} of the stretch",
            j - first
        );
    }
    assert_eq!(p.joiner.rigs[0].track.reanchors(), 0, "{ppm} ppm");
    assert!(margins.iter().all(|&m| m < 0.0), "{ppm} ppm: {margins:?}");
    // A whole-sample copy within half a sample of the true time; over the block the clocks
    // apart move the true time by ppm × 1024 samples, which no single shift fits, so the
    // error is the 200 Hz sine's slope over half of that, and the scan's step.
    let (d, err) = shift_of(&p, &blocks[last], 1);
    let slope = std::f64::consts::TAU * 200.0 / f64::from(RATE);
    let most = slope * (0.5 * ppm.abs() * 1e-6 * f64::from(OURS) + 0.01);
    assert!(
        d.abs() <= 0.505 && f64::from(err) < most,
        "{ppm} ppm: {d} samples, {err} (at most {most})"
    );
    assert_eq!(slips(&blocks, 1), 0);
    assert_eq!(p.joiner.inputs[0].slips, 0);
    together(&blocks);
}

#[test]
fn a_lasting_delay_in_the_window_counts_late_throughout() {
    a_lasting_delay_in_the_window(50.0, 112.0, 20);
}

#[test]
fn slow_a_lasting_delay_in_the_window_counts_late_throughout_at_7_ppm() {
    a_lasting_delay_in_the_window(7.0, 40.0, 130);
}
