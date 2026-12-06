//! A step's stamps split by clock: which of the four relations that place a remote capture
//! moved them, with the sign the journal gives (positive: the capture placed later here).

use super::*;
use crate::capture_clock::PairTally;
use crate::remote::track::{MapsOut, STEP_OF, Split};

/// 300 µs, in ns.
const MOVE_NS: i64 = 300_000;

/// A pair tracked until engaged, its step rule on the gate alone (its seconds fed since the start: more than the parts'
/// lines are fitted on), then `moved` for `secs` seconds from a whole second of this rig's
/// (`secs` 0: from then on); the step's split, and the pair run 20 s into its hold.
fn split_of(moved: impl FnOnce(&mut Pair, Range<u64>), secs: u64) -> (Split, Pair) {
    let mut p = Pair::new(7.0);
    p.track();
    // The step's split is under test, not the bound it is told by.
    p.joiner.rigs[0].track.gate_only();
    p.engage(100.0);
    let from = (p.next / u64::from(RATE) + 2) * u64::from(RATE);
    let to = if secs == 0 {
        u64::MAX
    } else {
        from + secs * u64::from(RATE)
    };
    moved(&mut p, from..to);
    for _ in 0..12 {
        p.run(1.0);
        if let Some((s, _)) = p.joiner.rigs[0].track.split() {
            p.run(20.0);
            return (s, p);
        }
    }
    panic!("no step");
}

/// The split's parts, µs: their map, their stamps, our map, our stamps, unexplained.
fn parts_us(s: &Split) -> [f64; 5] {
    let (p, _) = s.parts.expect("parts told");
    let u = s.total_s - p.iter().sum::<f64>();
    [p[0], p[1], p[2], p[3], u].map(|v| v * 1e6)
}

fn near(got: [f64; 5], want: [f64; 5], s: &Split) {
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 15.0, "{got:?} against {want:?}: {s:?}");
    }
}

/// The remote rig's system map off by 300 µs for 3 s (its capture stamps on time), our
/// map pairs handed over as the fan-out does (4 reads refused before, 9 by a second into the
/// step's seconds, our map then `age_s` on its slope): a step, all of it their map's.
fn their_map_off(age_s: f64) -> (Split, Option<(f64, [f64; 4])>) {
    let tally = move |refused, age_s| PairTally {
        beyond: 0,
        newest: Some((1.5e-6, 3e-8)),
        refused: Some(refused),
        age_s: Some(age_s),
    };
    let (s, p) = split_of(
        |p, r| {
            let rate = u64::from(RATE);
            p.own_pairs = vec![
                (r.start - 3 * rate, tally(4, 0.2)),
                (r.start + rate, tally(9, age_s)),
            ];
            p.their_map = Some((r, MOVE_NS));
        },
        3,
    );
    assert!(s.beyond >= 3, "{s:?}");
    assert!((s.total_s * 1e6 - 300.0).abs() < 15.0, "{s:?}");
    near(parts_us(&s), [300.0, 0.0, 0.0, 0.0, 0.0], &s);
    assert_eq!(s.their_seconds.0, s.beyond, "{s:?}");
    assert_eq!(s.our_pairs, Some(0), "{s:?}");
    assert_eq!(s.our_refused, Some(5), "{s:?}");
    assert_eq!(s.our_age_s, Some(age_s), "{s:?}");
    assert!(
        s.text().contains("the most their system map"),
        "{}",
        s.text()
    );
    (s, p.joiner.rigs[0].track.split().expect("held").1)
}

/// Their map off with ours on its line: both maps' parts taken out, no step. Every figure
/// is signed as the stamps: our newest pair read above its line moves the capture earlier.
#[test]
fn a_remote_map_off_for_seconds_is_its_maps_and_no_step_without_it() {
    let (s, hold) = their_map_off(1.75);
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
    let text = s.text();
    for want in [
        "our newest map pair -1.5 µs off the line of those before it, moving the capture -0.03 µs",
        "in the last 4 s 0 of our map pairs moved our map past ±14 µs, our 5 reads refused",
        "their refused pairs not told",
        "our map on its slope 1.75 s at most (bound 2 s)",
        "both maps' parts taken out: no step",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // The hold: the map back on its line, the seconds set aside split near nothing.
    let hold = hold.expect("hold split");
    assert!(hold.1.iter().all(|v| v.abs() < 20e-6), "{hold:?}");
}

/// The same with our map on its slope for 2.75 s, past the 2 s bound: what its part is
/// cannot be told, so neither can what the stamps are without it.
#[test]
fn our_map_on_its_slope_past_the_bound_cannot_tell() {
    let (s, _) = their_map_off(2.75);
    assert_eq!(s.maps_out, MapsOut::OurMapOnSlope, "{s:?}");
    let text = s.text();
    assert!(
        text.contains("both maps' parts taken out: our map on its slope: can't tell"),
        "{text}"
    );
}

/// This rig's own stamp line off by 300 µs for 3 s: the captures placed 300 µs earlier, all
/// of it our map's.
#[test]
fn our_map_off_for_seconds_is_ours_and_no_step_without_it() {
    let (s, _) = split_of(|p, r| p.our_map = Some((r, MOVE_NS)), 3);
    assert!((s.total_s * 1e6 + 300.0).abs() < 20.0, "{s:?}");
    near(parts_us(&s), [0.0, 0.0, -300.0, 0.0, 0.0], &s);
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
    assert_eq!(s.their_seconds.0, 0, "{s:?}");
    let text = s.text();
    assert!(text.contains("the most our system map"), "{text}");
    // No pairs handed over: not told, never 0.
    for want in [
        "our map pairs not told",
        "their refused pairs not told",
        "our map's age not told",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
}

/// The remote rig's capture stamps and system times moved together for good (its audio
/// index against both, a step of what the stamps say): their capture stamps', no map's;
/// a step either way. Through the hold the stamps stay moved against the lines from
/// before.
#[test]
fn a_step_of_the_remote_stamps_against_its_audio_is_its_stamps_and_a_step() {
    let (s, p) = split_of(|p, r| p.their_stamps = Some((r, MOVE_NS)), 0);
    assert!((s.total_s * 1e6 - 300.0).abs() < 15.0, "{s:?}");
    near(parts_us(&s), [0.0, 300.0, 0.0, 0.0, 0.0], &s);
    assert_eq!(s.maps_out, MapsOut::Step, "{s:?}");
    assert_eq!(s.their_seconds.0, 0, "{s:?}");
    assert!(s.text().contains("still a step"), "{}", s.text());
    let hold = p.joiner.rigs[0].track.split().and_then(|s| s.1);
    let (total, parts) = hold.expect("hold split");
    assert!((parts[1] * 1e6 - 300.0).abs() < 20.0, "{total} {parts:?}");
}

/// This rig's capture stamps moved 300 µs late against its audio index for good (its stamp
/// line not): the captures placed 300 µs earlier, all of it our capture stamps'; a step
/// either way.
#[test]
fn a_step_of_our_stamps_against_our_audio_is_ours_and_a_step() {
    let (s, _) = split_of(|p, r| p.our_stamps = Some((r, MOVE_NS)), 0);
    assert!((s.total_s * 1e6 + 300.0).abs() < 20.0, "{s:?}");
    near(parts_us(&s), [0.0, 0.0, 0.0, -300.0, 0.0], &s);
    assert_eq!(s.maps_out, MapsOut::Step, "{s:?}");
    assert!(
        s.text().contains("the most our capture stamps"),
        "{}",
        s.text()
    );
}

/// Stamps with the noise the servo is configured for, two minutes tracked: no step, no
/// split; the split's storage is fixed (a ring of seconds), so nothing grows.
#[test]
fn slow_steady_stamps_split_nothing() {
    let mut p = Pair::noisy(7.0, 11);
    p.track();
    p.engage(100.0);
    p.run(120.0);
    assert!(p.joiner.rigs[0].track.split().is_none());
    assert!(!p.joiner.rigs[0].track.held());
}

/// Two trips, the second as soon after the first's hold as the servo can trip again (once
/// acquired afresh and its gate narrower than the step): the hold's end starts the servo
/// over and the seconds fed with it, so the second split's lines are fitted only on seconds
/// fed since, before the second run, never on the first step's or those before it.
#[test]
fn a_second_trip_soon_after_a_hold_fits_only_on_seconds_since() {
    let (_, mut p) = split_of(|p, r| p.their_map = Some((r, MOVE_NS)), 3);
    let rate = u64::from(RATE);
    while p.joiner.rigs[0].track.held() {
        p.run(1.0);
    }
    let since = p.next;
    // Acquired again (its stamps can trip from then on), then the map off for 3 s.
    let acquired = |p: &mut Pair| {
        let (_, rigs) = p.report().expect("reported");
        let servo = rigs[0].tracking.servo.as_ref().expect("a servo");
        servo.status.mode != ac2_resampler::servo::Mode::Acquiring
    };
    while !acquired(&mut p) {
        assert!(p.next - since < 200 * rate, "not acquired again");
        p.run(1.0);
    }
    // Its gate narrowed past the step's size: a fresh servo's still holds it.
    p.run(30.0);
    let from = (p.next / rate + 2) * rate;
    p.their_map = Some((from..from + 3 * rate, MOVE_NS));
    let mut tripped = false;
    for _ in 0..12 {
        p.run(1.0);
        tripped |= p.joiner.rigs[0].track.held();
    }
    assert!(tripped, "no second trip: {:?}", p.report());
    let (s, _) = p.joiner.rigs[0].track.split().expect("a second trip");
    let fed_s = (p.next - since) / rate;
    match s.parts {
        Ok((_, n)) => assert!(
            n as u64 + u64::from(STEP_OF) <= fed_s,
            "{n} of {fed_s}: {s:?}"
        ),
        Err(why) => assert!(why.starts_with("under 4 seconds"), "{s:?}"),
    }
}

/// This rig's capture stamps 300 µs late for good from a whole second (its wake on time, as
/// a server filter holding an offset would leave it): the joiner's step hands the fan-out a
/// trip at the second the move began, its line fitted on seconds before it, and the trace of
/// this rig's block stamps over the same blocks reads the stamp −300 µs from that second on,
/// the wake on the line.
#[test]
fn a_step_of_our_stamps_hands_the_fan_out_a_trip_its_trace_reads() {
    let moved = std::cell::Cell::new(0..0);
    let (s, mut p) = split_of(
        |p, r| {
            moved.set(r.clone());
            p.our_stamps = Some((r, MOVE_NS));
        },
        0,
    );
    let mut trips = Vec::new();
    p.joiner.take_trips(|t| trips.push(t));
    let [t] = &trips[..] else {
        panic!("one trip: {trips:?}");
    };
    let from = moved.take().start;
    assert_eq!(t.first, from, "{t:?}");
    assert!(
        t.fit_end <= t.first && t.first - t.fit_end <= 4 * u64::from(RATE),
        "{t:?}"
    );
    p.joiner.take_trips(|t| panic!("taken once: {t:?}"));

    // The fan-out's blocks of this rig up to 3.5 s past the move, through the trace.
    let mut trace = crate::stamp_trace::StampTrace::new(f64::from(RATE), OURS, true, false);
    let period_ns = stamp(f64::from(OURS));
    let mut start = 0;
    while start + u64::from(OURS) < from + 7 * u64::from(RATE) / 2 {
        let end = start + u64::from(OURS);
        let mut b = Block::new(
            start,
            OURS,
            1,
            BlockFlags::NONE,
            0,
            vec![0.0; OURS as usize],
        );
        b.capture_stamp = true;
        b.host_ns = stamp(start as f64).saturating_add_signed(if end > from { MOVE_NS } else { 0 });
        b.callback_ns = stamp(start as f64) + period_ns;
        trace.block(&b);
        start = end;
    }
    let told = trace.trip_text(t.clone());
    let [told] = &told[..] else {
        panic!("one block: {told:?}");
    };
    let text = &told.text;
    println!("{text}");
    let row = |at: &str| {
        text.lines()
            .find(|l| l.trim_start().starts_with(at))
            .unwrap_or_else(|| panic!("no row {at}: {text}"))
    };
    assert!(
        row("-1.0 s").contains("stamp +0 / +0 / +0   wake +0 / +0"),
        "{text}"
    );
    assert!(
        row("+0.1 s").contains("stamp -300 / -300 / -300   wake +0 / +0"),
        "{text}"
    );
    assert!(
        row("+3.0 s").contains("stamp -300 / -300 / -300   wake +0 / +0"),
        "{text}"
    );
    // The split's figure for this rig's stamps and the trace's rows: one sign, one size.
    let ours = parts_us(&s)[3];
    let mean: f64 = row("+3.0 s")
        .split(" / ")
        .nth(1)
        .and_then(|m| m.trim().parse().ok())
        .unwrap_or_else(|| panic!("a mean: {text}"));
    assert!(
        (ours - mean).abs() < 5.0,
        "split {ours} µs, trace {mean} µs: {}",
        s.text()
    );
}
