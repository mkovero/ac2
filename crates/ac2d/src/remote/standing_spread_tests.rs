#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_core::stamp_spread::{LEVEL_RATE_FACTOR, START_SPREAD_S, rate_bound_ppm};
use ac2_proto::model::PeerRelation;

use super::super::peer_clock::{BOUND_PPM, LONG_S, SHORT_BOUND_PPM, SHORT_S, SLOW_S};
use super::super::standing_sim::{DAY, FPS, HELD_S, HOUR, Pair, RATE, Rng, cross_rate, each_seed};
use super::*;

/// A locked pair `p` whose marks swing once an hour, over a day: the judge
/// never calls the swings a cross rate over any of the three windows, no count ever starts
/// once the slow window counts, and agreement is shown every second from [`AGREED_FROM`].
/// What it ended on: the spread and the long and short bounds; and when the spread was
/// first measured.
fn locked_through_a_day(seed: u64, mut p: Pair) -> (WindowSpread, (f64, f64), f64) {
    let mut measured_at = None;
    let mut last = None;
    p.run(0.0, DAY, |s| {
        assert!(
            !cross_rate(&s.judged),
            "seed {seed}: {:?} at {} s, long {:?}, {:?}",
            s.judged,
            s.t,
            s.long,
            s.bounds
        );
        if s.spread.measured {
            measured_at.get_or_insert(s.t);
        }
        if s.t > AGREED_FROM {
            assert_eq!(s.shown.counting, None, "seed {seed}: a count at {} s", s.t);
            assert_eq!(
                s.shown.relation,
                PeerRelation::Agree,
                "seed {seed} at {} s: long {:?}, {:?}",
                s.t,
                s.long,
                s.bounds
            );
        }
        last = Some((s.spread, (s.bounds.long_ppm, s.bounds.short_ppm)));
    });
    let (spread, bounds) = last.unwrap();
    (spread, bounds, measured_at.unwrap())
}

/// Agreement from the slow window's ten minutes on, and three minutes over: a swing just
/// before then, judged by the rule as it stands, starts a count that two settled minutes end.
const AGREED_FROM: f64 = SLOW_S + 180.0;

/// The spread a swing of `level_s` reads, and the bounds it widens, against what the swing
/// needs: a level held for a while and dropped back tilts a minute's fit by up to
/// 0.75 Δ / span (half the worst case of [`LEVEL_RATE_FACTOR`]), and the bounds cover that and
/// more; and they stay below what the swing's whole level, taken as the spread, would give.
fn widened_for(level_s: f64, spread: WindowSpread, (long, short): (f64, f64)) {
    assert!(spread.measured, "{spread:?}");
    assert!(
        (0.25 * level_s..=level_s).contains(&spread.long_s),
        "{spread:?} for {level_s}"
    );
    let needs = |base: f64, span: f64| base + LEVEL_RATE_FACTOR / 2.0 * level_s / span * 1e6;
    assert!(long >= needs(BOUND_PPM, LONG_S), "{long}");
    assert!(short >= needs(SHORT_BOUND_PPM, SHORT_S), "{short}");
    assert!(long <= rate_bound_ppm(BOUND_PPM, level_s, LONG_S), "{long}");
    assert!(
        short <= rate_bound_ppm(SHORT_BOUND_PPM, level_s, SHORT_S),
        "{short}"
    );
}

#[test]
fn slow_a_locked_pair_whose_marks_swing_100_us_hourly_keeps_agreement_for_a_day() {
    each_seed(1..=4, |seed| {
        // This rig's own stamps noisy as well.
        let p = Pair::new(seed, 0.0).swinging(100e-6, 30.0).our_noisy(seed);
        let (spread, bounds, measured_at) = locked_through_a_day(seed, p);
        // The spread is measured within the blocks' first hours of marks.
        assert!(measured_at < 2.0 * HOUR, "seed {seed}: {measured_at}");
        // This rig's own scatter adds a few µs to what the swing reads.
        widened_for(110e-6, spread, bounds);
    });
}

#[test]
fn slow_a_locked_pair_whose_marks_swing_144_us_hourly_keeps_agreement_for_a_day() {
    each_seed(1..=4, |seed| {
        let p = Pair::new(seed, 0.0).swinging(144e-6, 30.0);
        let (spread, bounds, _) = locked_through_a_day(seed, p);
        widened_for(144e-6, spread, bounds);
    });
}

/// What a day of a locked pair showed once agreement was first due ([`AGREED_FROM`]): each
/// spell without agreement (from s, how long s, the long window's spread then s), and the
/// seconds the judge called a cross rate.
#[derive(Debug, Default)]
struct Day {
    lost: Vec<(f64, f64, f64)>,
    judged_rate: u32,
}

fn a_day(mut p: Pair) -> Day {
    let mut d = Day::default();
    let mut open: Option<(f64, f64)> = None;
    p.run(0.0, DAY, |s| {
        d.judged_rate += u32::from(cross_rate(&s.judged));
        if s.t <= AGREED_FROM {
            return;
        }
        match (s.shown.relation == PeerRelation::Agree, open) {
            (false, None) => open = Some((s.t, s.spread.long_s)),
            (true, Some((from, spread))) => {
                d.lost.push((from, s.t - from, spread));
                open = None;
            }
            _ => {}
        }
    });
    if let Some((from, spread)) = open {
        d.lost.push((from, DAY - from, spread));
    }
    d
}

/// A pair whose hourly swings ramp to their level over 15 s and back: the trailing line takes
/// up a ramp as it comes, so the spread reads less of it than of a level change.
fn ramped(seed: u64, level_s: f64) -> Pair {
    let mut p = Pair::new(seed, 0.0).swinging(level_s, 30.0);
    p.ramp_s = 15.0;
    p
}

/// What a day `d` lost, against what it may: `spells` spells of agreement lost, each at
/// most `longest` s, beginning before `before` s.
fn lost_at_most(seed: u64, d: &Day, spells: usize, longest: f64, before: f64) {
    assert!(d.lost.len() <= spells, "seed {seed}: {d:?}");
    for (from, len, _) in &d.lost {
        assert!(*len <= longest && *from < before, "seed {seed}: {d:?}");
    }
}

/// Ramped swings over a day: none of 100 µs takes agreement away. Of 144 µs, the first swing
/// after the spread is measured may, on a seed whose first hour's ramp the spread read at
/// about a quarter of its level: a spell of about two minutes, the minute holding the swing
/// past the long window's bound and the count two settled minutes end; the spread then holds
/// the swing and no later one does.
#[test]
fn slow_ramped_swings_cost_agreement_at_most_once_a_day() {
    each_seed(1..=8, |i| {
        let (seed, level) = (i.div_ceil(2), if i % 2 == 0 { 100e-6 } else { 144e-6 });
        let d = a_day(ramped(seed, level));
        let spells = usize::from(level > 100e-6);
        lost_at_most(seed, &d, spells, 150.0, 3.0 * HOUR);
    });
}

/// No swing in the first two hours: the spread is measured on quiet marks, so the first swing
/// meets bounds near the rule. A rectangular 100 µs swing still takes no agreement away; a
/// ramped 144 µs one may take it once, as above.
#[test]
fn slow_a_first_swing_after_the_spread_is_measured_costs_agreement_at_most_once() {
    each_seed(1..=8, |i| {
        let seed = i.div_ceil(2);
        let (p, spells) = if i % 2 == 0 {
            (Pair::new(seed, 0.0).swinging(100e-6, 30.0), 0)
        } else {
            (ramped(seed, 144e-6), 1)
        };
        let mut p = p;
        p.swings_after = 2.0 * HOUR;
        let d = a_day(p);
        lost_at_most(seed, &d, spells, 150.0, 4.0 * HOUR);
    });
}

/// A rate difference that appears mid-run on a swinging relation is told: its marks' onset
/// reads against the trailing line and can raise the blocks' figure, but each window is
/// judged by the least spread over its own span, which reaches back to before the onset. A
/// rate R that began a share `a` of a window's span ago reads R·(3a² − 2a³) on its fit: told
/// once that passes the window's bound, which noise moves by a few seconds either way.
#[test]
fn slow_a_rate_difference_appearing_mid_run_does_not_widen_its_own_bound() {
    const R: f64 = 12.0;
    // The seconds after the onset a window of `span` s reads R past `bound`, if ever.
    let reads_past = |bound: f64, span: f64| {
        (1..=span as u32).map(f64::from).find(|t| {
            let a = t / span;
            R * (3.0 * a * a - 2.0 * a * a * a) > bound
        })
    };
    each_seed(1..=8, |seed| {
        let at = 1.2 * HOUR;
        let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
        p.step = Some((at, R));
        let mut before = None;
        let mut told = None;
        let mut shown = None;
        p.run(0.0, at + HELD_S, |s| {
            if s.t < at {
                assert!(!cross_rate(&s.judged), "seed {seed} at {} s", s.t);
                before = Some(s.bounds);
                return;
            }
            if told.is_none() && cross_rate(&s.judged) {
                told = Some((s.t - at, s.bounds));
            }
            if matches!(s.shown.relation, PeerRelation::NotLocked { .. }) {
                shown.get_or_insert(s.t);
            }
        });
        let before = before.unwrap();
        let (t, bounds) = told.unwrap();
        assert!(
            bounds.short_ppm <= before.short_ppm + 1e-9
                && bounds.long_ppm <= before.long_ppm + 1e-9,
            "seed {seed}: {bounds:?} against {before:?}"
        );
        let expected = [
            reads_past(before.short_ppm, SHORT_S),
            reads_past(before.long_ppm, LONG_S),
            reads_past(BOUND_PPM, SLOW_S),
        ]
        .into_iter()
        .flatten()
        .fold(f64::INFINITY, f64::min);
        // Ten seconds for the noise on the fit and the report's second.
        assert!(
            t <= expected + 10.0,
            "seed {seed}: told {t} s after, expected {expected}"
        );
        assert!(shown.unwrap() <= at + HELD_S, "seed {seed}: {shown:?}");
    });
}

/// Marks 15 a second from `from` to `to` s, the other rig's sample index counting from
/// `origin` s: this rig's side `level` s late, plus 20 µs of white scatter a mark; `broke`: the
/// first of them breaks the windows.
fn marks(
    m: &mut MarkSpread,
    t0: Instant,
    (from, to, origin): (f64, f64, f64),
    level: f64,
    rng: &mut Rng,
    broke: bool,
) {
    marks_at(m, t0, (from, to, origin), |_| level, rng, broke);
}

/// [`marks`] with this rig's side `level(t)` s late.
fn marks_at(
    m: &mut MarkSpread,
    t0: Instant,
    (from, to, origin): (f64, f64, f64),
    level: impl Fn(f64) -> f64,
    rng: &mut Rng,
    broke: bool,
) {
    let first = (from * FPS as f64).round() as u64;
    for n in first..(to * FPS as f64).round() as u64 {
        let t = n as f64 / FPS as f64;
        let sample = ((t - origin) * f64::from(RATE)) as u64;
        let ns = ((t + level(t) + 20e-6 * rng.gaussian()) * 1e9) as u64;
        let now = t0 + Duration::from_secs_f64(t);
        m.mark(sample, ns, RATE, broke && n == first, now);
    }
}

/// The trailing line starts again at a break: a move of the marks across it is not read as
/// scatter, while the same move with no break is.
#[test]
fn a_break_starts_the_line_again_and_its_move_is_not_spread() {
    for seed in 1..=4 {
        let t0 = Instant::now();
        let spread_after = |broke: bool| {
            let mut rng = Rng::new(seed);
            let mut m = MarkSpread::new();
            marks(&mut m, t0, (0.0, 2.0 * HOUR, 0.0), 0.0, &mut rng, false);
            let quiet = m.windows(60.0, 40.0);
            // A 250 µs move after five seconds of marks missing: small enough that the
            // blocks would take it for scatter if the line read across it.
            let at = 2.0 * HOUR + 5.0;
            marks(&mut m, t0, (at, 3.0 * HOUR, 0.0), 250e-6, &mut rng, broke);
            (quiet, m.windows(60.0, 40.0))
        };
        let (quiet, broken) = spread_after(true);
        assert!(quiet.measured && broken.measured, "seed {seed}");
        assert!(
            broken.long_s < 2.0 * quiet.long_s,
            "seed {seed}: {broken:?}, {quiet:?}"
        );
        let (_, unbroken) = spread_after(false);
        assert!(
            unbroken.long_s > 3.0 * quiet.long_s,
            "seed {seed}: {unbroken:?}"
        );
    }
}

/// A new run starts the spread again with the line: the new stream may run at another
/// period or on other hardware. Its first mark is not read against the old run's line, and
/// the blocks' figure is the start value until they measure the new run.
#[test]
fn a_new_run_starts_the_spread_again() {
    for seed in 1..=4 {
        let t0 = Instant::now();
        let mut rng = Rng::new(seed);
        let mut m = MarkSpread::new();
        marks(&mut m, t0, (0.0, 2.0 * HOUR, 0.0), 0.0, &mut rng, false);
        assert!(m.windows(60.0, 40.0).measured);
        m.restart();
        // The new run's sample index starts again from zero a minute later.
        let t1 = 2.0 * HOUR + 60.0;
        marks(&mut m, t0, (t1, t1 + 600.0, t1), 0.0, &mut rng, false);
        let after = m.windows(60.0, 40.0);
        assert!(!after.measured, "seed {seed}: {after:?}");
        assert_eq!(after.long_s, START_SPREAD_S, "seed {seed}");
    }
}

/// Time in the spread passes by the marks' seconds only: breaks that come with every mark
/// pass a second each second, not one a break.
#[test]
fn breaks_inside_a_second_pass_no_time() {
    let t0 = Instant::now();
    let mut rng = Rng::new(1);
    let mut m = MarkSpread::new();
    let first = 0u64;
    let last = 600 * FPS;
    for n in first..last {
        let t = n as f64 / FPS as f64;
        let sample = (t * f64::from(RATE)) as u64;
        let ns = ((t + 20e-6 * rng.gaussian()) * 1e9) as u64;
        m.mark(sample, ns, RATE, true, t0 + Duration::from_secs_f64(t));
    }
    assert_eq!(m.clock, 599);
}

/// Marks whose index keeps stepping back (each before the last, 15 a second) pass time by
/// arrival, and no faster than a second a second of it, not one a mark.
#[test]
fn steps_back_pass_no_more_time_than_arrives() {
    let t0 = Instant::now();
    let mut m = MarkSpread::new();
    let start = 10_000 * u64::from(RATE);
    let last = 600 * FPS;
    for n in 0..last {
        let t = n as f64 / FPS as f64;
        let sample = start - n * u64::from(RATE) / FPS;
        m.mark(
            sample,
            (t * 1e9) as u64,
            RATE,
            true,
            t0 + Duration::from_secs_f64(t),
        );
    }
    assert!((598..=600).contains(&m.clock), "{}", m.clock);
}

/// The onset of a rate difference reads against the trailing line until the line takes up its
/// slope: 30 ppm raises the blocks' figure several times over a quiet relation's, which would
/// widen the short window's bound by ppm while it fills. The windows read the least spread
/// over their span, which stays the quiet relation's.
#[test]
fn the_windows_read_the_spread_from_before_a_rate_difference_began() {
    for seed in 1..=4 {
        let t0 = Instant::now();
        let mut rng = Rng::new(seed);
        let mut m = MarkSpread::new();
        // Mid-block: the open block's figure counts from its first minute.
        let at = 2.0 * HOUR + 300.0;
        marks(&mut m, t0, (0.0, at, 0.0), 0.0, &mut rng, false);
        let quiet = m.windows(60.0, 40.0);
        let rate = |t: f64| -30e-6 * (t - at).max(0.0);
        let mut grew: f64 = 0.0;
        for k in 0..60 {
            let from = at + f64::from(k);
            marks_at(&mut m, t0, (from, from + 1.0, 0.0), rate, &mut rng, false);
            grew = grew.max(m.now_s());
            let w = m.windows(60.0, 40.0);
            assert!(
                w.long_s <= quiet.long_s,
                "seed {seed} at {k} s: {w:?}, {quiet:?}"
            );
            if k < 40 {
                assert!(w.short_s <= quiet.short_s, "seed {seed} at {k} s: {w:?}");
            }
        }
        assert!(grew > 3.0 * quiet.long_s, "seed {seed}: {grew}, {quiet:?}");
    }
}
