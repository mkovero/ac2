//! Inputs on arrival for system clocks that disagree go back to system time once the clocks
//! agree, by a step or by a slew (`docs/design/tracked-clocks.md` §4.5).

use super::fallback::{follow, gap_s, slips};
use super::*;
use ac2_proto::model::{Anchor, ArrivalReason, PeerRelation};

const S: u64 = 1_000_000_000;
const YEAR_NS: i64 = 31_536_000_000_000_000;

/// What a run came to.
#[derive(Debug)]
struct Ran {
    /// Input 0's anchor, changes only (none while it re-anchors left out).
    anchors: Vec<Option<Anchor>>,
    /// New streams of the rig: re-anchors.
    streams: u32,
    /// The clocks' disagreement the rig reported, every 30 s, s.
    disagree: Vec<Option<f64>>,
    gap_s: f64,
    slips: usize,
    /// The slips counted on the input over the run: audio lost or doubled.
    counted: u32,
    /// Each slip: the second of the run it came in, its size in samples.
    slipped: Vec<(f64, i64)>,
    tracked_at_end: bool,
    relation: Option<PeerRelation>,
}

/// Runs `p` for `secs`, re-sending `Track` as the control thread does (`tracked`: the stream
/// it was last sent for).
fn ran(p: &mut Pair, tracked: &mut u32, secs: u32) -> Ran {
    let first = p.joiner.rigs[0].track.report(p.joiner.latest).stream;
    let counted = p.joiner.inputs[0].slips;
    let mut anchors = vec![p.joiner.inputs[0].anchor];
    let mut disagree = Vec::new();
    let mut blocks = Vec::new();
    let mut relation = None;
    for n in 0..secs {
        p.run(1.0);
        follow(p, tracked);
        let a = p.joiner.inputs[0].anchor;
        if a.is_some() && anchors.last() != Some(&a) {
            anchors.push(a);
        }
        if n % 30 == 0 {
            disagree.push(p.joiner.rigs[0].disagree);
        }
        let report = p.joiner.rigs[0].track.report(p.joiner.latest);
        relation = report.servo.as_ref().map(|_| {
            crate::remote::tracked::tracked_relation(PeerRelation::Agree, true, Some(&report), RIG)
        });
        blocks.extend(p.take());
    }
    let from = blocks.first().map_or(0, |b: &Block| b.start_sample);
    let slipped = blocks
        .iter()
        .filter_map(|b| {
            let m = b.marks.get(1)?;
            (m.slip != 0).then(|| ((b.start_sample - from) as f64 / f64::from(RATE), m.slip))
        })
        .collect();
    Ran {
        counted: p.joiner.inputs[0].slips - counted,
        anchors,
        slipped,
        streams: p.joiner.rigs[0].track.report(p.joiner.latest).stream - first,
        disagree,
        gap_s: gap_s(&blocks, 1),
        slips: slips(&blocks, 1),
        tracked_at_end: blocks
            .last()
            .and_then(|b| b.marks.get(1))
            .is_some_and(|m| m.tracked.is_some()),
        relation,
    }
}

/// From boot with the remote rig's system clock on `line`: anchored on arrival for clocks
/// that disagree, then run for `secs`.
fn boot(line: SteppedLine, secs: u32) -> Ran {
    let mut p = Pair::new(7.0);
    p.b_line = Some(line);
    let mut tracked = u32::MAX;
    p.run(10.0);
    p.take();
    assert!(
        matches!(
            p.joiner.inputs[0].anchor,
            Some(Anchor::Arrival {
                reason: ArrivalReason::ClocksDisagree { .. }
            })
        ),
        "{:?}",
        p.joiner.inputs[0].anchor
    );
    ran(&mut p, &mut tracked, secs)
}

fn disagreeing(a: &Option<Anchor>) -> bool {
    matches!(
        a,
        Some(Anchor::Arrival {
            reason: ArrivalReason::ClocksDisagree { .. }
        })
    )
}

/// Back on system time, tracked, with one re-anchor from arrival: its one slip (the map moved
/// from arrival to system time, within the link offset) and the servo's hand-over (the map
/// moved by the drift since the anchor, no audio: not counted), and little more than the
/// ring's content lost.
fn agreed(r: &Ran, case: &str) {
    assert_eq!(r.anchors.len(), 2, "{case}: {r:?}");
    assert!(disagreeing(&r.anchors[0]), "{case}: {r:?}");
    assert_eq!(r.anchors[1], Some(Anchor::SystemTime), "{case}: {r:?}");
    assert_eq!(r.streams, 1, "{case}: {r:?}");
    assert_eq!((r.slips, r.counted), (2, 1), "{case}: {r:?}");
    assert!(r.slipped[0].1.abs() < 2400, "{case}: {r:?}");
    assert!(r.slipped[1].1.abs() < 64, "{case}: {r:?}");
    assert!(r.gap_s < 0.25, "{case}: {r:?}");
    assert!(r.tracked_at_end, "{case}: {r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{case}: {r:?}");
    assert_eq!(r.disagree.last(), Some(&None), "{case}: {r:?}");
}

/// A meter without a clock battery boots a year ahead, NTP then steps it right: once the
/// stamp line holds no ramp of the step and the clocks have agreed for the wait, the inputs
/// re-anchor on system time and are tracked.
#[test]
fn slow_a_year_off_at_boot_then_stepped_right_is_tracked_unattended() {
    let r = boot(SteppedLine::new(0, YEAR_NS).then(30 * S, -YEAR_NS), 330);
    agreed(&r, "a year ahead");
    // Said in years' worth of seconds while it lasted, then not at all.
    assert!(
        r.disagree[0].is_some_and(|by| (by - 31_536_000.0).abs() < 1.0),
        "{r:?}"
    );
}

/// Clocks 50 ms apart at boot, one slewing in at 500 ppm (no step ever seen): tracked once
/// they have agreed for the wait.
#[test]
fn slow_clocks_50_ms_apart_slewing_in_are_tracked_unattended() {
    let r = boot(
        SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -50_000_000),
        300,
    );
    agreed(&r, "50 ms slewing in");
}

/// Clocks a second apart, one slewing in at 500 ppm, NTP's most: the disagreement said
/// follows the slew, and once they agree the inputs are tracked.
#[test]
fn slow_clocks_a_second_apart_slewing_in_are_tracked_unattended() {
    let r = boot(
        SteppedLine::new(0, S as i64).slewing(0, 500.0, -(S as i64)),
        2300,
    );
    agreed(&r, "a second slewing in");
    let first = r.disagree[0].expect("disagree");
    let later = r.disagree[30].expect("still disagree");
    assert!(
        (first - later - 900.0 * 500e-6).abs() < 0.01,
        "{first} s, then {later} s"
    );
}

/// A step of a second on this rig that reverses five minutes later: the inputs re-anchor
/// on arrival once the servo cannot place them, and back on system time once the clocks
/// agree again, tracked unattended.
#[test]
fn slow_a_step_of_a_second_that_reverses_is_tracked_again_unattended() {
    let mut p = Pair::new(7.0);
    let mut tracked = p.track();
    p.engage(100.0);
    p.run(60.0);
    p.take();
    let at = stamp(p.next as f64) + S / 2;
    p.a_line = Some(SteppedLine::new(at, S as i64).then(at + 300 * S, -(S as i64)));
    let r = ran(&mut p, &mut tracked, 600);
    assert_eq!(r.anchors.len(), 3, "{r:?}");
    assert!(disagreeing(&r.anchors[1]), "{r:?}");
    assert_eq!(r.anchors[2], Some(Anchor::SystemTime), "{r:?}");
    assert_eq!(r.streams, 2, "{r:?}");
    // Onto arrival, back onto system time, then the hand-over.
    assert_eq!((r.slips, r.counted), (3, 2), "{r:?}");
    assert!(r.slipped[2].1.abs() < 64, "{r:?}");
    assert!(r.gap_s < 1.5, "{r:?}");
    assert!(r.tracked_at_end, "{r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{r:?}");
}
