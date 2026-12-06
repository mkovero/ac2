#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_core::stamp_spread::rate_bound_ppm;
use ac2_proto::model::{NotLockedReason, PeerRelation};

use super::super::peer_clock::{BOUND_PPM, LONG_S, SLOW_S};
use super::super::standing_sim::{HOUR, Pair, Second, cross_rate, each_seed, not_locked};
use super::not_locked as not_locked_at;
use super::*;

/// The slow window's figure is shown, so the minutes' hold is not.
pub(super) fn slow_shown(r: &PeerRelation) -> bool {
    matches!(
        r,
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate { over, .. }
        } if over.0 == SLOW_S
    )
}

/// The seconds after its onset that a window of `span` s reads a rate `r` past `bound`: a
/// rate that began a share `a` of the span ago reads r·(3a² − 2a³) on a least-squares fit.
pub(super) fn reads_past(r: f64, bound: f64, span: f64) -> Option<f64> {
    (1..=span as u32).map(f64::from).find(|t| {
        let a = t / span;
        r.abs() * (3.0 * a * a - 2.0 * a * a * a) > bound
    })
}

/// An unlocked pair 3 or 5 ppm apart, its marks swinging 100 µs for 30 s hourly: never shown
/// agreeing, not in the first hour, and not after either rig's stream reopens. Until the slow
/// window counts, a window beyond the rule as it stands is not agreement and the minutes are
/// judged by that rule; once it counts (ten minutes after the marks start), its figure tells
/// both, *not locked* every second from then on.
#[test]
fn the_slow_window_tells_3_and_5_ppm_on_swinging_marks() {
    each_seed(1..=4, |seed| {
        for ppm in [3.0, -5.0] {
            let mut p = Pair::new(seed, ppm).swinging(100e-6, 30.0);
            let check = |s: &Second, since: f64| {
                assert_ne!(
                    s.shown.relation,
                    PeerRelation::Agree,
                    "seed {seed}, {ppm} ppm, {} s on",
                    s.t - since
                );
                if s.t - since > SLOW_S + 2.0 {
                    assert!(
                        slow_shown(&s.shown.relation),
                        "seed {seed}, {ppm} ppm, {} s on: {:?}",
                        s.t - since,
                        s.shown.relation
                    );
                }
            };
            p.run(0.0, HOUR, |s| check(s, 0.0));
            let t = HOUR + 30.0;
            p.reopen_theirs(t);
            p.run(t, t + 900.0, |s| check(s, t));
            let t = t + 930.0;
            p.reopen_ours(t);
            p.run(t, t + 900.0, |s| check(s, t));
        }
    });
}

/// A pair 2.3 or 2.5 ppm apart, inside every widened minute bound, its own lines split about
/// the rate so neither reads past the rule: told by the slow window by the rule as it stands,
/// on a quiet relation and on ones whose marks swing 100 and 144 µs, while the spread is the
/// start value (the first hour) and once it is measured. *Not locked* every second from the
/// slow window's ten minutes on.
#[test]
fn slow_a_pair_just_past_the_rule_is_told_by_the_slow_window() {
    let cases = [
        (2.3, 0.0),
        (2.3, 100e-6),
        (2.3, 144e-6),
        (2.5, 0.0),
        (2.5, 100e-6),
        (2.5, 144e-6),
    ];
    // Each case on four seeds.
    each_seed(0..=23, |i| {
        let (ppm, level) = cases[i as usize % 6];
        let seed = i / 6 + 1;
        let p = if level == 0.0 {
            Pair::quiet(seed, ppm, 4e-6)
        } else {
            Pair::new(seed, ppm).swinging(level, 30.0)
        };
        let mut p = p.split();
        let mut measured = false;
        p.run(0.0, 1.5 * HOUR, |s| {
            measured |= s.spread.measured;
            if s.t > SLOW_S + 2.0 {
                assert!(
                    slow_shown(&s.shown.relation),
                    "seed {seed}, {ppm} ppm, {level} s at {} s: {:?}",
                    s.t,
                    s.shown.relation
                );
            }
        });
        assert!(measured);
    });
}

/// A quiet pair held *not locked* at 2.5 ppm, its marks swinging 144 µs hourly: the swings
/// widen the minutes' bounds for the day the spread remembers them, never the slow window's,
/// so the verdict stands through the swings and the day after.
#[test]
fn slow_a_pair_held_not_locked_stays_so_through_swings_and_the_day_after() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 2.5, 4e-6).swinging(144e-6, 30.0).split();
        p.run(0.0, 26.0 * HOUR, |s| {
            if s.t > SLOW_S + 2.0 {
                assert!(
                    slow_shown(&s.shown.relation),
                    "seed {seed} at {} s: {:?}",
                    s.t,
                    s.shown.relation
                );
            }
        });
    });
}

/// Rates that appear on a locked pair whose marks swing 100 µs hourly (none in the minutes
/// after the onset), with neither rig's own line moving: agreement goes and *not locked*
/// shows by the time the slow window's fit reads the rate past the rule (see
/// [`reads_past`]), or sooner where the widened minutes read it past theirs, and stays. While
/// it shows, its figure moves only by whole steps of [`FIGURE_STEP`]. Past the widened minutes'
/// bound (12 ppm), agreement goes at the close of the minute the onset fell in.
#[test]
fn rates_that_appear_on_a_swinging_locked_pair_are_told_by_the_slow_window() {
    each_seed(1..=4, |seed| {
        for r in [3.5, 5.0, 12.0] {
            let at = 1.2 * HOUR;
            let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
            p.step = Some((at, r));
            p.swing_from(at + 1000.0);
            let mut agree_until = 0.0;
            let mut figures = Vec::new();
            let slow_by = reads_past(r, BOUND_PPM, SLOW_S).unwrap();
            p.run(0.0, at + 900.0, |s| {
                let since = s.t - at;
                if s.shown.relation == PeerRelation::Agree {
                    agree_until = since;
                }
                if since > slow_by + 20.0 {
                    assert!(
                        slow_shown(&s.shown.relation),
                        "seed {seed}, {r} ppm, {since} s after: {:?}",
                        s.shown.relation
                    );
                    if figures.last() != Some(&s.shown.ppm) {
                        figures.push(s.shown.ppm);
                    }
                }
            });
            if r < 10.0 {
                // Twenty seconds for the fit's noise where it crosses the rule.
                assert!(agree_until > slow_by - 20.0 && agree_until <= slow_by + 20.0);
            } else {
                // Past the minutes' widened bound: the close of the minute the onset fell in.
                assert!(
                    agree_until > 0.0 && agree_until <= LONG_S + 1.0,
                    "{agree_until}"
                );
            }
            let moves = ((r - BOUND_PPM) / FIGURE_STEP).ceil() as usize + 1;
            assert!(figures.len() <= moves, "seed {seed}, {r}: {figures:?}");
        }
    });
}

/// A rate that appears on one rig only moves that rig's own line with it: the judge reads
/// the line beyond the rule at once, the next minute to close counts it and agreement goes,
/// before the slow window tells the cross rate.
#[test]
fn a_rate_on_one_rig_is_told_by_its_own_line_at_the_next_close() {
    each_seed(1..=4, |seed| {
        for r in [3.5, 5.0] {
            // Half a minute into a minute.
            let at = 1.2 * HOUR + 30.0;
            let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
            p.step = Some((at, r));
            p.own_follows = true;
            p.swing_from(at + 1000.0);
            let mut agree_until = 0.0;
            p.run(0.0, at + 600.0, |s| {
                let since = s.t - at;
                if since > 1.0 && !slow_shown(&s.judged) {
                    assert!(
                        matches!(
                            s.judged,
                            PeerRelation::NotLocked {
                                reason: NotLockedReason::OwnClock { .. }
                            }
                        ),
                        "seed {seed}, {r} ppm, {since} s after: {:?}",
                        s.judged
                    );
                }
                if s.shown.relation == PeerRelation::Agree {
                    agree_until = since;
                }
            });
            assert!(agree_until <= 31.0, "seed {seed}, {r}: {agree_until}");
        }
    });
}

/// A pair whose rate wanders 1.7–2.2 ppm over half an hour or twenty minutes: the slow window
/// goes beyond the rule and comes back. Shown *not locked* every second it reads beyond and
/// until a whole window has read within; agreement only after that. Each begin and end is
/// logged once, with figure and bound, and an end never comes sooner than a window after the
/// window last read beyond.
#[test]
fn a_rate_wandering_across_the_rule_on_the_slow_window_is_not_locked_while_and_after_beyond() {
    each_seed(1..=4, |i| {
        let (seed, period) = (i.div_ceil(2), if i % 2 == 0 { 1200.0 } else { 1800.0 });
        let mut p = Pair::quiet(seed, 1.95, 4e-6).split();
        p.wander = Some((0.25, period));
        let (mut beyond_at, mut turns) = (None, Vec::new());
        p.run(0.0, 2.5 * HOUR, |s| {
            if s.slow.is_some_and(|x| x.abs() > BOUND_PPM + 0.005) {
                beyond_at = Some(s.t);
            }
            if let Some(t) = s.shown.slow_turned {
                let text = t.text();
                assert!(
                    text.contains(&format!("over {SLOW_S:.0} s (bound ±{BOUND_PPM:.2}")),
                    "{text}"
                );
                turns.push((s.t, t));
            }
            let held = matches!(turns.last(), Some((_, SlowTurn::Began(_))));
            assert_eq!(
                slow_shown(&s.shown.relation),
                held,
                "{period} s at {} s",
                s.t
            );
            if let Some(b) = beyond_at
                && s.t - b < SLOW_S
            {
                assert!(held, "{period} s at {} s, beyond at {b} s", s.t);
            }
        });
        // Begins and ends alternate, at least a window apart.
        assert!(turns.len() >= 2, "{period} s: {turns:?}");
        for w in turns.windows(2) {
            assert_ne!(
                std::mem::discriminant(&w[0].1),
                std::mem::discriminant(&w[1].1)
            );
            if matches!(w[1].1, SlowTurn::Ended(_)) {
                assert!(w[1].0 - w[0].0 >= SLOW_S, "{period} s: {turns:?}");
            }
        }
    });
}

/// The slow hold's own steps: it begins past the rule on the figure as the judge compares it,
/// holds its figure until it moves by more than [`FIGURE_STEP`], and lets go only after
/// [`LEAVE_AFTER`] of reports within the rule. A report beyond, or one in which the window does
/// not count, starts that time again without letting go; one that only carries no figure
/// while the window counts leaves it running. Only a new run lets go at once.
#[test]
fn the_slow_hold_lets_go_after_over_a_whole_window_within() {
    let mut h = SlowHold::default();
    let at = Duration::from_secs;
    let fig = |p: f64| Some((p, SLOW_S));
    let w = LEAVE_AFTER.as_secs();
    assert_eq!(h.step(fig(2.0), true, at(0)), None);
    // Past the rule as the judge reads it, though it shows as 2.00.
    assert_eq!(h.step(fig(2.003), true, at(1)), Some(SlowTurn::Began(2.0)));
    assert_eq!(h.step(fig(2.9), true, at(2)), None);
    assert_eq!(h.figure(), Some(2.0));
    assert_eq!(h.step(fig(3.5), true, at(3)), None);
    assert_eq!(h.figure(), Some(3.5));
    for (from, cut) in [(4, (fig(2.01), true)), (4 + w, (None, false))] {
        for s in from..from + w - 1 {
            assert_eq!(h.step(fig(1.0), true, at(s)), None, "{s}");
        }
        assert_eq!(h.step(cut.0, cut.1, at(from + w - 1)), None);
    }
    let from = 4 + 2 * w;
    for s in from..from + w {
        // Seconds unread while the window counts do not start the time again.
        let read = if s % 100 == 0 { None } else { fig(1.0) };
        assert_eq!(h.step(read, true, at(s)), None, "{s}");
        assert_eq!(h.over(PeerRelation::Agree), not_locked_at(1.0), "{s}");
    }
    assert_eq!(
        h.step(fig(1.0), true, at(from + w)),
        Some(SlowTurn::Ended(1.0))
    );
    assert_eq!(h.over(PeerRelation::Agree), PeerRelation::Agree);
    assert_eq!(h.restart(), None);
    h.step(fig(-2.5), true, at(from + w + 1));
    assert_eq!(h.restart(), Some(SlowTurn::NewRun));
    assert_eq!(h.figure(), None);
}

/// What the slow hold shows over: the minutes' cross-rate readings, but not one rig's own
/// line beyond the rule, nor evidence missing or untold.
#[test]
fn the_slow_hold_shows_over_the_minutes_cross_rate_only() {
    let mut h = SlowHold::default();
    h.step(Some((3.0, SLOW_S)), true, Duration::ZERO);
    let own = PeerRelation::NotLocked {
        reason: NotLockedReason::OwnClock {
            rig: ac2_proto::units::RigId(2),
            ppm: 2.5,
        },
    };
    let minutes_rate = PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 3.0,
            over: ac2_proto::units::Seconds(LONG_S),
        },
    };
    let breaking = PeerRelation::CantTell {
        reason: ac2_proto::model::CantTellReason::MarksKeepBreaking,
    };
    for shown_as_is in [own, breaking] {
        assert_eq!(h.over(shown_as_is), shown_as_is);
    }
    for replaced in [PeerRelation::Agree, PeerRelation::Measuring, minutes_rate] {
        assert_eq!(h.over(replaced), not_locked_at(3.0));
    }
}

/// A locked pair whose marks swing 100 µs for 30 s hourly, an hour and a few minutes in, then
/// ten seconds of marks missing, and a stream reopened ten minutes later (the other rig's,
/// or this rig's with `ours`): the hole keeps the spread, the reopen starts it again with
/// the line. `swing_after`: the hour's swing that many seconds after the reopen, else none
/// near it. What was shown, from the reopen on.
fn reopened(seed: u64, swing_after: Option<f64>, ours: bool) -> Vec<(f64, PeerRelation)> {
    let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
    let t1 = 1.1 * HOUR;
    let t2 = t1 + 600.0;
    let mut kept = None;
    p.run(0.0, t1, |s| kept = Some(s.spread));
    assert!(kept.unwrap().measured);
    // This hour's swing: when asked, else at its start, long gone.
    p.swing_from(swing_after.map_or(HOUR, |a| t2 + a));
    p.run(t1 + 10.0, t2, |s| {
        assert!(!cross_rate(&s.judged), "seed {seed} at {} s", s.t);
        assert!(s.spread.measured, "seed {seed} at {} s", s.t);
    });
    if ours {
        p.reopen_ours(t2);
    } else {
        p.reopen_theirs(t2);
    }
    let mut shown = Vec::new();
    p.run(t2, t2 + 900.0, |s| {
        assert!(!cross_rate(&s.judged), "seed {seed} at {} s", s.t);
        assert!(!s.spread.measured, "seed {seed} at {} s", s.t);
        shown.push((s.t - t2, s.shown.relation));
    });
    shown
}

/// When agreement is first shown after the reopen, and every second without it after that.
fn agreement(shown: &[(f64, PeerRelation)]) -> (f64, Vec<f64>) {
    let from = shown
        .iter()
        .find(|(_, r)| *r == PeerRelation::Agree)
        .unwrap()
        .0;
    let lost = shown
        .iter()
        .filter(|(t, r)| *t > from && *r != PeerRelation::Agree)
        .map(|(t, _)| *t)
        .collect();
    (from, lost)
}

/// With no swing in the minutes after a reopen, agreement comes back once the windows refill
/// and stays: the windows within the rule as it stands need no slow window.
#[test]
fn agreement_returns_within_two_minutes_of_a_reopen() {
    each_seed(1..=4, |i| {
        let (seed, ours) = (i.div_ceil(2), i % 2 == 0);
        let (from, lost) = agreement(&reopened(seed, None, ours));
        assert!(from < 120.0, "seed {seed}, ours {ours}: from {from} s");
        assert!(
            lost.is_empty(),
            "seed {seed}, ours {ours}: lost at {lost:?}"
        );
    });
}

/// A swing three minutes after a reopen, before the slow window counts, takes agreement away
/// once: the evidence that would excuse it does not exist yet. It is shown measuring from the
/// close of the minute the swing fell in until two settled minutes have ended the count it
/// began, and agreeing again after.
#[test]
fn a_swing_soon_after_a_reopen_takes_agreement_away_for_that_swing_only() {
    each_seed(1..=4, |i| {
        let (seed, ours) = (i.div_ceil(2), i % 2 == 0);
        let (from, lost) = agreement(&reopened(seed, Some(180.0), ours));
        assert!(from < 120.0, "seed {seed}: agreement from {from} s");
        // Lost on every run: judged by the bounds the start value of the spread widens, the
        // minute holding the swing would be within on some.
        assert!(!lost.is_empty(), "seed {seed}, ours {ours}: never lost");
        assert!(
            lost.iter()
                .all(|t| (180.0..180.0 + 30.0 + 3.0 * LONG_S).contains(t)),
            "seed {seed}, ours {ours}: lost {:?}",
            (lost.first(), lost.last())
        );
    });
}

/// Rates well past the minutes' widened bounds on swinging marks, 9 ppm on 100 µs swings and
/// 12 ppm on 144 µs: never shown agreeing; *not locked* by the slow window from its ten
/// minutes on, every second.
#[test]
fn an_unlocked_pair_on_swinging_marks_is_not_locked_from_the_slow_windows_ten_minutes() {
    each_seed(1..=4, |i| {
        let seed = i.div_ceil(2);
        let (ppm, level) = if i % 2 == 0 {
            (9.0, 100e-6)
        } else {
            (-12.0, 144e-6)
        };
        let mut p = Pair::new(seed, ppm).swinging(level, 30.0);
        p.run(0.0, 2.0 * HOUR, |s| {
            assert_ne!(s.shown.relation, PeerRelation::Agree, "{ppm} at {} s", s.t);
            if s.t > SLOW_S + 2.0 {
                assert!(
                    not_locked(&s.shown.relation),
                    "{ppm} at {} s: {:?}",
                    s.t,
                    s.shown.relation
                );
            }
        });
    });
}

/// A quiet relation, marks scattering 4 µs a second about their course: the spread reads a
/// few times that, the bounds stay near the rule, and 5 ppm is *not locked* from the slow
/// window's ten minutes on.
#[test]
fn a_quiet_relation_keeps_bounds_near_the_rule_and_tells_5_ppm() {
    each_seed(1..=4, |seed| {
        let white = 4e-6;
        let mut p = Pair::quiet(seed, 5.0, white);
        let mut last = None;
        p.run(0.0, 1.2 * HOUR, |s| {
            if s.t > SLOW_S + 2.0 {
                assert!(not_locked(&s.shown.relation), "seed {seed} at {} s", s.t);
            }
            last = Some((s.spread, s.bounds));
        });
        let (spread, bounds) = last.unwrap();
        assert!(spread.measured, "{spread:?}");
        assert!(
            (2.0 * white..8.0 * white).contains(&spread.long_s),
            "{spread:?}"
        );
        assert!(
            bounds.long_ppm <= rate_bound_ppm(BOUND_PPM, 8.0 * white, LONG_S),
            "{bounds:?}"
        );
    });
}

/// A slew of a quiet pair's system clock, 100 µs moved over one minute as chrony corrects an
/// offset: the minutes read it as under 2 ppm and the slow window as a fraction of that, so
/// the relation stays agreeing and nothing calls it a rate.
#[test]
fn a_slew_on_a_quiet_locked_pair_is_not_a_rate() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 0.0, 4e-6);
        let at = 0.5 * HOUR;
        p.slew = Some((at, 60.0, 100e-6));
        p.run(0.0, HOUR, |s| {
            assert!(
                !cross_rate(&s.judged),
                "seed {seed} at {} s: {:?}",
                s.t,
                s.slow
            );
            if s.t > SLOW_S + 180.0 {
                assert_eq!(
                    s.shown.relation,
                    PeerRelation::Agree,
                    "seed {seed} at {} s",
                    s.t
                );
            }
            if s.t > at + SLOW_S {
                assert!(s.slow.unwrap().abs() < 0.5, "seed {seed}: {:?}", s.slow);
            }
        });
    });
}

/// The safety net under every cross-rig bound: an interface 5 ppm off its own host's system
/// clock is *not locked* by its own line, however wide the swings make the cross-rig bounds
/// (with none between the rigs' sample clocks themselves).
#[test]
fn an_interface_off_its_own_system_clock_is_not_locked_whatever_the_cross_bounds() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::new(seed, 0.0).swinging(144e-6, 30.0);
        p.own_ppm = 5.0;
        let mut own = None;
        p.run(0.0, 1800.0, |s| {
            let reason = match s.judged {
                PeerRelation::NotLocked { reason } => Some(reason),
                _ => None,
            };
            if s.t > 61.0 {
                assert!(
                    matches!(reason, Some(NotLockedReason::OwnClock { .. })),
                    "seed {seed} at {} s: {:?}",
                    s.t,
                    s.judged
                );
            }
            if let PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock { .. },
            } = s.shown.relation
            {
                own.get_or_insert(s.t);
            }
        });
        // The lines are judged by the ten-minute rule, unwidened.
        assert!(own.unwrap() < 900.0, "seed {seed}: {own:?}");
    });
}
