//! The slow hold through the watch: what ends it, what it stands through, and what clears it.

#![allow(clippy::unwrap_used)]

use ac2_proto::model::{CantTellReason, NotLockedReason, PeerRelation};
use ac2_proto::units::RigId;

use super::super::peer_clock::{BOUND_PPM, LONG_S, SLOW_S};
use super::super::standing_sim::{Pair, Second, each_seed, not_locked};
use super::super::standing_verdict::ENTER_SHARE;
use super::tests::{reads_past, slow_shown};
use super::{LEAVE_AFTER, SlowTurn};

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

/// Eight capture breaks in ten minutes, off the slow window's point grid, no mark lost: each
/// costs the slow window's span up to a point's step, which its margin keeps counting, so one
/// regime throughout and one log line.
#[test]
fn capture_breaks_keep_the_slow_window_counting() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 3.0, 4e-6).split();
        p.breaks_at = (0..8).map(|k| 700.37 + 73.1 * f64::from(k)).collect();
        let mut turns = Vec::new();
        p.run(0.0, 1800.0, |s| {
            if s.t > SLOW_S + 2.0 {
                assert!(
                    s.slow.is_some(),
                    "seed {seed} at {} s: {:?}",
                    s.t,
                    s.shown.feed
                );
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
                // The minutes count 3 ppm by the rule as it stands (widened by the start value
                // of the spread they would not) to their own verdict.
                let verdict = matches!(
                    s.shown.relation,
                    PeerRelation::NotLocked {
                        reason: NotLockedReason::CrossRate { over, .. }
                    } if over.0 == LONG_S
                );
                assert!(
                    verdict || s.shown.relation == PeerRelation::Measuring,
                    "at {since} s: {:?}",
                    s.shown.relation
                );
                if since > 2.0 * LONG_S && !verdict {
                    assert!(
                        s.shown.counting.is_some_and(|c| c.beyond > 0),
                        "at {since} s: {:?}",
                        s.shown.counting
                    );
                }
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
            CantTellReason::SystemClockUnsynced {
                rig: RigId(2),
                why: ac2_proto::model::NotCorrectedWhy::Unsynchronised,
            }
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

/// A one-second link drop every five minutes on a quiet pair.
fn drops(p: &mut Pair, from: f64, to: f64) {
    let mut t = from;
    while t < to {
        p.link_down.push((t, t + 1.0));
        t += 300.0;
    }
}

/// When the hold began and ended (s after `step_at`) on a locked quiet pair whose system time
/// steps by 1 ms at `step_at`, with the link dropping a second every five minutes, and the
/// last report the slow fit read beyond.
#[test]
fn one_second_link_drops_do_not_keep_a_released_pair_held() {
    let runs = each_seed(1..=4, |seed| {
        let at = ONSET;
        let mut p = Pair::quiet(seed, 0.0, 4e-6);
        p.slews.push((at, 1.0, 1e-3));
        drops(&mut p, 650.0, at + 3000.0);
        let (mut began, mut ended, mut beyond, mut unread) = (None, None, 0.0, 0);
        p.run(0.0, at + 2000.0, |s| {
            if s.slow.is_some_and(|x| x.abs() > BOUND_PPM) {
                beyond = s.t - at;
            }
            if began.is_some() && ended.is_none() && s.slow.is_none() {
                unread += 1;
            }
            match s.shown.slow_turned {
                Some(SlowTurn::Began(_)) => began = Some(s.t - at),
                Some(SlowTurn::Ended(_)) => ended = Some(s.t - at),
                _ => {}
            }
        });
        let (began, ended) = (began.unwrap(), ended.unwrap());
        // The drops left seconds unread while held and within, yet it ended over a window after
        // the fit last read beyond, at the first report then: about 1045 s after the step,
        // the fit reading beyond from about 167 s to 434 s after it.
        assert!(unread >= 2, "seed {seed}: {unread} s unread");
        assert!(
            (1040.0..1050.0).contains(&ended),
            "seed {seed}: ended {ended}"
        );
        let leave = LEAVE_AFTER.as_secs_f64();
        assert!(
            (beyond + leave..beyond + leave + 2.0).contains(&ended),
            "seed {seed}: began {began}, last beyond {beyond}, ended {ended}"
        );
        (began, beyond, ended)
    });
    eprintln!("DROPS {runs:?}");
}

/// The same drops on a pair 3 ppm apart never let the hold go.
#[test]
fn one_second_link_drops_do_not_release_a_pair_apart() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 3.0, 4e-6).split();
        drops(&mut p, 650.0, 4000.0);
        let mut turns = Vec::new();
        p.run(0.0, 4000.0, |s| turns.extend(s.shown.slow_turned));
        assert!(
            matches!(turns[..], [SlowTurn::Began(_)]),
            "seed {seed}: {turns:?}"
        );
    });
}

/// A pair 2.1 ppm apart, held, whose system time steps by 1 or 1.6 ms either way: a step
/// against the rate reads the fit within the rule for just under a window, which the leave,
/// over a window, outlasts. Never agreeing.
#[test]
fn a_step_against_a_rate_just_past_the_rule_shows_no_agreement() {
    let longest = each_seed(1..=16, |i| {
        let seed = (i - 1) / 4 + 1;
        let by = [1e-3, -1e-3, 1.6e-3, -1.6e-3][(i as usize - 1) % 4];
        let mut p = Pair::quiet(seed, 2.1, 4e-6).split();
        p.slews.push((900.0, 1.0, by));
        let mut within = (0.0, 0.0_f64);
        p.run(0.0, 900.0 + 1500.0, |s| {
            assert_ne!(
                s.shown.relation,
                PeerRelation::Agree,
                "seed {seed}, {by} at {} s",
                s.t
            );
            match s.slow {
                Some(x) if x.abs() <= BOUND_PPM && s.t > 900.0 => within.0 += 1.0,
                _ => within = (0.0, within.1.max(within.0)),
            }
        });
        let longest = within.1.max(within.0);
        assert!(
            longest < LEAVE_AFTER.as_secs_f64(),
            "seed {seed}, {by}: {longest} s"
        );
        longest
    });
    eprintln!("STEP21 {longest:?}");
}

/// This rig's own system time stepping 1 ms either way against a held 3 ppm: as the other's.
#[test]
fn a_step_of_this_rigs_system_time_against_a_held_rate_shows_no_agreement() {
    each_seed(1..=4, |i| {
        let (seed, by) = (i.div_ceil(2), if i % 2 == 0 { 1e-3 } else { -1e-3 });
        let mut p = Pair::new(seed, 0.0);
        p.step = Some((ONSET, 3.0));
        let at = ONSET + reads_past(3.0, BOUND_PPM, SLOW_S).unwrap() + 30.0;
        p.our_slews.push((at, 1.0, by));
        let mut least = f64::INFINITY;
        p.run(0.0, at + 1.5 * SLOW_S, |s| {
            if s.t > at - 20.0 {
                assert!(
                    slow_shown(&s.shown.relation),
                    "seed {seed}, {by} at {} s",
                    s.t
                );
                least = least.min(s.slow.unwrap().abs());
            }
        });
        // The step pulls the fit toward the rule as the other rig's would.
        assert!(least < 1.0 || by > 0.0, "seed {seed}, {by}: least {least}");
    });
}

/// A held 3 ppm pair whose other system clock moves against the rate by `slews` (from s
/// after the hold began reading, over s, by s): the turns after that and the seconds of
/// agreement shown, s.
fn against_a_held_rate(seed: u64, slews: &[(f64, f64, f64)]) -> (Vec<(f64, SlowTurn)>, f64) {
    let mut p = Pair::quiet(seed, 0.0, 4e-6);
    p.step = Some((ONSET, 3.0));
    let at = ONSET + reads_past(3.0, BOUND_PPM, SLOW_S).unwrap() + 30.0;
    p.slews = slews.iter().map(|(f, o, b)| (at + f, *o, *b)).collect();
    let (mut turns, mut agree) = (Vec::new(), 0.0);
    p.run(0.0, at + 2400.0, |s| {
        if s.t >= at {
            turns.extend(s.shown.slow_turned.map(|x| (s.t - at, x)));
            agree += f64::from(u8::from(s.shown.relation == PeerRelation::Agree));
        }
    });
    (turns, agree)
}

/// A cost left standing: a system clock slewing 1.5 ppm against a held 3 ppm for 20 minutes
/// reads the slow fit within the rule for over a window, which lets the hold go.
#[test]
fn a_system_clock_slewing_against_a_held_rate_for_twenty_minutes_lets_it_go() {
    let runs = each_seed(1..=4, |seed| {
        let (turns, agree) = against_a_held_rate(seed, &[(0.0, 1200.0, 1.5e-6 * 1200.0)]);
        let [(ended, SlowTurn::Ended(_)), (back, SlowTurn::Began(_))] = turns[..] else {
            panic!("seed {seed}: {turns:?}");
        };
        assert!((960.0..1000.0).contains(&ended), "seed {seed}: {turns:?}");
        assert!(
            (400.0..500.0).contains(&agree),
            "seed {seed}: agree {agree} s"
        );
        (ended, back, agree)
    });
    eprintln!("SLEW {runs:?}");
}

/// A cost left standing: two 1 ms steps of system time, same sign, five minutes apart against
/// a held 3 ppm, read the fit within the rule for over a window between them.
#[test]
fn two_steps_against_a_held_rate_five_minutes_apart_let_it_go() {
    let runs = each_seed(1..=4, |seed| {
        let (turns, agree) = against_a_held_rate(seed, &[(0.0, 1.0, 1e-3), (300.0, 1.0, 1e-3)]);
        let [(ended, SlowTurn::Ended(_)), (back, SlowTurn::Began(_))] = turns[..] else {
            panic!("seed {seed}: {turns:?}");
        };
        assert!((620.0..650.0).contains(&ended), "seed {seed}: {turns:?}");
        assert!(
            (100.0..220.0).contains(&agree),
            "seed {seed}: agree {agree} s"
        );
        (ended, back, agree)
    });
    eprintln!("STEPS {runs:?}");
}

/// A count begun by the rule as it stands keeps its bound once the slow window counts and
/// widens the minutes' bound: a pair 1.7 ppm apart whose other system clock slews 0.6 ppm
/// more for five minutes from 420 s reads every minute of the slew beyond the rule, those
/// closing after the window counts too, while the slow figure still reads within it.
#[test]
fn a_count_begun_by_the_rule_as_it_stands_keeps_its_bound_once_the_slow_window_counts() {
    each_seed(1..=4, |seed| {
        let mut p = Pair::quiet(seed, 1.7, 4e-6).split();
        p.slews.push((420.0, 300.0, -0.6e-6 * 300.0));
        let mut widened = false;
        p.run(0.0, 721.0, |s| {
            assert!(
                s.slow.is_none_or(|x| x.abs() < BOUND_PPM),
                "seed {seed} at {} s",
                s.t
            );
            widened |= s.shown.feed.minute_ppm() > BOUND_PPM;
            if s.t > 720.0 {
                assert!(widened);
                assert_eq!(s.shown.relation, PeerRelation::Measuring, "seed {seed}");
                let c = s.shown.counting.unwrap();
                assert!(
                    c.beyond == c.counted && c.counted >= 4,
                    "seed {seed}: {c:?}"
                );
            }
        });
    });
}

/// Two rigs on one clock, the slow window counting; then the other rig's stamps move 20 ms
/// against its count, and its marks slide there over the 10 s its watch needs to tell it,
/// stamped on the line from before. Every second judged, and the second the move was told.
fn a_move_told_late(seed: u64, told: bool) -> (Vec<Second>, f64) {
    let mut p = Pair::new(seed, 0.0);
    let from = SLOW_S + 300.0;
    let (over, by) = (10.0, 20e-3);
    p.moves = vec![(from, over, by)];
    p.moves_told = told;
    let mut seen = Vec::new();
    p.run(0.0, from + over + SLOW_S + 120.0, |s| seen.push(s.clone()));
    (seen, from + over)
}

/// A move of the stamps told late: the slow window starts again at the telling, its figure
/// absent until it spans ten minutes after it, and the pair is never shown *not locked*. Told
/// as a break alone, the slide stays in the slow fit's old segment and reads past the rule.
#[test]
fn a_move_of_the_stamps_told_late_restarts_the_slow_window() {
    each_seed(1..=4, |seed| {
        let (seen, told_at) = a_move_told_late(seed, true);
        for s in &seen {
            assert!(
                !not_locked(&s.shown.relation),
                "seed {seed} at {} s: {:?}",
                s.t,
                s.shown.relation
            );
            let since = s.t - told_at;
            if (1.0..SLOW_S - 2.0).contains(&since) {
                assert_eq!(s.slow, None, "seed {seed} at {} s", s.t);
            }
            if since > SLOW_S + 2.0 || (SLOW_S + 2.0..told_at - 10.0).contains(&s.t) {
                let p = s.slow.unwrap_or_else(|| panic!("seed {seed} at {} s", s.t));
                assert!(p.abs() <= BOUND_PPM, "seed {seed} at {} s: {p}", s.t);
            }
        }

        let (seen, told_at) = a_move_told_late(seed, false);
        let worst = seen
            .iter()
            .filter(|s| s.t > told_at)
            .filter_map(|s| s.slow)
            .fold(0.0, |m: f64, p| m.max(p.abs()));
        assert!(worst > BOUND_PPM, "seed {seed}: {worst}");
        assert!(
            seen.iter().any(|s| slow_shown(&s.shown.relation)),
            "seed {seed}"
        );
    });
}
