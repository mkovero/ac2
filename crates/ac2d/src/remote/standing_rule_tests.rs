//! The rule a standing entry shows, through the real feed and watch: the regime and its
//! reason, the bounds the judge read by, a count's own bounds, the slow hold's time, and a
//! steady pair's entry holding still.

#![allow(clippy::unwrap_used)]

use ac2_proto::model::{CantTellReason, PeerRelation, StampSpread};

use super::super::peer_clock::{BOUND_PPM, SHORT_BOUND_PPM, SLOW_S};
use super::super::standing_sim::{HOUR, Pair, Second, each_seed};
use super::super::standing_slow::SlowTurn;
use super::*;

fn rule_of(s: &Second) -> CrossRule {
    s.shown
        .rule
        .unwrap_or_else(|| panic!("no rule at {} s", s.t))
}

fn plain(r: &CrossRule) -> bool {
    r.short == window(40.0, SHORT_BOUND_PPM)
        && r.long == window(60.0, BOUND_PPM)
        && r.slow.is_none()
}

/// Until the slow window counts, the rule unwidened for the window still filling; from then
/// on, the bounds the judge read by at that very report, to tenths, and the slow window at the
/// rule. The spread is the start value, not measured, the first hour.
#[test]
fn the_rule_is_plain_while_the_slow_window_fills_then_the_judges_widened_bounds() {
    each_seed(1..=2, |seed| {
        let mut p = Pair::new(seed, 0.2);
        let (mut strict, mut widened) = (0, 0);
        p.run(0.0, 1500.0, |s| {
            // The first report may come before a mark has fed the windows: no rule yet.
            if s.t < 1.0 {
                return;
            }
            let r = rule_of(s);
            assert_eq!(
                r.spread,
                StampSpread::NotMeasured {
                    taken: Seconds(150e-6)
                },
                "{} s",
                s.t
            );
            assert_eq!(r.slow_held, None);
            if s.shown.feed.slow_counts() {
                widened += 1;
                assert_eq!(r.strict, None, "{} s", s.t);
                assert_eq!(r.short.bound_ppm, tenths(s.bounds.short_ppm), "{} s", s.t);
                assert_eq!(r.long.bound_ppm, tenths(s.bounds.long_ppm), "{} s", s.t);
                assert!(r.long.bound_ppm > BOUND_PPM + 1.0, "{r:?}");
                assert_eq!(r.slow, Some(window(SLOW_S, BOUND_PPM)));
            } else {
                strict += 1;
                assert!(s.t < SLOW_S + 30.0, "{} s", s.t);
                assert_eq!(r.strict, Some(StrictReason::SlowFilling), "{} s", s.t);
                assert!(plain(&r), "{} s: {r:?}", s.t);
            }
        });
        assert!(strict > 500 && widened > 800, "{strict} {widened}");
    });
}

/// After a spell the judge could not tell from (the other rig's system clock unsynced for
/// 30 s), the slow window, still full of marks, is withheld for a window: the plain rule for
/// that reason, then the widened one again.
#[test]
fn the_rule_is_plain_for_a_window_after_the_clocks_could_not_be_read() {
    let mut p = Pair::new(3, 0.2);
    p.unsynced = Some((900.0, 930.0));
    let end = 930.0;
    p.run(0.0, 2000.0, |s| {
        let r = rule_of(s);
        if (700.0..899.0).contains(&s.t) || s.t > end + SLOW_S + 10.0 {
            assert_eq!(r.strict, None, "{} s", s.t);
        }
        if (end + 2.0..end + SLOW_S - 10.0).contains(&s.t) {
            assert_eq!(r.strict, Some(StrictReason::AfterCantTell), "{} s", s.t);
            assert!(plain(&r), "{} s: {r:?}", s.t);
        }
        if (901.0..929.0).contains(&s.t) {
            assert!(matches!(
                s.shown.relation,
                PeerRelation::CantTell {
                    reason: CantTellReason::SystemClockUnsynced { .. }
                }
            ));
        }
    });
}

/// A rate of 3 ppm that appears while the slow window fills begins a count by the rule
/// unwidened, and the count keeps 2.0 / 1.8 ppm after the window counts and the rule widens,
/// until the slow window reads the rate and holds the relation.
#[test]
fn a_count_begun_by_the_plain_rule_keeps_its_bounds_after_the_rule_widens() {
    each_seed(1..=2, |seed| {
        let mut p = Pair::new(seed, 0.0);
        p.step = Some((500.0, 3.0));
        let (mut kept, mut begun) = (0, false);
        p.run(0.0, 1000.0, |s| {
            // The first report may come before a mark has fed the windows: no rule yet.
            if s.t < 1.0 {
                return;
            }
            let r = rule_of(s);
            let Some(c) = s.shown.counting else {
                return;
            };
            begun |= r.strict.is_some();
            assert!(begun, "seed {seed}: a count at {} s", s.t);
            assert_eq!((c.bound_ppm, c.enter_ppm), (2.0, 1.8), "{} s", s.t);
            if r.strict.is_none() {
                assert!(r.long.bound_ppm > BOUND_PPM + 1.0, "{r:?}");
                kept += 1;
            }
        });
        assert!(kept > 120, "seed {seed}: {kept}");
    });
}

/// A count begun under the widened rule carries that rule's bound, to tenths, and its margin.
#[test]
fn a_count_carries_its_bounds_to_tenths() {
    let c = count(1, 2, 8.3449);
    assert_eq!((c.bound_ppm, c.enter_ppm, c.needed), (8.3, 7.5, 10));
    let c = count(1, 1, BOUND_PPM);
    assert_eq!((c.bound_ppm, c.enter_ppm), (2.0, 1.8));
}

/// A rate wandering across the rule on the slow window: `slow_held` is set exactly while the
/// slow window holds the relation, at the time it began, and cleared when it lets go.
#[test]
fn the_slow_hold_is_shown_with_its_start_and_cleared_when_it_lets_go() {
    let mut p = Pair::quiet(1, 1.95, 4e-6).split();
    p.wander = Some((0.25, 1200.0));
    let (mut began, mut ended) = (None::<f64>, 0);
    let mut since = None;
    p.run(0.0, 2.5 * HOUR, |s| {
        match s.shown.slow_turned {
            Some(SlowTurn::Began(_)) => began = Some(s.t),
            Some(SlowTurn::Ended(_)) => {
                began = None;
                ended += 1;
            }
            _ => {}
        }
        let held = rule_of(s).slow_held;
        assert_eq!(held.is_some(), began.is_some(), "{} s", s.t);
        match (held, began) {
            (Some(h), Some(b)) => {
                // This rig's wall time when it began; the same every report of the hold.
                let at = WallNs(1_790_000_000_000_000_000 + (b * 1e9) as u64);
                assert!(h.0.abs_diff(at.0) <= 2_000_000_000, "{} s: {h:?}", s.t);
                assert_eq!(*since.get_or_insert(h), h, "{} s", s.t);
            }
            _ => since = None,
        }
    });
    assert!(ended >= 1, "{ended}");
}

/// A steady pair, once its spread is measured: an hour of reports moves nothing the entry
/// publishes but the minutes' figure (relation, count, rule, the marks' time).
#[test]
fn a_steady_pair_republishes_nothing_for_an_hour() {
    each_seed(1..=2, |seed| {
        let mut p = Pair::new(seed, 0.3);
        p.run(0.0, 2.0 * HOUR, |_| {});
        let mut first = None;
        let mut changes = Vec::new();
        p.run(2.0 * HOUR, 3.0 * HOUR, |s| {
            let now = (
                s.shown.relation,
                s.shown.counting,
                s.shown.rule,
                s.shown.marks_since,
            );
            match &first {
                None => first = Some(now),
                Some(f) if *f != now => changes.push((s.t, now)),
                Some(_) => {}
            }
        });
        let (relation, counting, rule, since) = first.unwrap();
        assert_eq!(relation, PeerRelation::Agree);
        assert_eq!(counting, None);
        let rule = rule.unwrap();
        assert!(
            matches!(rule.spread, StampSpread::Measured { .. }),
            "{rule:?}"
        );
        assert_eq!(rule.strict, None);
        assert!(since.is_some());
        assert!(
            changes.is_empty(),
            "seed {seed}: {:?}",
            &changes[..changes.len().min(3)]
        );
    });
}

/// A peer whose stream turns to another nominal rate once the slow window spans its length:
/// its marks feed no window from then on, and no rule is shown, not a plain rule beside
/// windows nothing feeds.
#[test]
fn no_rule_while_a_full_slow_window_is_fed_no_marks() {
    let mut p = Pair::new(1, 0.2);
    let turn = SLOW_S + 120.0;
    p.other_rate_from = Some((turn, 96_000));
    let mut shown = 0;
    p.run(0.0, turn + 30.0, |s| {
        if (1.0..turn).contains(&s.t) {
            assert!(s.shown.rule.is_some(), "{} s", s.t);
        } else if s.t > turn + 1.0 {
            assert_eq!(
                s.shown.rule, None,
                "{} s: {:?} {:?}",
                s.t, s.shown.feed, s.shown.relation
            );
            shown += 1;
        }
    });
    assert!(shown > 20, "{shown}");
}
