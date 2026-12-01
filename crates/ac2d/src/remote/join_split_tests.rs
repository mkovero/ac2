//! A step's stamps split by clock: which of the four relations that place a remote capture
//! moved them, with the sign the journal gives (positive: the capture placed later here).

use super::*;
use crate::capture_clock::PairTally;
use crate::remote::track::Split;

/// 300 µs, in ns.
const MOVE_NS: i64 = 300_000;

/// A pair tracked until engaged (its seconds fed since the start: more than the parts'
/// lines are fitted on), then `moved` for `secs` seconds from a whole second of this rig's
/// (`secs` 0: from then on); the step's split, and the pair run 20 s into its hold.
fn split_of(moved: impl FnOnce(&mut Pair, Range<u64>), secs: u64) -> (Split, Pair) {
    let mut p = Pair::new(7.0);
    p.track();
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
        if let Some(s) = p.joiner.rigs[0].track.split {
            p.run(20.0);
            return (s, p);
        }
    }
    panic!("no step");
}

/// The split's parts, µs: their map, their stamps, our map, our stamps, unexplained.
fn parts_us(s: &Split) -> [f64; 5] {
    let p = s.parts.expect("parts told");
    let u = s.total_s - p.iter().sum::<f64>();
    [p[0], p[1], p[2], p[3], u].map(|v| v * 1e6)
}

fn near(got: [f64; 5], want: [f64; 5], s: &Split) {
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 15.0, "{got:?} against {want:?}: {s:?}");
    }
}

/// The remote rig's system map off by 300 µs for 3 s (its capture stamps on time): a step,
/// all of it their map's; both maps taken out, no step.
#[test]
fn a_remote_map_off_for_seconds_is_its_maps_and_no_step_without_it() {
    // Our map pairs as the fan-out hands them over: 4 reads refused before, 9 by a second
    // into the step's seconds, the map then 2.75 s on its slope.
    let tally = |refused, age_s| PairTally {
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
                (r.start + rate, tally(9, 2.75)),
            ];
            p.their_map = Some((r, MOVE_NS));
        },
        3,
    );
    assert!(s.beyond >= 3, "{s:?}");
    assert!((s.total_s * 1e6 - 300.0).abs() < 15.0, "{s:?}");
    near(parts_us(&s), [300.0, 0.0, 0.0, 0.0, 0.0], &s);
    assert_eq!(s.maps_out_step, Some(false), "{s:?}");
    assert_eq!(s.their_seconds.0, s.beyond, "{s:?}");
    assert_eq!(s.our_pairs, 0, "{s:?}");
    assert_eq!(s.our_refused, Some(5), "{s:?}");
    assert_eq!(s.our_age_s, Some(2.75), "{s:?}");
    let text = s.text();
    assert!(text.contains("the most their system map"), "{text}");
    assert!(
        text.contains("both maps' parts taken out: no step"),
        "{text}"
    );
    for want in [
        "our newest map pair +1.5 µs off the line of those before it, moving our map +0.03 µs",
        "our map on its slope 2.75 s at most, our 5 reads refused, their refused pairs not told",
    ] {
        assert!(text.contains(want), "{text}");
    }
    println!("{text}");
    // The hold: the map back on its line, the seconds set aside split near nothing (the
    // first of them, the map still off, among 20).
    let hold = p.joiner.rigs[0].track.hold_split().expect("hold split");
    assert!(hold.1.iter().all(|v| v.abs() < 20e-6), "{hold:?}");
}

/// This rig's own stamp line off by 300 µs for 3 s: the captures placed 300 µs earlier, all
/// of it our map's.
#[test]
fn our_map_off_for_seconds_is_ours_and_no_step_without_it() {
    let (s, _) = split_of(|p, r| p.our_map = Some((r, MOVE_NS)), 3);
    assert!((s.total_s * 1e6 + 300.0).abs() < 20.0, "{s:?}");
    near(parts_us(&s), [0.0, 0.0, -300.0, 0.0, 0.0], &s);
    assert_eq!(s.maps_out_step, Some(false), "{s:?}");
    assert_eq!(s.their_seconds.0, 0, "{s:?}");
    let text = s.text();
    assert!(text.contains("the most our system map"), "{text}");
    // No pairs handed over: not told, never 0.
    let want = "our map's age not told, our refused reads not told, their refused pairs not told";
    assert!(text.contains(want), "{text}");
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
    assert_eq!(s.maps_out_step, Some(true), "{s:?}");
    assert_eq!(s.their_seconds.0, 0, "{s:?}");
    assert!(s.text().contains("still a step"), "{}", s.text());
    let (total, parts) = p.joiner.rigs[0].track.hold_split().expect("hold split");
    assert!((parts[1] * 1e6 - 300.0).abs() < 20.0, "{total} {parts:?}");
}

/// Stamps with the noise the servo is configured for, two minutes tracked: no step, no
/// split; the split's storage is fixed (a ring of seconds), so nothing grows.
#[test]
fn slow_steady_stamps_split_nothing() {
    let mut p = Pair::noisy(7.0, 11);
    p.track();
    p.engage(100.0);
    p.run(120.0);
    assert!(p.joiner.rigs[0].track.split.is_none());
    assert!(!p.joiner.rigs[0].track.held());
}
