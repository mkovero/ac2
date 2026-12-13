//! The link offset widens itself when frames come late, and only then.

use super::*;

/// How far before its own block's capture a remote frame arrives in these tests, frames: in
/// time on the default offset (which holds 6 blocks, 384 frames, as its 326 rounds up to
/// this rig's hand-offs, read at the hand-off after the frame came) with 113 to spare; two
/// more blocks of transit make it 15 late.
const BEHIND: u64 = 271;
/// The lateness of a frame two blocks later than [`BEHIND`]: 0.3 ms.
const LATE: u64 = BEHIND + 2 * BLOCK as u64 - 384;
/// Where the local blocks start: far enough on that the first frames were captured.
const START: u64 = 1000 * BLOCK as u64;

fn at_s(j: u64) -> Duration {
    Duration::from_secs_f64((j * u64::from(BLOCK)) as f64 / f64::from(RATE))
}

/// A rig on system time whose frames come `BEHIND` after capture for `before` blocks, then
/// none for `held` blocks; then, `burst`, what was held comes at once and the frames after
/// it as before, else every frame comes `held` blocks later than before. The joined blocks.
fn transit(r: &mut Rig, before: u64, held: u64, after: u64, burst: bool) -> Vec<Block> {
    let t0 = Instant::now();
    let mut out = Vec::new();
    let block = u64::from(BLOCK);
    r.next = START;
    for j in 0..before + held + after {
        let at = r.next - BEHIND;
        if at < START {
            // Captured before this rig's first block: never wanted.
        } else if j < before {
            r.send(at, RATE);
        } else if j >= before + held && burst {
            let from = if j == before + held { held } else { 0 };
            for b in (0..=from).rev() {
                r.send(at - b * block, RATE);
            }
        } else if j >= before + held {
            r.send(at - held * block, RATE);
        }
        out.extend(r.push(t0 + at_s(j)));
    }
    r.push(t0 + at_s(before + held + after) + Duration::from_secs(2));
    out
}

fn slips(out: &[Block]) -> usize {
    out.iter()
        .filter_map(|b| b.marks.get(1))
        .filter(|m| m.slip != 0)
        .count()
}

/// Frames that came 0.3 ms late on the default offset: the first is late (its audio was
/// released without it); the offset then holds that lateness and one of this rig's
/// periods more, and from there every frame is in time, on the local sample it was
/// captured with. No k moved, so nothing is marked as a move.
#[test]
fn frames_a_little_late_widen_the_link_offset_and_land_in_time() {
    let mut r = Rig::new(true);
    let out = transit(&mut r, 40, 2, 200, false);
    assert_eq!(LATE, 15);
    assert_eq!(r.joiner.link, LINK + LATE + u64::from(BLOCK));
    let (inputs, _) = r.last_report().expect("reported");
    assert_eq!(inputs[0].anchor, Some(Anchor::SystemTime));
    assert_eq!(inputs[0].late_frames, 1);
    assert_eq!(inputs[0].slips, 0);
    assert_eq!(slips(&out), 0);
    // The late frame's head is the one gap; every block after it is whole, at its index.
    let gapped: Vec<u64> = out
        .iter()
        .filter(|b| !b.marks.gaps(1).is_empty())
        .map(|b| b.start_sample)
        .collect();
    let first_heard = START + u64::from(BLOCK);
    assert_eq!(
        gapped.iter().filter(|&&s| s >= first_heard).count(),
        1,
        "{gapped:?}"
    );
    let last_gap = *gapped.last().expect("the late frame's gap");
    // The next block released says a frame came late; it and every one after it is whole.
    let marked: Vec<u64> = out
        .iter()
        .filter(|b| b.marks.get(1).is_some_and(|m| m.late && m.gaps.is_empty()))
        .map(|b| b.start_sample)
        .collect();
    assert_eq!(marked, vec![last_gap + u64::from(BLOCK)]);
    let (after, rest): (Vec<Block>, Vec<Block>) =
        out.into_iter().partition(|b| b.start_sample > marked[0]);
    assert!(after.len() > 150, "{}", after.len());
    assert_joined(&after);
    let before: Vec<Block> = rest
        .into_iter()
        .filter(|b| (first_heard..last_gap).contains(&b.start_sample))
        .collect();
    assert_joined(&before);
}

/// One burst 20 ms late (the link stalled, then handed on what it held): the offset widens
/// to cover it, and the steady frames after it are in time again.
#[test]
fn a_twenty_millisecond_outlier_widens_it_to_cover_that() {
    let mut r = Rig::new(true);
    let held = 17;
    let out = transit(&mut r, 40, held, 200, true);
    let late = LATE + (held - 2) * u64::from(BLOCK);
    assert!(
        (late as f64 / f64::from(RATE) - 0.0203).abs() < 0.0001,
        "{late}"
    );
    assert_eq!(r.joiner.link, LINK + late + u64::from(BLOCK));
    let (inputs, _) = r.last_report().expect("reported");
    assert_eq!(inputs[0].slips, 0);
    assert!(inputs[0].late_frames >= 1);
    assert_eq!(slips(&out), 0);
    let tail = out.len() - 100;
    assert_joined(&out[tail..]);
}

/// A lateness the longest offset could hold widens it no further than that; one it could
/// not hold leaves it as it was, for the dry ring's slip.
#[test]
fn it_never_widens_past_the_longest_offset() {
    let max = (crate::remote::MAX_LINK_OFFSET_S * f64::from(RATE)).round() as u64;
    let block = u64::from(BLOCK);
    // 326 + 15 + 369·64 = 23957: held, but the period on top would pass the longest.
    let mut r = Rig::new(true);
    transit(&mut r, 40, 371, 20, false);
    assert_eq!(r.joiner.link, max);
    assert!(LINK + LATE + 369 * block <= max);
    assert!(LINK + LATE + 370 * block > max);
    let mut r = Rig::new(true);
    transit(&mut r, 40, 380, 20, false);
    assert_eq!(r.joiner.link, LINK);
}

/// An offset the operator set above what the frames need stays as set: frames in time on
/// it widen nothing.
#[test]
fn an_offset_set_larger_is_kept_while_frames_are_in_time() {
    let mut r = Rig::new(true);
    r.joiner.set_offset = Some(0.05);
    r.joiner.link = r.joiner.link_frames();
    r.joiner.released_link = r.joiner.link;
    transit(&mut r, 40, 2, 200, false);
    assert_eq!(r.joiner.link, 2400);
    let (inputs, _) = r.last_report().expect("reported");
    assert_eq!(inputs[0].late_frames, 0);
}

/// Frames that never came are gaps, not late: a longer wait would not have brought them.
#[test]
fn lost_frames_widen_nothing() {
    let mut r = Rig::new(true);
    let t0 = Instant::now();
    let mut out = Vec::new();
    r.next = START;
    for j in 0..200 {
        let at = r.next - BEHIND;
        if at >= START && !(60..70).contains(&j) {
            r.send(at, RATE);
        }
        out.extend(r.push(t0 + at_s(j)));
    }
    r.push(t0 + Duration::from_secs(10));
    assert_eq!(r.joiner.link, LINK);
    assert!(out.iter().any(|b| !b.marks.gaps(1).is_empty()));
    let (inputs, _) = r.last_report().expect("reported");
    assert_eq!(inputs[0].late_frames, 0);
}
