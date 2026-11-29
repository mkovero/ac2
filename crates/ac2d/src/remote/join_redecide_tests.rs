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
    /// Seconds the rig reported its clocks agreeing again while its inputs waited.
    waited: u32,
    /// Seconds input 0 was on arrival for clocks that disagreed while the rig reported no
    /// disagreement at all: a relation that would vouch for it.
    vouched: u32,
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
    let (mut waited, mut vouched) = (0, 0);
    for n in 0..secs {
        p.run(1.0);
        // The report as sent: its rig and inputs of one moment.
        if let Some((inputs, rigs)) = p.report() {
            match rigs[0].disagree {
                Some(crate::remote::Disagree::AgreeAgain) => waited += 1,
                None if disagreeing(&inputs[0].anchor) => vouched += 1,
                _ => {}
            }
        }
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
        waited,
        vouched,
    }
}

/// From boot with the remote rig's system clock on `line`: anchored on arrival for clocks
/// that disagree, then run for `secs`.
fn boot(line: SteppedLine, secs: u32) -> Ran {
    boot_over(line, 0.0, secs)
}

/// [`boot`] over a link of `transit_s`.
fn boot_over(line: SteppedLine, transit_s: f64, secs: u32) -> Ran {
    let mut p = Pair::new(7.0);
    p.b_line = Some(line);
    p.transit = transit_s * f64::from(RATE);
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
    assert!(r.slipped[1].1.abs() < 256, "{case}: {r:?}");
    assert!(r.gap_s < 0.25, "{case}: {r:?}");
    assert!(r.tracked_at_end, "{case}: {r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{case}: {r:?}");
    assert_eq!(r.disagree.last(), Some(&None), "{case}: {r:?}");
    // Through the wait the relation said the inputs wait, never that the clocks agree.
    assert!(r.waited >= 85, "{case}: {r:?}");
    assert_eq!(r.vouched, 0, "{case}: {r:?}");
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

/// Clocks 50 ms apart at boot that settle with the source 6 ms ahead, within the anchor's
/// span (where agreeing clocks sit over a fast link: the freshest frame's age below zero):
/// tracked once they have agreed for the wait.
#[test]
fn slow_clocks_settling_with_the_source_a_little_ahead_are_tracked_unattended() {
    let r = boot(
        SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -44_000_000),
        240,
    );
    agreed(&r, "6 ms ahead");
}

/// The same settling with the source 6 ms behind.
#[test]
fn slow_clocks_settling_with_the_source_a_little_behind_are_tracked_unattended() {
    let r = boot(
        SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -56_000_000),
        240,
    );
    agreed(&r, "6 ms behind");
}

/// The same over a link with 4 ms of transit: the frames' ages carry it.
#[test]
fn slow_clocks_slewing_in_over_a_slow_link_are_tracked_unattended() {
    let r = boot_over(
        SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -44_000_000),
        0.004,
        240,
    );
    agreed(&r, "6 ms ahead over 4 ms of transit");
}

/// The rig's first input never sent (not captured on the source): its other input still
/// goes back to system time once the clocks agree, read from its own frames.
#[test]
fn slow_clocks_that_agree_again_are_read_without_the_first_channel() {
    let mut p = Pair::new(7.0);
    p.silent = Some(3);
    p.b_line = Some(SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -50_000_000));
    p.run(10.0);
    assert!(
        disagreeing(&p.joiner.inputs[1].anchor),
        "{:?}",
        p.joiner.inputs[1].anchor
    );
    p.run(230.0);
    assert_eq!(p.joiner.inputs[1].anchor, Some(Anchor::SystemTime));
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
    assert!(r.slipped[2].1.abs() < 256, "{r:?}");
    assert!(r.gap_s < 1.5, "{r:?}");
    assert!(r.waited >= 85, "{r:?}");
    assert_eq!(r.vouched, 0, "{r:?}");
    assert!(r.tracked_at_end, "{r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{r:?}");
}

mod agreeing {
    use super::super::place::{AGREE_MAX_S, AGREE_S, Agreeing, Read, Span};

    const SPAN: Span = Span {
        rate: 48_000.0,
        link: 4800,
        period: 256,
    };

    /// Frames every period from this rig's index `*at` for `secs`, each `age` samples old:
    /// the seconds they close, and when (s from the start) the inputs re-anchor.
    fn feed(a: &mut Agreeing, at: &mut u64, secs: f64, age: i64) -> (Vec<Read>, Vec<f64>) {
        let (from, until) = (*at, *at + (secs * SPAN.rate) as u64);
        let (mut reads, mut fired) = (Vec::new(), Vec::new());
        while *at < until {
            *at += SPAN.period as u64;
            if let Some(r) = a.read(*at, age, SPAN) {
                let stop = r.reanchor;
                if stop {
                    fired.push((*at - from) as f64 / SPAN.rate);
                }
                reads.push(r);
                if stop {
                    // The inputs re-anchor: the joiner reads afresh.
                    break;
                }
            }
        }
        (reads, fired)
    }

    /// The waits as read, to the second a reading takes.
    fn about(got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        assert!(
            got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1.1),
            "{got:?} against {want:?}"
        );
    }

    /// Clocks that agree, the source a little ahead (inside the guard) or behind: once the
    /// wait has passed the inputs re-anchor; the disagreement read is none throughout.
    #[test]
    fn clocks_inside_the_band_reanchor_after_the_wait_either_side() {
        for age in [-200, 0, 2000, 4800 - 256] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            let (reads, fired) = feed(&mut a, &mut at, 100.0, age);
            assert_eq!(fired.len(), 1, "age {age}: {fired:?}");
            assert!((fired[0] - AGREE_S).abs() < 1.1, "age {age}: {fired:?}");
            assert!(reads.iter().all(|r| r.by.is_none()), "age {age}");
        }
    }

    /// At the anchor's edges, inside its span but not one guard or hand-off in: no re-anchor,
    /// and nothing said to disagree; beyond them, the amount.
    #[test]
    fn clocks_at_or_past_the_spans_edge_never_reanchor() {
        for (age, by) in [
            (-240, None),
            (4800 - 255, None),
            (4800, None),
            (-256 - 48, Some(48.0 / 48_000.0)),
            (4800 + 480, Some(-0.01)),
        ] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            let (reads, fired) = feed(&mut a, &mut at, 200.0, age);
            assert!(fired.is_empty(), "age {age}: {fired:?}");
            assert_eq!(reads.last().map(|r| r.by), Some(by), "age {age}");
        }
    }

    /// Each re-anchor that finds the clocks disagreeing doubles the wait, to an hour.
    #[test]
    fn a_reanchor_that_finds_them_disagreeing_doubles_the_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut waits = Vec::new();
        for _ in 0..8 {
            let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
            waits.push(fired[0]);
            a.anchored(true, at);
        }
        about(
            &waits,
            &[90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0, 3600.0],
        );
    }

    /// Clocks that go away and come back within ten minutes of the inputs going back to
    /// system time: each time the wait doubles, so they cost at most a re-anchor an hour;
    /// ten minutes on system time first, and the wait starts over.
    #[test]
    fn clocks_that_keep_coming_back_wait_longer_each_time() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
            waits.push(fired[0]);
            a.anchored(false, at);
            a.drop_run();
            at += 300 * 48_000;
        }
        about(&waits, &[90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0]);
        a.drop_run();
        at += 600 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S, 0);
        about(&fired[..1], &[AGREE_S]);
    }

    /// A stall in the rig's frames is not time in the band: the run starts over after it.
    #[test]
    fn a_stall_is_not_counted_into_the_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let (_, fired) = feed(&mut a, &mut at, 60.0, 0);
        assert!(fired.is_empty());
        at += 120 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 100.0, 0);
        assert_eq!(fired.len(), 1);
        assert!(fired[0] > AGREE_S - 1.1, "{fired:?}");
    }
}
