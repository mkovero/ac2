//! The minutes' hold on the standing feed's own bounds, in both of their regimes: before the
//! slow window counts, minutes judged by the rule as it stands; once it counts, by the long
//! window's bound widened by the marks' spread, with the slow window by the rule.

#![allow(clippy::unwrap_used)]

use ac2_proto::model::PeerRelation;

use super::super::peer_clock::SLOW_S;
use super::super::standing_sim::{HELD_S, HOUR, Pair, cross_rate, each_seed, not_locked};
use super::tests::{reads_past, slow_shown};

const MINUTE: f64 = 60.0;

/// Marks lost for 3 s every eight minutes keep the slow window from ever spanning its ten:
/// the minutes, judged by the rule as it stands, still count a pair 3.5 ppm apart (own lines
/// split ±1.75, so neither tells it) to *not locked*, shown so but for the minute or two after
/// each hole, which the hold waits out.
#[test]
fn holes_closer_than_the_slow_window_still_count_to_not_locked() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::new(seed, 3.5).split();
        let (mut t, mut after, mut held) = (0.0, 0u32, 0u32);
        let mut told = None;
        while t < 1.2 * HOUR {
            p.run(t, t + 480.0, |s| {
                assert!(s.slow.is_none(), "seed {seed} at {} s", s.t);
                assert_ne!(s.shown.relation, PeerRelation::Agree, "seed {seed}");
                if not_locked(&s.shown.relation) {
                    told.get_or_insert(s.t);
                }
                if s.t > HELD_S + MINUTE {
                    after += 1;
                    held += u32::from(cross_rate(&s.shown.relation));
                }
            });
            t += 483.0;
        }
        assert!(told.unwrap() <= HELD_S + MINUTE, "seed {seed}: {told:?}");
        // A minute or two's wait after each hole of every eight minutes.
        assert!(held * 10 >= after * 6, "seed {seed}: {held} of {after}");
    });
}

/// 5 ppm counts to *not locked*. Before the slow window counts, by the minutes judged by the
/// rule: a count runs, and agreement never shows. Once it counts, on a pair that agreed, by
/// the slow window as soon as its fit reads the rate past the rule, the widened minute bound
/// (the spread still the start value) being past 5 ppm.
#[test]
fn a_rate_apart_counts_to_not_locked_in_either_regime() {
    each_seed(1..=4, |i| {
        let seed = i.div_ceil(2);
        if i % 2 == 1 {
            let mut p = Pair::quiet(seed, 5.0, 4e-6);
            let mut counted = 0;
            p.run(0.0, SLOW_S - 5.0, |s| {
                assert_ne!(s.shown.relation, PeerRelation::Agree, "at {} s", s.t);
                counted = s.shown.counting.map_or(0, |c| c.beyond);
            });
            assert!(counted >= 8, "seed {seed}: {counted}");
            // The slow window tells it as soon as it counts.
            let mut last = None;
            p.run(SLOW_S - 5.0, SLOW_S + 5.0, |s| {
                last = Some(s.shown.relation)
            });
            assert!(slow_shown(&last.unwrap()), "seed {seed}: {last:?}");
        } else {
            let at = 1200.0;
            let mut p = Pair::quiet(seed, 0.0, 4e-6);
            p.step = Some((at, 5.0));
            let by = reads_past(5.0, 2.0, SLOW_S).unwrap() + 10.0;
            p.run(0.0, at + SLOW_S, |s| {
                if s.t > SLOW_S + 180.0 && s.t < at {
                    assert_eq!(s.shown.relation, PeerRelation::Agree, "at {} s", s.t);
                }
                if s.t > at + by {
                    assert!(slow_shown(&s.shown.relation), "seed {seed} at {} s", s.t);
                }
            });
        }
    });
}

/// A minute beyond the rule drops agreement and counts. Before the slow window counts a
/// 300 µs slew over a minute (5 ppm on it) is beyond the rule as it stands; once it counts
/// and the spread is measured, beyond the long window's widened bound as well, while the
/// slow window reads a fraction of it.
#[test]
fn a_minute_beyond_the_rule_drops_agreement_and_counts_in_either_regime() {
    each_seed(1..=4, |i| {
        let seed = i.div_ceil(2);
        let at = if i % 2 == 1 {
            3.0 * MINUTE
        } else {
            70.0 * MINUTE
        };
        let mut p = Pair::quiet(seed, 0.0, 4e-6);
        p.slew = Some((at, MINUTE, 300e-6));
        let mut before = None;
        p.run(0.0, at, |s| before = Some((s.shown.relation, s.slow)));
        assert_eq!(before.unwrap().0, PeerRelation::Agree, "{before:?}");
        assert_eq!(before.unwrap().1.is_some(), i % 2 == 0);
        let mut after = None;
        p.run(at, at + MINUTE + 5.0, |s| {
            after = Some((s.shown.relation, s.shown.counting));
        });
        let (relation, counting) = after.unwrap();
        assert_eq!(relation, PeerRelation::Measuring, "seed {seed} at {at}");
        assert_eq!(counting.unwrap().beyond, 1, "seed {seed} at {at}");
    });
}

/// A slew against a steady 3 ppm rate (1 ms over a minute, either sign) does not hide it past
/// the hold. Before the slow window counts, on a pair apart from the start (own lines split),
/// the minutes reach *not locked* once the slewed minute has rolled out of ten. Once it
/// counts, on a rate that appears after (own lines silent), the slow window holds it from when
/// its fit reads the rate past the rule, and the slew, though it takes the fit under the rule
/// for minutes, does not end that. Never shown agreeing once held.
#[test]
fn an_opposing_slew_does_not_hide_a_steady_rate_in_either_regime() {
    each_seed(1..=4, |i| {
        let seed = i.div_ceil(2);
        for by in [1e-3, -1e-3] {
            let (mut p, at, end) = if i % 2 == 1 {
                let at = 5.0 * MINUTE;
                (
                    Pair::quiet(seed, 3.0, 4e-6).split(),
                    at,
                    at + MINUTE + HELD_S,
                )
            } else {
                let onset = SLOW_S + 100.0;
                let mut p = Pair::quiet(seed, 0.0, 4e-6);
                p.step = Some((onset, 3.0));
                let at = onset + reads_past(3.0, 2.0, SLOW_S).unwrap() + 30.0;
                (p, at, at + MINUTE + SLOW_S + 5.0)
            };
            p.slew = Some((at, MINUTE, by));
            let mut held = false;
            let mut last = None;
            p.run(0.0, end, |s| {
                held |= slow_shown(&s.shown.relation) || (i % 2 == 1 && s.t > SLOW_S + 2.0);
                if held {
                    assert_ne!(s.shown.relation, PeerRelation::Agree, "at {} s", s.t);
                }
                last = Some(s.shown.relation);
            });
            assert!(cross_rate(&last.unwrap()), "seed {seed}, {by}: {last:?}");
            if i % 2 == 0 {
                assert!(slow_shown(&last.unwrap()), "seed {seed}, {by}: {last:?}");
            }
        }
    });
}
