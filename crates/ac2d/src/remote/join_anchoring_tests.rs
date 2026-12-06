//! Where the joiner anchors a rig's inputs while its system clock disagrees or comes to agree
//! again: frames whose ages straddle the link offset, inputs without a map, a stream bumped
//! while rejoining, and the decisions under them (`docs/design/tracked-clocks.md` §4.5).

use super::redecide::disagreeing;
use super::*;
use ac2_proto::model::{Anchor, ArrivalReason};

/// The link offset of [`Pair`], ns.
pub(super) fn link_ns() -> i64 {
    let mut p = Pair::new(7.0);
    p.run(1.0);
    (p.joiner.link as f64 * 1e9 / f64::from(RATE)) as i64
}

/// The source 20 ms further behind than the link offset, slewing in 4 s to 20 ms inside
/// it, its second input's frames lost for the first 8 s: the first input anchors while the
/// clocks disagree, the second once they would agree.
fn straddling() -> Pair {
    let link = link_ns();
    let mut p = Pair::new(7.0);
    p.b_line = Some(SteppedLine::new(0, -(link + 20_000_000)).slewing(0, 10_000.0, 40_000_000));
    p.lose = Some(0..8 * u64::from(RATE));
    // Not a system time before the epoch: the first frames carry none.
    p.unstamped = Some(0..u64::from(RATE) / 2);
    p
}

/// A rig's clocks agree or they do not, for all its inputs: inputs that start on either
/// side of the link offset anchor alike, and while one is on arrival the rig says so.
#[test]
fn inputs_whose_ages_straddle_the_link_offset_anchor_alike() {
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
    let first = p.joiner.rigs[0]
        .track
        .report(p.joiner.latest, &p.joiner.rigs[0].windows)
        .stream;
    for i in &mut p.joiner.inputs {
        i.rejoin = Some(inc(1));
    }
    p.incarnation = inc(2);
    p.run(3.0);
    assert_eq!(
        p.joiner.rigs[0]
            .track
            .report(p.joiner.latest, &p.joiner.rigs[0].windows)
            .stream,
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
            synced: true,
            start: 0,
            end: 256,
            latest: (256 + age) as u64,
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
    use crate::remote::track::REANCHOR_S;
    use crate::remote::track::tests::Sim;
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

    /// Clocks that agree, the source a little ahead or standing far behind (each a guard in
    /// from the span's edge): once the wait has passed the inputs re-anchor; the
    /// disagreement read is none throughout.
    #[test]
    fn clocks_inside_the_band_reanchor_after_the_wait_either_side() {
        for age in [-256 + 32, 0, 2000, 4800 - 256, 4800 - 128, 4800 - 32] {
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
            (-240, None),
            (4800 - 31, None),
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
            a.anchored(&DISAGREE, at);
        }
        about(
            &waits,
            &[90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0, 3600.0],
        );
    }

    /// `secs` on system time from `*at`, the servo placing every block cleanly for the first
    /// `clean` of them and outside what arrived after.
    fn on_system_time(a: &mut Agreeing, at: &mut u64, secs: f64, clean: f64) {
        let from = *at;
        a.drop_run();
        while ((*at - from) as f64) < secs * SPAN.rate {
            *at += 1024;
            let t = (*at - from) as f64 / SPAN.rate;
            a.placed((t < clean).then_some(from), *at, SPAN.rate);
        }
    }

    /// Clocks that go away and come back before the servo has placed cleanly for ten
    /// minutes: each time the wait doubles, so they cost at most a re-anchor an hour; ten
    /// minutes of clean placement first, and the wait starts over.
    #[test]
    fn clocks_that_keep_coming_back_wait_longer_each_time() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
            waits.push(fired[0]);
            a.anchored(&Anchor::SystemTime, at);
            on_system_time(&mut a, &mut at, 300.0, 300.0);
        }
        about(&waits, &[90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0]);
        a.anchored(&Anchor::SystemTime, at);
        on_system_time(&mut a, &mut at, 610.0, 610.0);
        let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S, 0);
        about(&fired[..1], &[AGREE_S]);
    }

    /// A disagreement the wait lets through each time: back on system time the servo places
    /// cleanly for its 30 s of acquiring, then outside what arrived, and the tracker
    /// re-anchors after its own wait, 20 s doubled at each of its re-anchors to the hour.
    /// Its stays outgrow ten minutes from the sixth, none of them clean: the wait still
    /// doubles to the hour and holds there.
    #[test]
    fn the_wait_holds_the_hour_beside_the_trackers_back_off() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut waits = Vec::new();
        for n in 0..10 {
            let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S + 10.0, 0);
            waits.push(fired[0]);
            a.anchored(&Anchor::SystemTime, at);
            let stay = (REANCHOR_S * f64::from(1u32 << n)).min(AGREE_MAX_S) + 30.0;
            on_system_time(&mut a, &mut at, stay, 30.0);
        }
        about(
            &waits,
            &[
                90.0, 180.0, 360.0, 720.0, 1440.0, 2880.0, 3600.0, 3600.0, 3600.0, 3600.0,
            ],
        );
    }

    /// The refill through the tracker's own clean run: an engaged servo placing cleanly
    /// for 30 s, then outside what arrived for 700 s, its blocks faulted. The disagreement
    /// after that stay doubles the wait (time alone, over ten minutes, would have reset it);
    /// after 610 s of clean placement it is met at the first wait again.
    #[test]
    fn the_wait_refills_on_the_trackers_clean_run_not_a_faulted_stay() {
        let mut s = Sim::noisy(7.0, 256, 9);
        s.engage();
        let mut a = Agreeing::new();
        let mut at = 1 << 30;
        let mut waits = Vec::new();
        for (clean, faulted) in [(30.0, 700.0), (610.0, 0.0)] {
            let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S, 0);
            waits.push(fired[0]);
            a.anchored(&Anchor::SystemTime, at);
            // This rig's index as the tracker counts it, moved onto the reads'.
            let off = at - s.latest();
            let block = 1024.0 / SPAN.rate;
            let mut t = 0.0;
            while t < clean + faulted {
                s.run(block);
                if t >= clean {
                    s.t.faulted(true);
                }
                s.t.placed(s.latest());
                let from = s.t.clean_from().map(|f| f + off);
                a.placed(from, s.latest() + off, SPAN.rate);
                t += block;
            }
            at = s.latest() + off;
            a.drop_run();
        }
        let (_, fired) = feed(&mut a, &mut at, AGREE_MAX_S, 0);
        waits.push(fired[0]);
        about(&waits, &[AGREE_S, 2.0 * AGREE_S, AGREE_S]);
    }

    /// Clocks slewing within the band (500 ppm, 24 samples a second): nothing tells a slew
    /// from the hand-offs' phase walking, so the inputs re-anchor once the wait has passed,
    /// the slew under way (what it moves while the servo acquires is the hand-over's slip).
    #[test]
    fn clocks_slewing_inside_the_band_reanchor_after_the_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let fired = walk(&mut a, &mut at, SPAN, 400.0, |t| {
            (t.min(166.0) * 24.0) as i64
        });
        about(&[fired.expect("re-anchored")], &[AGREE_S]);
    }

    /// One second with no frame inside the inner band starts the run over: the wait counts
    /// from the next second with one.
    #[test]
    fn a_second_outside_the_band_starts_the_wait_over() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let fired = walk(&mut a, &mut at, SPAN, 400.0, |t| {
            if (60.0..63.0).contains(&t) { 4800 } else { 0 }
        });
        // A second closes at the first frame a second on, 188 periods of 256: the 61st and
        // 62nd lie wholly in the stretch outside, and the run starts with the 63rd.
        let second = 188.0 * 256.0 / SPAN.rate;
        about(&[fired.expect("re-anchored")], &[62.0 * second + AGREE_S]);
    }

    /// This rig's hand-off falling behind for a moment every 20 s: a few frames of the second
    /// read ahead of the band, beside the frames inside it. Delivery, not the clocks: the
    /// wait runs on. A second whose frames all lie ahead reads the disagreement from the one
    /// nearest the band.
    #[test]
    fn frames_read_ahead_beside_ones_in_the_band_keep_the_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let ahead = -3 * SPAN.period;
        let fired = walk(&mut a, &mut at, SPAN, 200.0, |t| {
            if t % 20.0 < 0.03 { ahead } else { 0 }
        });
        about(&[fired.expect("re-anchored")], &[AGREE_S]);
        let mut a = Agreeing::new();
        let mut n = 0;
        let read = loop {
            at += SPAN.period as u64;
            n += 1;
            let age = if n % 2 == 0 { ahead } else { ahead / 2 };
            if let Some(r) = a.read(at, age, SPAN) {
                break r;
            }
        };
        let by = (-ahead / 2 - SPAN.period) as f64 / SPAN.rate;
        assert_eq!(read.by, Some(by), "{read:?}");
    }

    /// A source 20 periods ahead whose delivery delays one frame a second by its lead: that
    /// frame reads inside the band, the rest ahead of it. Delay only adds age, so on the
    /// read-ahead side one frame inside is no agreement: no re-anchor, and the disagreement
    /// is read from the frames ahead.
    #[test]
    fn a_source_ahead_with_one_delayed_frame_a_second_never_reanchors() {
        let ahead = -20 * SPAN.period;
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut n = 0u64;
        let mut reads = Vec::new();
        while n < 400 * 188 {
            at += SPAN.period as u64;
            n += 1;
            let age = if n.is_multiple_of(188) { 0 } else { ahead };
            if let Some(r) = a.read(at, age, SPAN) {
                assert!(!r.reanchor, "re-anchored after {n} frames");
                reads.push(r.by);
            }
        }
        // Read from the frames ahead, against the inner edge.
        let by = (-SPAN.period + SPAN.period / 8 - ahead) as f64 / SPAN.rate;
        assert!(reads.len() > 300 && reads.iter().all(|b| *b == Some(by)));
    }

    /// Agreeing clocks, the source a little ahead over a link whose delivery adds up to
    /// 3000 samples, and this rig's hand-off falling behind for three frames every 7 s: the
    /// inputs re-anchor once the wait has passed.
    #[test]
    fn clocks_in_the_band_with_jitter_and_hiccups_reanchor_after_the_wait() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut n = 0u64;
        let fired = walk(&mut a, &mut at, SPAN, 200.0, |t| {
            n += 1;
            if t % 7.0 < 0.015 {
                -3 * SPAN.period
            } else {
                -200 + (n * 7919 % 3001) as i64
            }
        });
        about(&[fired.expect("re-anchored")], &[AGREE_S]);
    }

    /// The ages of a second sweeping 1024 samples in steps of 256 (periods unequal), the top
    /// of the sweep `top` samples inside the inner edge: with 1 or 2 of the 4 inside, most
    /// of the second reads ahead and the source is ahead of where the wait passes it. Every
    /// second reads apart, by a positive amount, never as agreeing, and none re-anchors;
    /// with 3 or 4 inside the inputs re-anchor after the wait.
    #[test]
    fn a_second_mostly_read_ahead_reads_apart_every_second() {
        let edge = -SPAN.period + SPAN.period / 8;
        for (top, inside) in [(0, 1), (100, 1), (300, 2), (500, 2), (600, 3), (800, 4)] {
            let mut a = Agreeing::new();
            let mut at = 1 << 20;
            let mut n = 0i64;
            let (mut reads, mut fired) = (Vec::new(), None);
            while fired.is_none() && reads.len() < 400 {
                at += SPAN.period as u64;
                n += 1;
                let age = edge + top - 256 * (n % 4);
                if let Some(r) = a.read(at, age, SPAN) {
                    if r.reanchor {
                        fired = Some(reads.len());
                    }
                    reads.push(r.by);
                }
            }
            if inside > 2 {
                assert!(fired.is_some_and(|s| s <= 92), "top {top}: {fired:?}");
                assert!(reads.iter().all(Option::is_none), "top {top}: {reads:?}");
            } else {
                assert_eq!(fired, None, "top {top}");
                assert!(
                    reads.iter().all(|b| b.is_some_and(|b| b > 0.0)),
                    "top {top}: {reads:?}"
                );
            }
        }
    }

    /// Two thirds of the frames queued past the link offset, a third inside, and this rig's
    /// hand-off falling behind for three frames every 7 s: the late frames count neither way,
    /// so the frames inside outnumber those read ahead and the inputs re-anchor after the
    /// wait.
    #[test]
    fn frames_queued_late_do_not_count_against_the_ones_inside() {
        let mut a = Agreeing::new();
        let mut at = 1 << 20;
        let mut n = 0u64;
        let fired = walk(&mut a, &mut at, SPAN, 400.0, |t| {
            n += 1;
            if t % 7.0 < 0.015 {
                -3 * SPAN.period
            } else if n.is_multiple_of(3) {
                1000
            } else {
                SPAN.link + 2000
            }
        });
        about(&[fired.expect("re-anchored")], &[AGREE_S]);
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

    /// Clocks that agree, free-running audio clocks 20 ppm apart, periods of 1024: each
    /// second's frame ages walk with the block edges' phase (0.96 samples a second) and
    /// wraps by a period. With the wait backed off to 720 s or the hour the inputs re-anchor
    /// once it has passed.
    #[test]
    fn block_phase_walking_does_not_hold_off_a_long_wait() {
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
        mut age: impl FnMut(f64) -> i64,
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

    /// A wait backed off `doublings` times, from `*at`.
    fn backed_off(a: &mut Agreeing, at: &mut u64, span: Span, doublings: u32) {
        for _ in 0..doublings {
            walk(a, at, span, AGREE_MAX_S + 10.0, |_| 0).expect("re-anchored");
            a.anchored(&DISAGREE, *at);
        }
    }

    /// Clocks that agree, audio clocks 100 and 1000 ppm apart either way at periods of 1024
    /// and 4096: the hand-offs' phase walks the age up or down over a period and wraps, for
    /// ever. With that period lying against either edge of the inner band, the inputs
    /// re-anchor once the wait has passed, first or backed off to the hour.
    #[test]
    fn audio_clocks_far_apart_reanchor_after_the_wait() {
        for period in [1024i64, 4096] {
            let span = Span {
                rate: 48_000.0,
                link: 2 * period + 96,
                period,
            };
            let guard = period / 8;
            let edges = [-period + guard, span.link - guard - (period - 1)];
            for (ppm, low) in [100.0, -100.0, 1000.0, -1000.0]
                .into_iter()
                .flat_map(|ppm| edges.map(|low| (ppm, low)))
            {
                for (doublings, wait) in [(0, AGREE_S), (6, AGREE_MAX_S)] {
                    let mut a = Agreeing::new();
                    let mut at = 1 << 20;
                    backed_off(&mut a, &mut at, span, doublings);
                    let step = ppm * 1e-6 * span.rate;
                    let fired = walk(&mut a, &mut at, span, wait + 200.0, |t| {
                        low + ((t * step) as i64).rem_euclid(period)
                    });
                    // A second closes at the first frame a second on.
                    let second = (span.rate / period as f64).ceil() * period as f64 / span.rate;
                    let fired = fired.expect("re-anchored");
                    assert!(
                        fired >= wait && fired <= wait + second,
                        "{period} at {ppm} ppm from {low}: {fired} against {wait}"
                    );
                }
            }
        }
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
