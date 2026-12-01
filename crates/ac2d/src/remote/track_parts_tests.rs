//! The split's arithmetic on seconds given directly: the parts' lines, the run they end
//! before, and what the stamps say with the maps taken out.

use ac2_resampler::servo::MediaTime;

use super::super::journal::Kept;
use super::*;

const GATE_NS: f64 = 20_000.0;

/// A second at `x` s whose remote map part is `their_map` ns (the rest on their lines), our
/// map `age_s` on its slope.
fn second(x: f64, their_map: f64, age_s: f64) -> Means {
    let pairs = PairTally {
        beyond: 0,
        newest: None,
        refused: Some(0),
        age_s: Some(age_s),
    };
    Means {
        x,
        v: [their_map, 0.0, 0.0, 0.0],
        pairs,
        age_s: Some(age_s),
    }
}

/// A step's stamp judged `later` ns against a gate of [`GATE_NS`], beyond it or not.
fn stamp(later: f64, beyond: bool) -> Kept {
    Kept {
        index: 0,
        at: MediaTime::from_nanos(0),
        judged: Some(Innovation {
            ahead_s: -later * 1e-9,
            gate_s: GATE_NS * 1e-9,
        }),
        beyond,
    }
}

/// The seconds before the step's, oldest first: (their map ns, the stamp beyond, our map's
/// age s); then the step's four: (their map ns, the stamp's later ns, beyond).
fn split(before: &[(f64, bool, f64)], step: [(f64, f64, bool); 4]) -> Split {
    let mut p = Parts::default();
    let mut x = 0.0;
    for &(m, beyond, age) in before {
        p.fed(Some(second(x, m, age)), beyond);
        x += 1.0;
    }
    for &(m, _, beyond) in &step {
        p.fed(Some(second(x, m, 0.1)), beyond);
        x += 1.0;
    }
    let kept = step.map(|(_, later, beyond)| Some(stamp(later, beyond)));
    let stamps = StepStamps {
        against: kept.map(|k| k.and_then(|k| k.judged)),
        kept,
    };
    p.split(&stamps)
}

fn steady(n: usize) -> Vec<(f64, bool, f64)> {
    vec![(0.0, false, 0.1); n]
}

/// A stamp line moved to a later epoch at another rate between two frames: its part is the
/// whole of `S(stamp) − stamp` on each, the rate's share past the epoch included, exactly.
#[test]
fn our_map_is_its_offset_at_the_stamp_through_a_moving_epoch_and_rate() {
    let e0 = 1_700_000_000_000_000_000u64;
    let frame = |line, stamp| FrameParts {
        start: 0,
        capture_ns: 1,
        system_ns: 1,
        reference: (0, stamp),
        line,
        pairs: PairTally::default(),
    };
    // 5 µs plus 10 s at 3 ppm: 35 µs.
    let a = frame(
        StampLine {
            epoch_stamp_ns: e0,
            system_ns: e0 + 5_000,
            ppm: 3.0,
        },
        e0 + 10_000_000_000,
    );
    // 7 µs plus 11 s at 5 ppm: 62 µs.
    let b = frame(
        StampLine {
            epoch_stamp_ns: e0 + 1_000_000_000,
            system_ns: e0 + 1_000_007_000,
            ppm: 5.0,
        },
        e0 + 12_000_000_000,
    );
    let (_, v) = Base::of(&a).values(&b, 48_000);
    assert!((v[OUR_MAP] + 27_000.0).abs() < 1.0, "{v:?}");
}

/// A second in which one frame came without its parts gives none; one where all did gives
/// their mean.
#[test]
fn a_second_with_a_frame_lacking_its_parts_has_none() {
    let rate = 48_000;
    let f = FrameParts {
        start: 0,
        capture_ns: 1_000,
        system_ns: 2_000,
        reference: (0, 1_000),
        line: StampLine {
            epoch_stamp_ns: 0,
            system_ns: 0,
            ppm: 0.0,
        },
        pairs: PairTally::default(),
    };
    let mut p = Parts::default();
    let mut open = None;
    let mut frame = |start: u64, with: bool| {
        let local = start as f64;
        p.add(&mut open, rate, start, 256, local, with.then_some(&f))
    };
    assert!(frame(0, true).is_none());
    assert!(frame(256, false).is_none());
    assert!(frame(512, true).is_none());
    let (s, m) = frame(48_000, true).expect("the first second closed");
    assert_eq!(s.n, 3);
    assert!(m.is_none(), "{m:?}");
    assert!(frame(48_256, true).is_none());
    let (_, m) = frame(96_000, true).expect("the second closed");
    assert!(m.is_some());
}

/// Three seconds before the step's: under the four a line is fitted on, so no part is
/// told, and neither is what the stamps are without the maps.
#[test]
fn under_four_seconds_before_the_step_tells_no_parts() {
    let s = split(&steady(3), [(0.0, 300_000.0, true); 4]);
    assert!(s.parts.is_err(), "{s:?}");
    assert_eq!(s.maps_out, MapsOut::NotTold);
    let text = s.text();
    for want in [
        "not told (under 4 seconds of parts",
        "both maps' parts taken out: can't tell (a stamp's parts not told)",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
}

/// The stamps a step on the capture stamps (no map moved), our map 2.5 s on its slope in
/// one of the seconds the lines were fitted on: its part there is the slope's guess, so
/// what the stamps are without it can't be told.
#[test]
fn our_map_on_its_slope_where_the_lines_were_fitted_cannot_tell() {
    let mut before = steady(16);
    before[10].2 = 2.5;
    let s = split(&before, [(0.0, 300_000.0, true); 4]);
    assert_eq!(s.our_age_s, Some(2.5), "{s:?}");
    assert_eq!(s.maps_out, MapsOut::OurMapOnSlope, "{s:?}");
    println!("{}", s.text());
}

/// Their map moved 300 µs two seconds before the step's stamps, those two already beyond
/// the gate: the lines end before them, so the whole 300 µs is their map's and not a
/// line's slope.
#[test]
fn the_lines_end_before_the_run_of_stamps_beyond_the_gate() {
    let mut before = steady(14);
    before.extend([(300_000.0, true, 0.1); 2]);
    let s = split(&before, [(300_000.0, 300_000.0, true); 4]);
    assert_eq!(s.lines_s, Some(14), "{s:?}");
    let p = s.parts.expect("parts told");
    assert!((p[THEIR_MAP] * 1e6 - 300.0).abs() < 1.0, "{p:?}");
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
}

/// Stamps 25 µs late against a 20 µs gate, their map 10 µs of it: with the map out they
/// are inside, but no map's part was past ±14 µs, so that says nothing either way.
#[test]
fn no_step_without_a_map_part_past_the_bound_cannot_tell() {
    let s = split(&steady(16), [(10_000.0, 25_000.0, true); 4]);
    assert_eq!(s.maps_out, MapsOut::NoMapPart, "{s:?}");
    assert!(
        s.text()
            .contains("can't tell (no step, but neither map's part past ±14 µs)"),
        "{}",
        s.text()
    );
}

/// Their map took the newest stamp only back inside: three of four still beyond, but the
/// rule wants the newest beyond too, as the step rule does, so the maps made it.
#[test]
fn the_maps_out_stamps_are_judged_by_the_step_rule() {
    let s = split(
        &steady(16),
        [
            (0.0, 300_000.0, true),
            (0.0, 300_000.0, true),
            (0.0, 300_000.0, true),
            (300_000.0, 300_000.0, true),
        ],
    );
    assert_eq!(s.their_seconds, (1, 4), "{s:?}");
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
}
