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
        local: 0,
        at: MediaTime::from_nanos(0),
        judged: Some(Innovation {
            ahead_s: -later * 1e-9,
            about_phase_s: -later * 1e-9,
            gate_s: GATE_NS * 1e-9,
        }),
        beyond,
    }
}

/// The seconds before the step's, oldest first: (their map ns, the stamp beyond, our map's
/// age s); then the step's four: (their map ns, the stamp's later ns, beyond).
fn split(before: &[(f64, bool, f64)], step: [(f64, f64, bool); 4]) -> Split {
    let mut p = Parts {
        base: Some(Base::of(&frame_at(0))),
        ..Parts::default()
    };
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
        spread: None,
    };
    p.split(&stamps)
}

/// A frame whose own stamp is `stamp`, its map and stamps on their lines.
fn frame_at(stamp: u64) -> FrameParts {
    FrameParts {
        start: 0,
        capture_ns: 1,
        system_ns: 1,
        reference: (0, stamp),
        line: StampLine {
            epoch_stamp_ns: 0,
            system_ns: 0,
            ppm: 0.0,
        },
        pairs: PairTally::default(),
    }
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
}

/// Their map moved 300 µs two seconds before the step's stamps, those two already beyond
/// the gate: the lines end before them, so the whole 300 µs is their map's and not a
/// line's slope.
#[test]
fn the_lines_end_before_the_run_of_stamps_beyond_the_gate() {
    let mut before = steady(14);
    before.extend([(300_000.0, true, 0.1); 2]);
    let s = split(&before, [(300_000.0, 300_000.0, true); 4]);
    let (p, n) = s.parts.expect("parts told");
    assert_eq!(n, 14, "{s:?}");
    assert!((p[THEIR_MAP] * 1e6 - 300.0).abs() < 1.0, "{p:?}");
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
}

/// A minute with a stamp beyond the gate every third second, then a step: the run the
/// step ends reaches back no further than the rule's line, so the seconds before it still
/// hold the lines, fitted on the seconds between the outliers.
#[test]
fn outliers_every_third_second_do_not_chain_the_run_back() {
    let before: Vec<_> = (0..60).map(|n| (0.0, n % 3 == 0, 0.1)).collect();
    let s = split(&before, [(300_000.0, 300_000.0, true); 4]);
    let (_, n) = s.parts.expect("parts told");
    assert!(n >= TREND_MIN, "{n}: {s:?}");
    let mut p = Parts {
        base: Some(Base::of(&frame_at(0))),
        ..Parts::default()
    };
    for (x, &(m, beyond, age)) in before.iter().enumerate() {
        p.fed(Some(second(x as f64, m, age)), beyond);
    }
    for x in 60..64 {
        p.fed(Some(second(f64::from(x), 300_000.0, 0.1)), true);
    }
    assert!(p.before_run() <= LINE_STAMPS as usize, "{}", p.before_run());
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

/// Their map took the newest stamp only back inside: three of four still beyond, which the
/// rule would most likely trip on a stamp later, so the maps did not make it: can't tell.
#[test]
fn the_maps_out_stamps_three_still_beyond_cannot_tell() {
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
    assert_eq!(s.maps_out, MapsOut::StillBeyond(3), "{s:?}");
    let text = s.text();
    let want = "both maps' parts taken out: no step at this stamp, 3 of 4 still beyond: can't tell";
    assert!(text.contains(want), "{text}");
}

/// Their map took the two newest stamps back inside: two of four still beyond, short of
/// the rule's three, and a map part past the bound: the maps made it.
#[test]
fn the_maps_out_stamps_two_still_beyond_is_no_step() {
    let s = split(
        &steady(16),
        [
            (0.0, 300_000.0, true),
            (0.0, 300_000.0, true),
            (300_000.0, 300_000.0, true),
            (300_000.0, 300_000.0, true),
        ],
    );
    assert_eq!(s.maps_out, MapsOut::NoStep, "{s:?}");
}

/// A run of stamps beyond reaching 8 s back ends the lines there: the hold's seconds told
/// reach no further past that end than the 12 s fitted, so 4 of them, not 8; a fit no
/// longer than the run reaches none.
#[test]
fn the_hold_reaches_from_where_the_lines_end() {
    let hold = |steady_s: usize| {
        let mut before = steady(steady_s);
        before.extend([(300_000.0, true, 0.1); 4]);
        let s = split(&before, [(300_000.0, 300_000.0, true); 4]);
        HoldSplit::of(&s).expect("lines")
    };
    let h = hold(12);
    assert_eq!((h.trends.n, h.reach), (12, 4), "{h:?}");
    assert!(
        h.text().starts_with("over the first 4 s set aside"),
        "{}",
        h.text()
    );
    let h = hold(8);
    assert_eq!((h.trends.n, h.reach), (8, 0), "{h:?}");
    assert!(
        h.text().contains("not told (lines too short"),
        "{}",
        h.text()
    );
}
