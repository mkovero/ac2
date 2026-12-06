//! Inputs on arrival for system clocks that disagree go back to system time once the clocks
//! agree, by a step or by a slew (`docs/design/tracked-clocks.md` §4.5).

use super::anchoring::link_ns;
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
    slipped: Vec<Slip>,
    /// The first second of the run, on the slips' clock, the relation read Tracked.
    first_tracked: Option<f64>,
    tracked_at_end: bool,
    relation: Option<PeerRelation>,
    /// Seconds the rig reported its clocks agreeing again while its inputs waited.
    waited: u32,
    /// Seconds input 0 was on arrival for clocks that disagreed while the rig reported no
    /// disagreement at all: a relation that would vouch for it.
    vouched: u32,
    /// Seconds the rig's two inputs, both anchored, were anchored differently.
    mixed: u32,
    /// At the end of each `p.run(1.0)` (47 blocks of 1024, 1.0027 s), the second of the run
    /// on the slips' clock and, samples, how far the stamp lines' fits place the remote
    /// capture from where their clocks put it.
    line_err: Vec<(f64, f64)>,
    /// At the same points, samples: how far the remote rig's system clock is ahead of this
    /// rig's, which the stamps carry.
    ahead: Vec<(f64, f64)>,
    /// The source's sample clock against this rig's, ppm.
    ppm: f64,
}

/// A slip marked on input 0's column.
#[derive(Debug)]
struct Slip {
    /// The second of the run from which the map it set holds audio. A re-anchor's k pairs
    /// the samples of the frame it was taken from, which lands after a gap the restart
    /// leaves (up to a link offset and a period past the marked block): its moment is where
    /// the column's audio resumes. The hand-over's is its block.
    at: f64,
    /// Samples.
    by: i64,
    /// Its block is marked tracked: the servo's hand-over (a re-anchor's never is, its
    /// servo started afresh).
    hand_over: bool,
    /// Blocks marked tracked since the slip before it.
    tracked_before: usize,
}

/// What the fits of both rigs' stamp lines add to where their clocks place the remote
/// capture now, samples.
fn line_err(p: &mut Pair) -> f64 {
    let err = |l: &mut Option<SteppedLine>, at: u64| {
        l.as_mut()
            .map_or(0.0, |l| l.offset_ns(at) - l.ahead_ns(at) as f64)
    };
    let (theirs, ours) = (stamp(p.local(p.remote)), stamp(p.next as f64));
    (err(&mut p.b_line, theirs) - err(&mut p.a_line, ours)) * f64::from(RATE) * 1e-9
}

/// How far the remote rig's system clock is ahead of this rig's now, samples.
fn clocks_ahead(p: &Pair) -> f64 {
    let ahead =
        |l: &Option<SteppedLine>, at: u64| l.as_ref().map_or(0.0, |l| l.ahead_ns(at) as f64);
    let (theirs, ours) = (stamp(p.local(p.remote)), stamp(p.next as f64));
    (ahead(&p.b_line, theirs) - ahead(&p.a_line, ours)) * f64::from(RATE) * 1e-9
}

/// Runs `p` for `secs`, re-sending `Track` as the control thread does (`tracked`: the stream
/// it was last sent for).
fn ran(p: &mut Pair, tracked: &mut u32, secs: u32) -> Ran {
    let first = p.joiner.rigs[0]
        .track
        .report(p.joiner.latest, &p.joiner.rigs[0].windows)
        .stream;
    let counted = p.joiner.inputs[0].slips;
    let mut anchors = vec![p.joiner.inputs[0].anchor];
    let mut disagree = Vec::new();
    let mut blocks = Vec::new();
    let mut relation = None;
    let mut first_tracked = None;
    let (mut waited, mut vouched, mut mixed) = (0, 0, 0);
    let mut errs = Vec::new();
    let mut aheads = Vec::new();
    for n in 0..secs {
        p.run(1.0);
        errs.push((p.next, line_err(p)));
        aheads.push((p.next, clocks_ahead(p)));
        if let [Some(a), Some(b)] = [0, 1].map(|n| p.joiner.inputs[n].anchor)
            && a != b
        {
            mixed += 1;
        }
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
        let report = p.joiner.rigs[0]
            .track
            .report(p.joiner.latest, &p.joiner.rigs[0].windows);
        relation = report.servo.as_ref().map(|_| {
            crate::remote::tracked::tracked_relation(PeerRelation::Agree, true, Some(&report), RIG)
        });
        if relation == Some(PeerRelation::Tracked) {
            first_tracked.get_or_insert(p.next);
        }
        blocks.extend(p.take());
    }
    let from = blocks.first().map_or(0, |b: &Block| b.start_sample);
    let resumes = |n: usize| {
        blocks[n..].iter().find_map(|b| {
            // A block with no mark has no gap: the audio resumed at its start.
            let gaps = b.marks.gaps(1);
            (0..b.frames)
                .find(|f| !gaps.iter().any(|g| g.contains(f)))
                .map(|f| b.start_sample + u64::from(f))
        })
    };
    let tracked = |b: &Block| b.marks.get(1).is_some_and(|m| m.tracked.is_some());
    let mut prev = 0;
    let slipped = blocks
        .iter()
        .enumerate()
        .filter_map(|(n, b)| {
            let m = b.marks.get(1).filter(|m| m.slip != 0)?;
            let at = resumes(n)?;
            let tracked_before = blocks[prev..n].iter().filter(|b| tracked(b)).count();
            prev = n + 1;
            Some(Slip {
                at: (at - from) as f64 / f64::from(RATE),
                by: m.slip,
                hand_over: tracked(b),
                tracked_before,
            })
        })
        .collect();
    Ran {
        counted: p.joiner.inputs[0].slips - counted,
        anchors,
        slipped,
        first_tracked: first_tracked.map(|n| (n - from) as f64 / f64::from(RATE)),
        streams: p.joiner.rigs[0]
            .track
            .report(p.joiner.latest, &p.joiner.rigs[0].windows)
            .stream
            - first,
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
        mixed,
        line_err: on_slips_clock(&errs, from),
        ahead: on_slips_clock(&aheads, from),
        ppm: p.ppm,
    }
}

/// Points taken at this rig's index, on the slips' clock: seconds from `from`.
fn on_slips_clock(v: &[(u64, f64)], from: u64) -> Vec<(f64, f64)> {
    v.iter()
        .map(|&(n, e)| ((n - from) as f64 / f64::from(RATE), e))
        .collect()
}

/// `v` at `t`, linear between its points.
fn interp(v: &[(f64, f64)], t: f64) -> f64 {
    let n = v.partition_point(|&(s, _)| s < t).clamp(1, v.len() - 1);
    let ((s0, e0), (s1, e1)) = (v[n - 1], v[n]);
    e0 + (e1 - e0) * (t - s0) / (s1 - s0)
}

/// The servo's hand-over, slip `h` of the run (the anchor's the one before it): it moves the
/// map from the anchor's k to the servo's placement, no audio. k holds still from the
/// anchor, while what the servo follows moves: the source's drift against this rig (7 ppm:
/// −0.34 samples a second), and the system clocks' offset, which the stamps carry (a slew
/// still under way). The anchor read that offset through the stamp lines' fits, so the
/// fits' error then is in k as well; the servo places by stamps, which carry it no more once
/// the lines' windows hold nothing but a line. So the move is the drift and the offset's
/// change between the two, less the fits' error at the anchor. A sample of slack for the
/// rounding of k at each end.
fn handed_over(r: &Ran, h: usize, case: &str) {
    let (
        at,
        Slip {
            at: t, by: slip, ..
        },
    ) = (r.slipped[h - 1].at, &r.slipped[h]);
    let (t, slip) = (*t, *slip);
    let drift_rate = -r.ppm * 1e-6 * f64::from(RATE);
    let ahead = |t: f64| interp(&r.ahead, t);
    let want = drift_rate * (t - at) + ahead(t) - ahead(at) - interp(&r.line_err, at);
    assert!(
        (slip as f64 - want).abs() <= 1.0,
        "{case}: hand-over {slip}, not within a sample of {want:.1}: {r:?}"
    );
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

pub(super) fn disagreeing(a: &Option<Anchor>) -> bool {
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
    agreed_restarting(r, case, 0);
}

/// [`agreed`], the input restarting `restarts` times between the anchor and the hand-over:
/// each re-anchors it on system time by the rig's standing decision, a slip counted (the
/// audio in the ring is dropped), and the hand-over moves the map from the last.
fn agreed_restarting(r: &Ran, case: &str, restarts: usize) {
    assert_eq!(r.anchors.len(), 2, "{case}: {r:?}");
    assert!(disagreeing(&r.anchors[0]), "{case}: {r:?}");
    assert_eq!(r.anchors[1], Some(Anchor::SystemTime), "{case}: {r:?}");
    assert_eq!(r.streams, 1, "{case}: {r:?}");
    assert_eq!(
        (r.slips, r.counted),
        (2 + restarts, 1 + restarts as u32),
        "{case}: {r:?}"
    );
    // Every slip is the anchor's or a restart's but the last, the hand-over: so there is a
    // hand-over after the last anchor, and it is measured from that anchor.
    let h = 1 + restarts;
    assert_eq!(r.slipped.len(), h + 1, "{case}: {r:?}");
    assert!(
        r.slipped[..h].iter().all(|s| !s.hand_over) && r.slipped[h].hand_over,
        "{case}: {r:?}"
    );
    // Within the link offset, and what the source drifted against the arrival's k while it
    // held: from the run's start, 10 s after the stream's.
    let drifted = r.ppm.abs() * 1e-6 * f64::from(RATE) * (r.slipped[0].at + 10.0);
    assert!(
        (r.slipped[0].by.abs() as f64) < 2400.0 + drifted,
        "{case}: {r:?}"
    );
    handed_over(r, h, case);
    // From the anchor to the hand-over, restarts and all, the inputs are taken by count off
    // a servo still acquiring: no block marked tracked, and the relation never Tracked.
    assert!(
        r.slipped[1..=h].iter().all(|s| s.tracked_before == 0),
        "{case}: {r:?}"
    );
    assert!(
        r.first_tracked.is_some_and(|t| t >= r.slipped[h].at),
        "{case}: {r:?}"
    );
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

/// The source further behind than the link offset, slewing in to inside it, its stream
/// restarting while its inputs are on arrival with the second input's frames lost until the
/// clocks would agree: the restart's decision is the rig's, never a mixed rig, and once the
/// clocks agree for the wait both inputs go back to system time, tracked.
#[test]
fn slow_a_restart_while_the_clocks_disagree_never_mixes_the_rigs_inputs() {
    let link = link_ns();
    let mut p = Pair::new(7.0);
    p.b_line = Some(SteppedLine::new(0, -(link + 30_000_000)).slewing(0, 500.0, 60_000_000));
    p.unstamped = Some(0..u64::from(RATE) / 2);
    let mut tracked = u32::MAX;
    p.run(20.0);
    assert!(
        disagreeing(&p.joiner.inputs[1].anchor),
        "{:?}",
        p.joiner.inputs[1].anchor
    );
    p.incarnation = inc(2);
    p.lose = Some(p.remote..p.remote + 100 * u64::from(RATE));
    let r = ran(&mut p, &mut tracked, 240);
    assert_eq!(r.mixed, 0, "{r:?}");
    assert_eq!(r.vouched, 0, "{r:?}");
    let both: Vec<_> = p.joiner.inputs.iter().map(|i| i.anchor).collect();
    assert_eq!(both, [Some(Anchor::SystemTime); 2], "{r:?}");
    assert!(r.tracked_at_end, "{r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{r:?}");
}

/// The rig's first input not captured on the source: its other input goes back to system
/// time once the clocks agree, read from its own frames, and its stamps feed the windows and
/// the servo, which tracks it.
#[test]
fn slow_clocks_that_agree_again_are_read_without_the_first_channel() {
    let mut p = Pair::new(7.0);
    let mut s = source();
    if let Some(st) = &mut s.stream {
        st.inputs.retain(|i| i.channel != 3);
    }
    p.link.try_send(LinkFrame::Source(s)).expect("queued");
    p.silent = Some(3);
    p.b_line = Some(SteppedLine::new(0, 50_000_000).slewing(0, 500.0, -50_000_000));
    let mut tracked = u32::MAX;
    p.run(10.0);
    assert!(
        disagreeing(&p.joiner.inputs[1].anchor),
        "{:?}",
        p.joiner.inputs[1].anchor
    );
    for _ in 0..240 {
        p.run(1.0);
        follow(&mut p, &mut tracked);
        p.take();
    }
    assert_eq!(p.joiner.inputs[1].anchor, Some(Anchor::SystemTime));
    let report = p.joiner.rigs[0]
        .track
        .report(p.joiner.latest, &p.joiner.rigs[0].windows);
    let relation =
        crate::remote::tracked::tracked_relation(PeerRelation::Agree, true, Some(&report), RIG);
    assert_eq!(relation, PeerRelation::Tracked);
    let (_, rigs) = p.report().expect("reported");
    assert!(rigs[0].long.is_some(), "{:?}", rigs[0].long);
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
    assert_eq!(
        r.slipped.iter().map(|s| s.hand_over).collect::<Vec<_>>(),
        [false, false, true],
        "{r:?}"
    );
    handed_over(&r, 2, "reversing");
    assert!(r.gap_s < 1.5, "{r:?}");
    assert!(r.waited >= 85, "{r:?}");
    assert_eq!(r.vouched, 0, "{r:?}");
    assert!(r.tracked_at_end, "{r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{r:?}");
}

/// Interfaces 100 or 500 ppm apart either way, the source's period 1024 or 4096 frames:
/// both rigs' hand-off phases walk the frames' ages and wrap by a period. A boot a second
/// ahead, stepped right: the inputs go back to system time once the clocks have lain in the
/// band for the wait, and are tracked, the servo's hand-over moving the map by the drift
/// since the anchor (24 samples a second at 500 ppm, so a placement trailing the map by a
/// twentieth of a second would show).
#[test]
fn slow_interfaces_100_to_500_ppm_apart_are_tracked_after_the_wait() {
    // At +500 ppm the frames drift 24 samples a second against the anchor's k, which an
    // anchor near the edge of the ring's headroom (frames' ages anywhere from a period ahead
    // to the link offset behind) uses up within seconds: the input restarts once before the
    // servo takes over.
    let cases = [
        (100.0, 1024, 0),
        (100.0, 4096, 0),
        (500.0, 1024, 1),
        (-500.0, 4096, 0),
    ];
    for (ppm, theirs, restarts) in cases {
        let mut p = Pair::of(ppm, theirs);
        p.b_line = Some(SteppedLine::new(0, S as i64).then(30 * S, -(S as i64)));
        let mut tracked = u32::MAX;
        p.run(10.0);
        p.take();
        let r = ran(&mut p, &mut tracked, 240);
        let case = format!("{ppm} ppm, {theirs} frames");
        agreed_restarting(&r, &case, restarts);
        // The wait, and the seconds the stamp line's ramp after the step swept the least
        // through the span.
        assert!(
            f64::from(r.waited) < super::place::AGREE_S + 30.0,
            "{case}: {r:?}"
        );
    }
}

/// Clocks 50 ms apart at boot, the source's slewing in at 100 ppm to 5 ms ahead: most of
/// each second's frames lie in the band three and a half minutes or more before the slew
/// ends, so the inputs re-anchor with two minutes or so of it to go, and the hand-over
/// carries what it moved meanwhile ([`handed_over`]). With the audio clocks 7 ppm apart the servo
/// acquires the slew as rate and takes over during it (30 s after the anchor); at −100 ppm
/// the slew cancels the audio clocks' drift, which the servo does not engage on, and it
/// takes over once the slew's end leaves the drift (240 s after the anchor). Either way,
/// until the hand-over the inputs are taken by count and nothing reads tracked
/// ([`agreed`]).
#[test]
fn slow_clocks_reanchor_with_a_slew_under_way() {
    for ppm in [7.0, -100.0] {
        let mut p = Pair::new(ppm);
        p.b_line = Some(SteppedLine::new(0, 50_000_000).slewing(0, 100.0, -45_000_000));
        let mut tracked = u32::MAX;
        p.run(10.0);
        p.take();
        let r = ran(&mut p, &mut tracked, 600);
        agreed(&r, &format!("slewing at {ppm} ppm"));
    }
}
