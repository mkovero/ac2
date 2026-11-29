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
    /// Seconds the rig's two inputs, both anchored, were anchored differently.
    mixed: u32,
    /// At the end of each second, samples: how far the stamp lines' fits place the remote
    /// capture from where their clocks put it.
    line_err: Vec<f64>,
    /// The source's sample clock against this rig's, ppm.
    ppm: f64,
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

/// Runs `p` for `secs`, re-sending `Track` as the control thread does (`tracked`: the stream
/// it was last sent for).
fn ran(p: &mut Pair, tracked: &mut u32, secs: u32) -> Ran {
    let first = p.joiner.rigs[0].track.report(p.joiner.latest).stream;
    let counted = p.joiner.inputs[0].slips;
    let mut anchors = vec![p.joiner.inputs[0].anchor];
    let mut disagree = Vec::new();
    let mut blocks = Vec::new();
    let mut relation = None;
    let (mut waited, mut vouched, mut mixed) = (0, 0, 0);
    let mut errs = Vec::new();
    for n in 0..secs {
        p.run(1.0);
        errs.push(line_err(p));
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
        mixed,
        line_err: errs,
        ppm: p.ppm,
    }
}

/// The servo's hand-over, slip `h` of the run (the anchor's the one before it): it moves the
/// map from the anchor's k to the servo's placement, no audio. k holds still while the servo
/// follows the source's drift against this rig, so the move is that drift since the anchor
/// (7 ppm: −0.34 samples a second), plus whatever the stamp lines' fits were off by at the
/// anchor, which the servo, once their windows hold nothing but a line, does not repeat. The
/// wait counts from the clocks standing still, so the fits' error is that of the line's
/// minute alone, here none: the errors at the ends of the second the anchor came in bound
/// it. Three samples of slack for the servo's fit residual and the rounding of k.
fn handed_over(r: &Ran, h: usize, case: &str) {
    let ((at, _), (t, slip)) = (r.slipped[h - 1], r.slipped[h]);
    let drift = -r.ppm * 1e-6 * f64::from(RATE) * (t - at);
    let n = (at as usize).min(r.line_err.len() - 2);
    let (e0, e1) = (r.line_err[n.saturating_sub(1)], r.line_err[n]);
    assert!(
        e0.abs().max(e1.abs()) < 1.0,
        "{case}: anchored on a settling line: {r:?}"
    );
    let (lo, hi) = (-e0.max(e1) + drift - 3.0, -e0.min(e1) + drift + 3.0);
    assert!(
        (lo..=hi).contains(&(slip as f64)),
        "{case}: hand-over {slip} outside {lo:.1}..={hi:.1}: {r:?}"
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
    handed_over(r, 1, case);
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
    let report = p.joiner.rigs[0].track.report(p.joiner.latest);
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
    handed_over(&r, 2, "reversing");
    assert!(r.gap_s < 1.5, "{r:?}");
    assert!(r.waited >= 85, "{r:?}");
    assert_eq!(r.vouched, 0, "{r:?}");
    assert!(r.tracked_at_end, "{r:?}");
    assert_eq!(r.relation, Some(PeerRelation::Tracked), "{r:?}");
}

/// Interfaces 100 ppm apart at 1024 and 4096 frames both sides, a boot a second ahead
/// stepped right:
/// the frames' ages are read when the link reads them, so the walk of the two rigs' block
/// edges is not in them, and the inputs go back to system time after the plain wait and are
/// tracked.
#[test]
fn slow_interfaces_100_ppm_apart_are_tracked_after_the_plain_wait() {
    {
        let period = 1024;
        let mut p = Pair::of(100.0, period, period);
        p.b_line = Some(SteppedLine::new(0, S as i64).then(30 * S, -(S as i64)));
        let mut tracked = u32::MAX;
        p.run(10.0);
        p.take();
        let r = ran(&mut p, &mut tracked, 300);
        agreed(&r, &format!("100 ppm apart at {period}"));
        // The source's stamp line's minute after its step, then the still minute and a half.
        assert!(r.waited <= 160, "{period}: {r:?}");
    }
}

/// Frames a second late on the link for the first 5 s, read as clocks apart by that: the
/// inputs anchor on arrival, and the pair runs on. `late`: once, 40 s into the wait, this
/// rig's block is handed off that late, with what arrived meanwhile.
fn late_link_then_agreeing(ppm: f64, period: u32, late: u64) -> Pair {
    let mut p = Pair::of(ppm, period, period);
    p.transit = f64::from(RATE);
    p.run(4.0);
    let first = p.joiner.inputs[0].anchor;
    assert!(disagreeing(&first), "{period} {ppm}: {first:?}");
    p.run(1.0);
    p.transit = 0.0;
    p.late = Some((p.next + 40 * u64::from(RATE), late));
    p
}

/// When the inputs went back to system time, s of this rig's samples; none in `limit` s.
fn reanchored(p: &mut Pair, limit: f64) -> Option<f64> {
    let until = p.next as f64 / f64::from(RATE) + limit;
    while (p.next as f64 / f64::from(RATE)) < until {
        p.run(0.1);
        if p.joiner.inputs[0].anchor == Some(Anchor::SystemTime) {
            return Some(p.next as f64 / f64::from(RATE));
        }
    }
    None
}

/// The plain wait from the link's recovery at 5 s, to the second a reading takes and the
/// 0.1 s [`reanchored`] looks at.
fn after_the_plain_wait(at: Option<f64>, what: &str) {
    let at = at.unwrap_or_else(|| panic!("{what}: never re-anchored"));
    let want = 5.0 + super::place::AGREE_S;
    assert!((at - want).abs() < 1.5, "{what}: {at} against {want}");
}

/// Audio clocks 1000 ppm apart (the two rigs' block edges walk past each other 48 samples
/// a second) at periods of 1024 and 4096 frames both sides: the inputs go back to system
/// time the plain wait after the link recovers.
#[test]
fn audio_clocks_far_apart_reanchor_after_the_plain_wait() {
    for period in [1024, 4096] {
        let mut p = late_link_then_agreeing(1000.0, period, 0);
        after_the_plain_wait(reanchored(&mut p, 110.0), &format!("1000 ppm at {period}"));
    }
}

/// As [`audio_clocks_far_apart_reanchor_after_the_plain_wait`], 100 ppm apart.
#[test]
fn slow_audio_clocks_100_ppm_apart_reanchor_after_the_plain_wait() {
    for period in [1024, 4096] {
        let mut p = late_link_then_agreeing(100.0, period, 0);
        after_the_plain_wait(reanchored(&mut p, 110.0), &format!("100 ppm at {period}"));
    }
}

/// This rig's hand-off once nearly a period late, frames arriving meanwhile in the batch:
/// their ages are read when the link read them, so the late hand-off moves none of them
/// and the wait runs on undisturbed.
#[test]
fn a_late_hand_off_does_not_start_the_wait_over() {
    for ppm in [5.0, 1000.0] {
        let mut p = late_link_then_agreeing(ppm, 1024, 1024 - 8);
        after_the_plain_wait(reanchored(&mut p, 110.0), &format!("{ppm} ppm"));
        assert!(p.late.is_none(), "{ppm} ppm: the late hand-off never came");
    }
}

/// The link offset of [`Pair`], ns.
fn link_ns() -> i64 {
    let mut p = Pair::new(7.0);
    p.run(1.0);
    (p.joiner.link as f64 * 1e9 / f64::from(RATE)) as i64
}

/// The source 20 ms further behind than the anchor's upper edge (the link offset less this
/// rig's period), slewing in 4 s to 20 ms inside it, its second input's frames lost for the
/// first 8 s: the first input anchors while the clocks disagree, the second once they
/// would agree.
fn straddling() -> Pair {
    let upper = link_ns() - i64::from(OURS) * 1_000_000_000 / i64::from(RATE);
    let mut p = Pair::new(7.0);
    p.b_line = Some(SteppedLine::new(0, -(upper + 20_000_000)).slewing(0, 10_000.0, 40_000_000));
    p.lose = Some(0..8 * u64::from(RATE));
    // Not a system time before the epoch: the first frames carry none.
    p.unstamped = Some(0..u64::from(RATE) / 2);
    p
}

/// A rig's clocks agree or they do not, for all its inputs: inputs that start on either
/// side of the anchor's upper edge anchor alike, and while one is on arrival the rig says
/// so.
#[test]
fn inputs_whose_ages_straddle_the_anchors_edge_anchor_alike() {
    let mut p = straddling();
    for n in 0..12 {
        p.run(1.0);
        let a: Vec<_> = p.joiner.inputs.iter().map(|i| i.anchor).collect();
        if n >= 9 {
            assert!(disagreeing(&a[0]), "{n} s: {a:?}");
            assert_eq!(a[0], a[1], "{n} s");
        }
        if let Some((inputs, rigs)) = p.report() {
            let on_arrival = inputs.iter().any(|i| disagreeing(&i.anchor));
            assert!(!on_arrival || rigs[0].disagree.is_some(), "{n} s: {a:?}");
        }
    }
}

/// An input that anchors on arrival for want of a stamp map compared no clocks: the rig
/// still reads how far apart its sibling found them, not that they agree again.
#[test]
fn an_input_without_a_map_leaves_the_rigs_disagreement() {
    let mut p = Pair::new(7.0);
    p.b_line = Some(SteppedLine::new(0, 200_000_000));
    p.lose = Some(0..7 * u64::from(RATE) / 2);
    p.unstamped = Some(3 * u64::from(RATE)..30 * u64::from(RATE));
    p.run(15.0);
    let a: Vec<_> = p.joiner.inputs.iter().map(|i| i.anchor).collect();
    assert!(disagreeing(&a[0]), "{a:?}");
    assert!(
        matches!(
            a[1],
            Some(Anchor::Arrival {
                reason: ArrivalReason::NoStampMap
            })
        ),
        "{a:?}"
    );
    let (_, rigs) = p.report().expect("reported");
    let Some(crate::remote::Disagree::By(by)) = rigs[0].disagree else {
        panic!("{:?}", rigs[0].disagree);
    };
    assert!(by.abs() > 0.1, "{by}");
}

/// Inputs restarted by the rig's last stream and never anchored since: the source's next
/// stream is still a new stream of the rig, its tracking dropped.
#[test]
fn a_new_stream_is_bumped_though_its_inputs_were_rejoining() {
    let mut p = Pair::new(7.0);
    p.run(3.0);
    let first = p.joiner.rigs[0].track.report(p.joiner.latest).stream;
    for i in &mut p.joiner.inputs {
        i.rejoin = Some(inc(1));
    }
    p.incarnation = inc(2);
    p.run(3.0);
    assert_eq!(
        p.joiner.rigs[0].track.report(p.joiner.latest).stream,
        first + 1
    );
}

/// A second input that takes the rig's standing decision later (the clocks back in the band
/// by then): the rig's reading stays that, not the decision's old amount.
#[test]
fn an_input_taking_a_standing_decision_keeps_the_rigs_reading() {
    let mut p = straddling();
    p.run(7.5);
    assert_eq!(p.joiner.rigs[0].disagree, None);
    for _ in 0..1000 {
        if p.joiner.inputs[1].anchor.is_some() {
            break;
        }
        p.run(0.01);
    }
    assert!(disagreeing(&p.joiner.inputs[1].anchor));
    assert_eq!(p.joiner.rigs[0].disagree, None);
}

/// The joiner itself says the clocks agree again while its inputs wait on arrival.
#[test]
fn the_joiner_reports_clocks_that_agree_again() {
    let mut p = straddling();
    p.run(12.0);
    assert!(disagreeing(&p.joiner.inputs[0].anchor));
    let (_, rigs) = p.report().expect("reported");
    assert_eq!(rigs[0].disagree, Some(crate::remote::Disagree::AgreeAgain));
}

/// The rig's anchor decision across the source's streams, on [`super::super::anchor`] alone.
mod deciding {
    use super::super::super::anchor::{Decided, Deciding, Frame, anchor};
    use super::*;

    const LINK: u64 = 3206;

    /// A frame of stream `epoch` at `secs` whose end is `age` samples old by system time.
    fn frame(epoch: u32, secs: f64, age: i64, t0: Instant) -> Frame {
        Frame {
            stream: inc(epoch),
            capture_stamped: true,
            local: Some(0.0),
            received: Some((256 + age) as f64),
            synced: true,
            start: 0,
            end: 256,
            // This rig's block takes it a while after the link read it.
            latest: (256 + age + 100) as u64,
            link: LINK,
            period: 256,
            rate: 48_000.0,
            now: t0 + Duration::from_secs_f64(secs),
        }
    }

    /// A wait for fresher frames begun in one stream and left: the next stream's frames,
    /// beyond the link offset only by queueing, wait their own second before the clocks are
    /// taken to disagree.
    #[test]
    fn a_wait_left_in_one_stream_is_not_the_next_ones() {
        let mut p = Pair::new(7.0);
        let t0 = Instant::now();
        let mut d = Deciding::default();
        let i = &mut p.joiner.inputs[0];
        assert_eq!(
            anchor(&mut d, i, &frame(1, 0.0, LINK as i64 + 500, t0)),
            None
        );
        i.restart();
        assert_eq!(
            anchor(&mut d, i, &frame(2, 3600.0, LINK as i64 + 500, t0)),
            None
        );
        let a = anchor(&mut d, i, &frame(2, 3600.2, 1000, t0)).expect("anchored");
        assert_eq!(a.anchor, Anchor::SystemTime);
    }

    /// An input restarted by its rig's bump in the source's last stream that never
    /// anchored in it: on a new stream of the source it decides afresh, never on a decision
    /// of the last stream nor one another input of the new stream made.
    #[test]
    fn a_rejoining_input_on_a_new_stream_decides_afresh() {
        for decided_in in [1, 2] {
            let mut p = Pair::new(7.0);
            let t0 = Instant::now();
            let mut d = Deciding::default();
            let i = &mut p.joiner.inputs[0];
            let behind = LINK as i64 + 500;
            assert_eq!(anchor(&mut d, i, &frame(decided_in, 0.0, behind, t0)), None);
            let a = anchor(&mut d, i, &frame(decided_in, 1.1, behind, t0)).expect("anchored");
            assert!(disagreeing(&Some(a.anchor)), "{a:?}");
            assert!(matches!(d.decided, Some(Decided::Disagree(_))));
            let i = &mut p.joiner.inputs[1];
            i.rejoin = Some(inc(1));
            let a = anchor(&mut d, i, &frame(2, 5.0, 1000, t0)).expect("anchored");
            assert_eq!(
                (a.anchor, a.standing),
                (Anchor::SystemTime, false),
                "{decided_in}"
            );
        }
    }
}

mod agreeing {
    use super::super::place::{AGREE_MAX_S, AGREE_S, Agreeing, Read, Span};
    use ac2_proto::model::{Anchor, ArrivalReason};
    use ac2_proto::units::Seconds;

    const DISAGREE: Anchor = Anchor::Arrival {
        reason: ArrivalReason::ClocksDisagree { by: Seconds(0.1) },
    };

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

    /// The anchor's span at [`SPAN`]: `[−period, link − period]`.
    const UPPER: i64 = 4800 - 256;
    /// [`AGREE_GUARD_S`] at 48 kHz.
    const GUARD: i64 = 48;

    /// Clocks that agree, the source a little ahead or standing far behind (each a guard in
    /// from the span's edge): once the wait has passed the inputs re-anchor; the
    /// disagreement read is none throughout.
    #[test]
    fn clocks_inside_the_band_reanchor_after_the_wait_either_side() {
        for age in [-256 + GUARD, 0, 2000, UPPER - 256, UPPER - GUARD] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            let (reads, fired) = feed(&mut a, &mut at, 100.0, age);
            assert_eq!(fired.len(), 1, "age {age}: {fired:?}");
            assert!((fired[0] - AGREE_S).abs() < 1.1, "age {age}: {fired:?}");
            assert!(reads.iter().all(|r| r.by.is_none()), "age {age}");
        }
    }

    /// At the anchor's edges, inside its span but not one guard in: no re-anchor, and nothing
    /// said to disagree; beyond them, the amount.
    #[test]
    fn clocks_at_or_past_the_spans_edge_never_reanchor() {
        for (age, by) in [
            (-256 + GUARD - 1, None),
            (UPPER - GUARD + 1, None),
            (UPPER, None),
            (-256 - 48, Some(48.0 / 48_000.0)),
            (UPPER + 480, Some(-0.01)),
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
            a.anchored(&DISAGREE, at);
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
            a.anchored(&Anchor::SystemTime, at);
            a.drop_run();
            at += 300 * 48_000;
        }
        about(&waits, &[90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0]);
        a.drop_run();
        at += 600 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S, 0);
        about(&fired[..1], &[AGREE_S]);
    }

    /// Clocks slewing within the band (500 ppm, 24 samples a second): the wait counts only
    /// once they stand still, so the stamp line's minute at the anchor holds no slew.
    #[test]
    fn clocks_slewing_inside_the_band_wait_until_they_stand_still() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let from = at;
        let mut fired = None;
        let mut age = 0;
        while fired.is_none() && at < from + 400 * 48_000 {
            at += SPAN.period as u64;
            let t = (at - from) as f64 / SPAN.rate;
            // 4000 samples in 166 s, then still.
            age = (t.min(166.0) * 24.0) as i64;
            if a.read(at, age, SPAN).is_some_and(|r| r.reanchor) {
                fired = Some(t);
            }
        }
        assert_eq!(age, 3984);
        let fired = fired.expect("re-anchored");
        // The run starts within 5 ms (240 samples, 10 s) of where the clocks stop.
        assert!(
            (156.0 + AGREE_S..=166.0 + AGREE_S + 1.1).contains(&fired),
            "{fired}"
        );
    }

    /// A re-anchor that lands on arrival for want of a synced clock compared nothing: the
    /// wait neither doubles nor counts as the inputs back on system time.
    #[test]
    fn a_reanchor_onto_an_unsynced_clock_leaves_the_wait_alone() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        feed(&mut a, &mut at, 100.0, 0);
        let unsynced = Anchor::Arrival {
            reason: ArrivalReason::SystemClock,
        };
        a.anchored(&unsynced, at);
        a.drop_run();
        at += 300 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 100.0, 0);
        about(&fired, &[AGREE_S]);
    }

    /// Ages walking 0.96 samples a second, under the still rule's limit, and jumping back
    /// 1024 now and then: with the wait backed off to 720 s or the hour the inputs still
    /// re-anchor once it has passed, as stillness is asked of its last 90 s alone.
    #[test]
    fn a_slow_walk_does_not_hold_off_a_long_wait() {
        for (doublings, wait) in [(3, 720.0), (6, AGREE_MAX_S)] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            for _ in 0..doublings {
                feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
                a.anchored(&DISAGREE, at);
            }
            let from = at;
            let mut fired = None;
            while fired.is_none() && at < from + (wait as u64 + 200) * 48_000 {
                at += SPAN.period as u64;
                let t = (at - from) as f64 / SPAN.rate;
                let age = 1000 + (t * 20e-6 * SPAN.rate) as i64 % 1024;
                if a.read(at, age, SPAN).is_some_and(|r| r.reanchor) {
                    fired = Some(t);
                }
            }
            about(&[fired.expect("re-anchored")], &[wait]);
        }
    }

    /// Frames every period of `span` from `*at`, each age `age(t)` at `t` seconds in, until
    /// a re-anchor or `secs`: when it came.
    fn walk(
        a: &mut Agreeing,
        at: &mut u64,
        span: Span,
        secs: f64,
        age: impl Fn(f64) -> i64,
    ) -> Option<f64> {
        let from = *at;
        while ((*at - from) as f64) < secs * span.rate {
            *at += span.period as u64;
            let t = (*at - from) as f64 / span.rate;
            if a.read(*at, age(t), span).is_some_and(|r| r.reanchor) {
                return Some(t);
            }
        }
        None
    }

    /// Ages out of the band from 60 s into the wait for longer than a second's reading hold
    /// the re-anchor back: the wait starts over from the next second in it.
    #[test]
    fn a_second_out_of_the_band_starts_the_wait_over() {
        for out in [UPPER + 480, UPPER - GUARD + 1, -256 + GUARD - 1, -256 - 48] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            let fired = walk(&mut a, &mut at, SPAN, 400.0, |t| {
                if (60.0..62.0).contains(&t) { out } else { 0 }
            });
            // The wait from the second the out ages end in, to the second a reading takes.
            about(&[fired.expect("re-anchored")], &[62.0 + AGREE_S + 0.5]);
        }
    }

    /// A slow walk whose jump back falls inside the last 90 s only delays the re-anchor
    /// until 90 s of seconds past it lie still.
    #[test]
    fn a_jump_inside_the_still_window_only_delays() {
        let span = Span {
            rate: 48_000.0,
            link: 2 * 1024 + 96,
            period: 1024,
        };
        let step = 20e-6 * span.rate;
        // Wrapping at 60 s.
        let offset = 1024.0 - 60.0 * step;
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let fired = walk(&mut a, &mut at, span, 400.0, |t| {
            (offset + t * step) as i64 % 1024
        });
        // Seconds close at the first frame a second on: 47 periods of 1024.
        let second = 47.0 * 1024.0 / span.rate;
        about(
            &[fired.expect("re-anchored")],
            &[60.0 + (AGREE_S + 1.0) * second],
        );
    }

    /// The wait at twice its first: one re-anchor that found the clocks disagreeing.
    fn doubled() -> (Agreeing, u64) {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        feed(&mut a, &mut at, AGREE_MAX_S, 0);
        a.anchored(&DISAGREE, at);
        (a, at)
    }

    /// A stall in the rig's frames is no time in the band: the wait runs on after it from
    /// where it stood, the stall not counted.
    #[test]
    fn a_stall_is_not_counted_into_the_wait() {
        let (mut a, mut at) = doubled();
        let (_, fired) = feed(&mut a, &mut at, 60.0, 0);
        assert!(fired.is_empty());
        at += 120 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 200.0, 0);
        about(&fired, &[2.0 * AGREE_S - 60.0]);
    }

    /// Clocks still for all but the last second of the minute and a half, then a stall:
    /// nothing was seen of them while it lasted, so the still minute and a half is read
    /// afresh after it.
    #[test]
    fn a_stall_starts_the_still_minute_and_a_half_over() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let (_, fired) = feed(&mut a, &mut at, AGREE_S - 1.5, 0);
        assert!(fired.is_empty());
        at += 30 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 200.0, 0);
        // The second the stall fell in is dropped: the minute and a half needs one more.
        about(&fired, &[AGREE_S + 1.0]);
    }

    /// A stall that begins right after a second closes is not counted either.
    #[test]
    fn a_stall_right_after_a_second_closes_is_not_counted() {
        let (mut a, mut at) = doubled();
        let from = at;
        let mut closed = 0;
        while closed < 30 {
            at += SPAN.period as u64;
            closed += usize::from(a.read(at, 0, SPAN).is_some());
        }
        let before = (at - from) as f64 / SPAN.rate;
        at += 120 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 200.0, 0);
        about(&fired, &[2.0 * AGREE_S - before]);
    }

    /// The wait grown to an hour, a link that stalls a few seconds every 500 s: the inputs
    /// still re-anchor after an hour of agreeing clocks, 100 s into the eighth stretch.
    #[test]
    fn stalls_now_and_then_do_not_hold_off_the_hours_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        for _ in 0..6 {
            feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
            a.anchored(&DISAGREE, at);
        }
        let mut fired = Vec::new();
        let mut stretches = 0;
        while fired.is_empty() && stretches < 9 {
            fired = feed(&mut a, &mut at, 500.0, 0).1;
            stretches += 1;
            at += 3 * 48_000;
        }
        assert_eq!(stretches, 8);
        about(&fired, &[100.0]);
    }

    /// This rig's index stepping back: the run starts over.
    #[test]
    fn an_index_that_steps_back_starts_the_run_over() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        feed(&mut a, &mut at, 60.0, 0);
        at -= 10 * 48_000;
        let (_, fired) = feed(&mut a, &mut at, 100.0, 0);
        about(&fired, &[AGREE_S]);
    }
}
