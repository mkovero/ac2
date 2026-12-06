//! The slow hold through the watch: what ends it, what it stands through, and what clears it.

#![allow(clippy::unwrap_used)]

use ac2_proto::model::{CantTellReason, PeerRelation};
use ac2_proto::units::RigId;

use super::super::peer_clock::{BOUND_PPM, SLOW_S};
use super::super::standing_sim::{Pair, Second, each_seed};
use super::super::standing_verdict::ENTER_SHARE;
use super::SlowTurn;
use super::tests::{reads_past, slow_shown};

/// The onset this far into a run: the slow window counts, and the minutes' bounds, widened by
/// the start value of the spread, are well past the rates below.
const ONSET: f64 = 700.0;

/// A locked pair whose sample clocks come 3 ppm apart after the slow window counts, own lines
/// silent: the slow window holds it *not locked*; then the other rig's system time steps by
/// `by` s, which pulls the slow fit toward the rule for as long as the step crosses the
/// window. What was shown from the hold's start, and the least slow figure read meanwhile.
fn a_step_against_a_held_rate(seed: u64, by: f64) -> (Vec<Second>, f64) {
    let mut p = Pair::new(seed, 0.0);
    p.step = Some((ONSET, 3.0));
    let mut began = None;
    let mut t = 0.0;
    while began.is_none() {
        p.run(t, t + 1.0, |s| {
            if let Some(SlowTurn::Began(_)) = s.shown.slow_turned {
                began = Some(s.t);
            }
        });
        t += 1.0;
        assert!(t < ONSET + SLOW_S, "seed {seed}: never held");
    }
    p.slew = Some((t + 30.0, 1.0, by));
    let mut seen = Vec::new();
    let mut least = f64::INFINITY;
    p.run(t, t + 30.0 + 1.5 * SLOW_S, |s| {
        least = least.min(s.slow.unwrap_or(f64::INFINITY).abs());
        seen.push(s.clone());
    });
    (seen, least)
}

fn held_throughout(seed: u64, by: f64, seen: &[Second]) {
    for s in seen {
        assert!(
            slow_shown(&s.shown.relation),
            "seed {seed}, {by} s at {} s: {:?}, slow {:?}",
            s.t,
            s.shown.relation,
            s.slow
        );
        assert_eq!(
            s.shown.slow_turned, None,
            "seed {seed}, {by} s at {} s",
            s.t
        );
    }
}

/// A step of system time against a held rate takes the slow fit under the margin for minutes
/// on the same marks, which is no new evidence: the hold stands until a whole window reads
/// within, so not a second of agreement shows.
#[test]
fn a_step_of_system_time_against_a_held_rate_shows_no_agreement() {
    let runs = each_seed(1..=4, |i| {
        let (seed, by) = (i.div_ceil(2), if i % 2 == 0 { 1e-3 } else { -1e-3 });
        let (seen, least) = a_step_against_a_held_rate(seed, by);
        held_throughout(seed, by, &seen);
        least
    });
    // One sign is against the rate: the fit went well under the margin meanwhile.
    let least = runs.into_iter().fold(f64::INFINITY, f64::min);
    assert!(least < ENTER_SHARE * BOUND_PPM, "{least}");
}

#[test]
fn slow_steps_of_half_and_two_ms_against_a_held_rate_show_no_agreement() {
    each_seed(1..=16, |i| {
        let seed = (i - 1) / 4 + 1;
        let by = [0.5e-3, -0.5e-3, 2e-3, -2e-3][(i as usize - 1) % 4];
        let (seen, _) = a_step_against_a_held_rate(seed, by);
        held_throughout(seed, by, &seen);
    });
}

/// Rates just past the rule that appear after the slow window counts, own lines silent:
/// agreement shows until the slow fit, R·(3a² − 2a³) of a rate begun a share `a` of its span
/// ago, reaches the rule (about 520 s for 2.1 ppm, 465 s for 2.3), and *not locked* from then.
#[test]
fn rates_just_past_the_rule_that_appear_are_told_when_the_slow_fit_reaches_it() {
    // The fit's noise where it crosses the rule moves the time by tens of seconds at these
    // rates: its slope there is a few thousandths of a ppm a second (seen: 2.1 ppm −60 s to
    // +60 s, 2.3 ppm −35 s to +21 s about the formula on four seeds).
    const SLACK: f64 = 90.0;
    each_seed(1..=8, |i| {
        let (seed, r) = (i.div_ceil(2), if i % 2 == 0 { 2.1 } else { 2.3 });
        let by = reads_past(r, BOUND_PPM, SLOW_S).unwrap();
        let mut p = Pair::new(seed, 0.0);
        p.step = Some((ONSET, r));
        let mut agree_until = 0.0;
        p.run(0.0, ONSET + by + 300.0, |s| {
            let since = s.t - ONSET;
            if s.shown.relation == PeerRelation::Agree {
                agree_until = since;
            }
            if since > by + SLACK {
                assert!(slow_shown(&s.shown.relation), "{r} ppm at {since} s");
            }
        });
        assert!(
            (by - SLACK..=by + SLACK).contains(&agree_until),
            "seed {seed}, {r} ppm: agreement until {agree_until} s, formula {by} s"
        );
    });
}

/// A pair 3 ppm apart (own lines split, so neither tells it) held by the slow window.
fn held_pair(seed: u64) -> Pair {
    let mut p = Pair::quiet(seed, 3.0, 4e-6).split();
    p.run(0.0, SLOW_S + 60.0, |_| {});
    p
}

/// Five capture breaks in ten minutes, no mark lost: each costs the slow window's span up to
/// a point's step, which its margin keeps counting, so one regime throughout and one log line.
#[test]
fn capture_breaks_keep_the_slow_window_counting() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 3.0, 4e-6).split();
        p.breaks_at = (0..5).map(|k| 700.0 + 120.0 * f64::from(k)).collect();
        let mut turns = Vec::new();
        p.run(0.0, 1800.0, |s| {
            if s.t > SLOW_S + 2.0 {
                assert!(s.slow.is_some(), "seed {seed} at {} s", s.t);
                assert!(slow_shown(&s.shown.relation), "seed {seed} at {} s", s.t);
            }
            turns.extend(s.shown.slow_turned);
        });
        assert_eq!(turns.len(), 1, "seed {seed}: {turns:?}");
    });
}

/// A new run on either side lets go of the hold at once (logged once): the slow window starts
/// again with it, and until it counts the minutes judge by the rule as it stands, with no
/// agreement on a pair 3 ppm apart; once it counts, held again.
#[test]
fn a_new_run_lets_go_of_the_slow_hold_and_the_rule_judges_until_the_window_counts() {
    each_seed(1..=4, |i| {
        let (seed, ours) = (i.div_ceil(2), i % 2 == 0);
        let mut p = held_pair(seed);
        let t = SLOW_S + 60.0;
        if ours {
            p.reopen_ours(t);
        } else {
            p.reopen_theirs(t);
        }
        let mut turns = Vec::new();
        p.run(t, t + SLOW_S + 60.0, |s| {
            turns.extend(s.shown.slow_turned.map(|x| (s.t - t, x)));
            let since = s.t - t;
            assert_ne!(s.shown.relation, PeerRelation::Agree, "at {since} s");
            if turns.is_empty() {
                // The new run is seen with its first marks paired.
                return;
            }
            if since < SLOW_S - 2.0 {
                assert!(s.slow.is_none(), "at {since} s");
                assert!(!slow_shown(&s.shown.relation), "at {since} s");
                assert_eq!(s.shown.feed.minute_ppm(), BOUND_PPM, "at {since} s");
            } else if since > SLOW_S + 2.0 {
                assert!(slow_shown(&s.shown.relation), "at {since} s");
            }
        });
        assert!(
            matches!(turns[..], [(_, SlowTurn::NewRun), (_, SlowTurn::Began(_))]),
            "seed {seed}, ours {ours}: {turns:?}"
        );
        assert!(turns[0].0 < 2.0);
    });
}

/// Evidence that stops says nothing: through marks lost for half a minute (the windows break,
/// the slow window stops counting until the hole has left it), for a minute and a half (a new
/// count of minutes, not a new run), and through a spell the judge cannot tell from (the slow
/// window unread until a whole window after it), what is missing or untold shows as it is,
/// never agreement, and the hold beneath shows again from the first report the judge can
/// tell from, with no log turn across it.
#[test]
fn the_slow_hold_stands_beneath_holes_and_spells_the_judge_cannot_tell_from() {
    each_seed(1..=6, |i| {
        let seed = i.div_ceil(3);
        let mut p = held_pair(seed);
        let t = SLOW_S + 60.0;
        let back = t + 90.0;
        let why = if i % 3 == 2 {
            CantTellReason::SystemClockUnsynced { rig: RigId(2) }
        } else {
            CantTellReason::NoMarks
        };
        let mut untold = 0;
        let mut check = |s: &Second| {
            if let PeerRelation::CantTell { reason } = s.judged {
                assert_eq!(reason, why, "seed {seed}, case {i} at {} s", s.t);
                assert_eq!(
                    s.shown.relation, s.judged,
                    "seed {seed}, case {i} at {} s",
                    s.t
                );
                untold += 1;
            } else {
                assert!(
                    slow_shown(&s.shown.relation),
                    "seed {seed}, case {i} at {} s: {:?}",
                    s.t,
                    s.shown.relation
                );
            }
            assert_eq!(s.shown.slow_turned, None, "seed {seed} at {} s", s.t);
        };
        match i % 3 {
            0 => {
                p.idle(t, t + 30.0, &mut check);
                p.run(t + 30.0, back + SLOW_S + 60.0, &mut check);
            }
            1 => {
                p.idle(t, back, &mut check);
                p.run(back, back + SLOW_S + 60.0, &mut check);
            }
            _ => {
                p.unsynced = Some((t, back));
                let mut slow_from = None;
                p.run(t, back + SLOW_S + 60.0, |s| {
                    check(s);
                    if s.t >= back && s.shown.feed.slow().is_some() {
                        slow_from.get_or_insert(s.t);
                    }
                });
                let from = slow_from.unwrap() - back;
                assert!((SLOW_S - 2.0..SLOW_S + 2.0).contains(&from), "{from}");
            }
        }
        // The spell showed as itself for most of its length.
        let spell = if i % 3 == 0 { 30 } else { 90 };
        assert!(
            untold + 3 >= spell,
            "seed {seed}, case {i}: {untold} of {spell}"
        );
    });
}
