//! The step rule on scripted stamps: a step keeps its stamps on one side of the line from
//! before it; a disturbance that comes back does not, however the servo's pulled line
//! judged them as they came. Every step it finds, the rule counting three of four beyond the
//! gate as they came would find at the same stamp.

use super::step_watch::{LINE_STAMPS, tap, three_of_four_beyond_as_came};
use super::*;
use crate::remote::peer_clock::{BOUND_PPM, SHORT_BOUND_PPM};
use crate::remote::stamp_noise::StampNoise;
use ac2_core::stamp_spread::{SPREAD_CEILING_S, STEP_SPREADS};

impl Sim {
    /// The servo's gate now, in samples of this rig.
    fn gate(&self) -> f64 {
        let servo = self.t.servo.as_ref().expect("a servo");
        let i = servo
            .innovation_of(self.next, media_of_local(self.local(self.next), RATE))
            .expect("a line");
        i.gate_s * f64::from(RATE)
    }

    /// One second per entry, each second's stamps `late` gates later than the clocks say;
    /// the second (from 1) at whose end the stamps were set aside as a step, if any. A
    /// second's stamp is fed when the next second's first frame closes it, so a step whose
    /// third stamp beyond is second `n`'s reads at second `n + 1`.
    fn seconds_late(&mut self, gates: &[f64]) -> Option<usize> {
        let g = self.gate();
        let mut at = None;
        for (n, late) in gates.iter().enumerate() {
            self.run_late(1.0, late * g);
            if at.is_none() && self.report().stepped {
                at = Some(n + 1);
            }
        }
        at
    }

    fn engaged_and_settled() -> Self {
        let mut s = Self::new(7.0, 256);
        s.engage();
        s.run(10.0);
        s
    }
}

/// Two seconds of stamps late, then back (as gates against the line from before them about +1.6, +3.2, +0.7, −0.9): the servo's line, pulled
/// by the two late ones, reads the fourth beyond on the early side, so three of the four
/// were beyond the gate as they came. Against the line from before them the last two are
/// inside: no step, no hold, tracking on.
#[test]
fn a_late_pair_that_comes_back_is_no_step() {
    let mut s = Sim::engaged_and_settled();
    let at = s.seconds_late(&[1.6, 3.2, 0.7, -0.9, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(at, None, "{:?}", s.report());
    s.run(20.0);
    let r = s.report();
    assert!(r.engaged && !r.stepped && r.reacquired == 0, "{r:?}");
    assert!(!s.t.held(), "{r:?}");
    assert_eq!(r.status.mode, Mode::Tracking);
}

/// Two seconds five gates late, then on time: no step, and once the window is clean of
/// them no run is left open on their line.
#[test]
fn a_late_pair_then_on_time_leaves_no_run_open() {
    let mut s = Sim::engaged_and_settled();
    let at = s.seconds_late(&[5.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(at, None, "{:?}", s.report());
    assert!(!s.t.watch.run_open(), "{:?}", s.t.watch);
}

/// Three seconds beyond the gate on one side that stay there (decaying slowly) are a step,
/// either sign: its third stamp, second 3's, is fed as second 4 begins.
#[test]
fn three_lasting_stamps_on_one_side_are_a_step_either_sign() {
    for sign in [1.0, -1.0] {
        let mut s = Sim::engaged_and_settled();
        let at = s.seconds_late(&[2.5, 2.4, 2.3, 2.2].map(|g| sign * g));
        assert_eq!(at, Some(4), "{sign}: {:?}", s.report());
    }
}

/// A step of either sign is set aside at its third stamp, second 3's, fed as second 4
/// begins: each of its stamps is beyond the gate as it came and against the line from
/// before it alike.
#[test]
fn a_true_step_trips_at_its_third_stamp_either_sign() {
    for sign in [1.0, -1.0] {
        let mut s = Sim::engaged_and_settled();
        let at = s.seconds_late(&[sign * 6.0; 6]);
        assert_eq!(at, Some(4), "{sign}: {:?}", s.report());
    }
}

/// A transient's late pair at the very second a step the same way begins: its stamps are on
/// the step's side, so they count with it rather than masking it.
#[test]
fn a_late_pair_into_a_step_the_same_way_still_trips() {
    let mut s = Sim::engaged_and_settled();
    let at = s.seconds_late(&[1.6, 3.2, 6.0, 6.0, 6.0, 6.0]);
    assert_eq!(at, Some(4), "{:?}", s.report());
}

/// Stamps beyond the gate by turns either side: each side of the line from before them,
/// never three on one, so no step, though three of four lie beyond the gate.
#[test]
fn stamps_beyond_by_turns_either_side_are_no_step() {
    let mut s = Sim::engaged_and_settled();
    let at = s.seconds_late(&[3.0, -3.0, 3.0, -3.0, 3.0, -3.0, 0.0, 0.0]);
    assert_eq!(at, None, "{:?}", s.report());
    s.run(20.0);
    let r = s.report();
    assert!(r.engaged && !r.stepped && r.reacquired == 0, "{r:?}");
}

/// Minutes of a stamp beyond the gate every third second, then a step of 2.5 gates: the run
/// the outliers keep opening is judged on a line at most [`LINE_STAMPS`] stamps old, so the
/// step is set aside at its third stamp, the run's first stamp the step's own, and the
/// seconds before the run its trace's line is fitted on end no further back than that line,
/// not chained back through every outlier. (A step of 1.5 gates
/// the servo takes as phase, with or without the outliers: only its first stamp is beyond
/// the gate as it came, the line pulling towards it.)
#[test]
fn a_step_after_minutes_of_outliers_trips_on_a_recent_line() {
    let mut s = Sim::engaged_and_settled();
    s.run_with_outliers(180);
    let r = s.report();
    assert!(!r.stepped && r.reacquired == 0, "{r:?}");
    let from = s.latest();
    let at = s.seconds_late(&[2.5; 6]);
    assert_eq!(at, Some(4), "{:?}", s.report());
    let trip = s.t.take_trip().expect("a trip");
    // The outlier a second or two before the step is on its side too, and counts with it
    // when still in the window: 0 can be its second.
    let rate = u64::from(RATE);
    assert!(
        trip.first + 3 * rate > from && trip.first <= from + rate,
        "{trip:?} from {from}"
    );
    assert!(
        trip.first - trip.fit_end <= u64::from(LINE_STAMPS) * rate,
        "{trip:?}: the line ends {} s before 0",
        (trip.first - trip.fit_end) / rate
    );
}

/// Stamps beyond the gate every other second keep a run open until its line expires, and
/// a step comes as it does: the step's stamps are counted from its first, already in the
/// window when the new run opened, so the trip's second 0 is the step's first.
#[test]
fn a_run_reopened_as_its_line_expires_starts_at_the_steps_first_stamp() {
    let mut s = Sim::engaged_and_settled();
    // Seven stamps, every other one early beyond the gate (never three of four): the
    // step's first stamp is the run's eighth, and the line expires at its second.
    s.seconds_late(&[-3.0, 0.0, -3.0, 0.0, -3.0, 0.0, -3.0]);
    assert!(
        s.t.watch.run_open() && !s.report().stepped,
        "{:?}",
        s.report()
    );
    let from = s.latest();
    let at = s.seconds_late(&[6.0; 6]);
    assert!(at.is_some(), "{:?}", s.report());
    let trip = s.t.take_trip().expect("a trip");
    let rate = u64::from(RATE);
    assert!(
        trip.first + rate > from && trip.first <= from + rate,
        "{trip:?} from {from}: {} s late",
        (trip.first as f64 - from as f64) / f64::from(RATE)
    );
}

/// The remote rate moving by 0.8 ppm under a stamp beyond the gate every third second: the
/// servo follows the rate; no run's line lasts long enough for the rate to carry the
/// stamps past it, so nothing is set aside.
#[test]
fn a_slow_rate_change_under_outliers_is_no_step() {
    let mut s = Sim::engaged_and_settled();
    s.run_with_outliers(30);
    s.step(7.8);
    s.run_with_outliers(180);
    let r = s.report();
    assert!(!r.stepped && r.reacquired == 0, "{r:?}");
}

/// A step's placement is unvouched back to where it can have begun, counted from the first
/// stamp beyond the gate as it came (fed at its second's newest capture, near the second's
/// end), not from the start of its second.
#[test]
fn a_step_unvouches_from_its_first_stamp_as_it_came() {
    let mut s = Sim::engaged_and_settled();
    let at = s.latest();
    s.seconds_late(&[6.0; 6]);
    let vouched = s.t.vouched.expect("vouched");
    let first = vouched + (STEP_REACH_S * f64::from(RATE)) as u64;
    assert!(
        first > at + u64::from(RATE) / 2 && first <= at + u64::from(RATE),
        "{first} for a step from {at}"
    );
}

/// xorshift64: the sequences repeat from their seeds.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn sign(&mut self) -> f64 {
        if self.next() < 0.5 { -1.0 } else { 1.0 }
    }
}

/// Every step the rule finds is one the rule counting three of four beyond the gate as they
/// came, sign and line aside, finds at the same stamp on the same stamps: scripted shapes,
/// and seeded random seconds over the configured stamp noise (a spike of 1–6 gates either
/// way one second in seven; a level of 1–8 gates either way, kept 1–8 s, one in thirty).
#[test]
fn every_step_found_is_three_of_four_beyond_as_they_came() {
    let mut scripted: Vec<Vec<f64>> = vec![
        vec![1.6, 3.2, 0.7, -0.9],
        vec![1.6, 3.2, 1.1, 0.0],
        vec![5.0, 5.0, 0.0, 0.0],
        vec![2.5, 2.4, 2.3, 2.2],
        vec![-2.5, -2.4, -2.3, -2.2],
        vec![1.5; 6],
        vec![1.2; 6],
        vec![3.0, -3.0, 3.0, -3.0, 3.0, -3.0],
        vec![1.6, 3.2, 6.0, 6.0, 6.0],
        vec![6.0; 6],
        vec![-6.0; 6],
    ];
    for v in &mut scripted {
        v.extend([0.0; 70]);
    }
    let mut sequences = 0;
    let (mut steps, mut seen) = (0, 0);
    // The last four stamps beyond the gate as each came, kept here from the servo's own
    // judgement at each feed, apart from anything the rule keeps.
    let mut check = |s: &mut Sim, gates: &[f64]| {
        sequences += 1;
        let g = s.gate();
        let mut stepped = false;
        let mut register = [false; STEP_OF as usize];
        tap::take();
        for late in gates {
            s.run_late(1.0, late * g);
            let mut at_trip = None;
            for fed in tap::take() {
                match fed {
                    Some(b) => {
                        register.rotate_left(1);
                        register[STEP_OF as usize - 1] = b;
                    }
                    None => register = [false; STEP_OF as usize],
                }
                at_trip = Some(register);
            }
            let now = s.report().stepped;
            if now && !stepped {
                steps += 1;
                let window = at_trip.expect("the step's stamp was fed");
                assert!(
                    three_of_four_beyond_as_came(&window),
                    "{gates:?}: {window:?}"
                );
                register = [false; STEP_OF as usize];
            }
            seen += 1;
            stepped = now;
        }
    };
    for gates in &scripted {
        check(&mut Sim::engaged_and_settled(), gates);
    }
    for seed in 1..=40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut s = Sim::noisy(7.0, 256, seed);
        s.engage();
        s.run(10.0);
        let (mut level, mut left) = (0.0, 0u32);
        let gates: Vec<f64> = (0..150)
            .map(|_| {
                if left == 0 {
                    level = 0.0;
                    if rng.next() < 1.0 / 30.0 {
                        level = rng.sign() * (1.0 + 7.0 * rng.next());
                        left = 1 + (rng.next() * 8.0) as u32;
                    }
                } else {
                    left -= 1;
                }
                let spike = if rng.next() < 1.0 / 7.0 {
                    rng.sign() * (1.0 + 5.0 * rng.next())
                } else {
                    0.0
                };
                level + spike
            })
            .collect();
        check(&mut s, &gates);
    }
    assert!(steps >= 10, "{steps} steps in {sequences} sequences");
}

/// The spread's relations run frames of a fifth of a second, so hours of simulated stamps
/// take well under a second.
const SPREAD_FRAMES: u32 = 9600;

impl Sim {
    /// A relation whose step rule reads its own measured spread, its stamps `noise`.
    fn measuring(noise: StampNoise) -> Self {
        let mut s = Self::new(7.0, SPREAD_FRAMES);
        s.t.spread.pinned = None;
        s.noise = Some(noise);
        s
    }

    /// A quiet relation, its stamp wander 12 µs sd: its spread measures about 35 µs.
    fn quiet(seed: u64) -> Self {
        Self::measuring(StampNoise::new(seed, RATE, SPREAD_FRAMES).wander(12e-6))
    }

    fn spread(&self) -> spread::Spread {
        self.t.spread.spread()
    }

    /// `secs` of stamps, `late` s later than the clocks say; the steps declared meanwhile.
    fn steps_over(&mut self, secs: u32, late: f64) -> u32 {
        let mut n = 0;
        for _ in 0..secs {
            self.run_late(1.0, late * f64::from(RATE));
            n += u32::from(self.t.take_trip().is_some());
        }
        n
    }

    /// Stamps `late` s later than the clocks say from now on: the second (from 1) at whose
    /// end they were set aside as a step, within `secs`.
    fn step_at(&mut self, late: f64, secs: usize) -> Option<usize> {
        (1..=secs).find(|_| {
            self.run_late(1.0, late * f64::from(RATE));
            self.report().stepped
        })
    }

    /// The tracked phase's error against stamps at level `late` s, noise aside.
    fn phase_error(&self, late: f64) -> f64 {
        let servo = self.t.servo.as_ref().expect("a servo");
        let at = media_of_local(self.local(self.next) + late * f64::from(RATE), RATE);
        servo
            .innovation_of(self.next, at)
            .expect("a line")
            .about_phase_s
    }
}

/// Seeds every randomised relation runs over: consecutive, none picked.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=16;

/// The stamp wander of a quiet relation and the noise model's own.
const WANDERS: [f64; 2] = [12e-6, 33e-6];

/// `f` for every seed of [`SEEDS`], each on its own thread: hours of stamps a seed.
fn per_seed<T: Send>(f: impl Fn(u64) -> T + Sync) -> Vec<T> {
    std::thread::scope(|sc| {
        let f = &f;
        let hs: Vec<_> = SEEDS.map(|seed| sc.spawn(move || f(seed))).collect();
        hs.into_iter().map(|h| h.join().expect("seed")).collect()
    })
}

/// Fifteen hours of the swinging host's stamps (an hourly latency level of 50–110 µs either
/// way for 5–79 s, on a wander of 15 µs sd, and of the model's 33 µs): no step is declared, in
/// the first hour on the start value nor after on the measured spread, and no swing reads as
/// a rate step in the cross-rate windows once the slow window spans its ten minutes (a swing
/// in those first minutes, judged by the unwidened bounds, may cost one re-acquire). The gate
/// alone declares a step on most of these swings.
#[test]
fn a_relation_with_latency_swings_declares_no_step_and_no_rate_step() {
    for wander in [15e-6, 33e-6] {
        per_seed(|seed| {
            let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES)
                .wander(wander)
                .swinging();
            let mut s = Sim::measuring(noise);
            let (mut steps, mut lo, mut hi) = (0, f64::INFINITY, 0.0f64);
            let mut early = 0;
            for block in 0..15 * 6 {
                steps += s.steps_over(600, 0.0);
                if block == 0 {
                    early = s.report().reacquired;
                }
                let spread = s.spread();
                // Six blocks with a figure after the servo settles.
                assert!(
                    spread.measured || block < 7,
                    "{wander} {seed}, block {block}"
                );
                if spread.measured {
                    (lo, hi) = (lo.min(spread.s), hi.max(spread.s));
                }
            }
            let at = format!("wander {wander}, seed {seed}: {lo:e}–{hi:e}");
            assert_eq!(steps, 0, "{at}");
            assert!(early <= 1, "{at}: {early}");
            assert_eq!(s.report().reacquired, early, "{at}");
            // The bound is logged as it becomes measured and as it moves by a quarter: a few
            // lines a day, not one a block.
            assert!((1..=12).contains(&s.t.spread.logged_lines), "{at}");
            assert!(lo >= 30e-6 && hi < SPREAD_CEILING_S, "{at}");
        });
    }
}

/// Two quiet hours, then the hourly swings: the spread is measured on the quiet stamps alone
/// when the first swing comes, so a first swing beyond 2.5 times that spread is a step, once.
/// Its stamps before the step was declared, and those after the hold once the servo has
/// settled, are figured, and the spread then remembers the swing for a day: no later swing
/// is a step. At most one step, and only in the first swing's hour.
#[test]
fn a_first_swing_after_quiet_hours_trips_at_most_once() {
    for wander in WANDERS {
        per_seed(|seed| {
            let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES)
                .wander(wander)
                .swinging_from(2);
            let mut s = Sim::measuring(noise);
            assert_eq!(s.steps_over(2 * 3600, 0.0), 0, "{wander} {seed}");
            assert!(s.spread().measured);
            let first = s.steps_over(3600, 0.0);
            let later = s.steps_over(10 * 3600, 0.0);
            assert!(first <= 1, "wander {wander}, seed {seed}: {first}");
            assert_eq!(
                later, 0,
                "wander {wander}, seed {seed}: {first} then {later}"
            );
        });
    }
}

/// A lasting step of 350 µs in the first hour, just under the start bound of 375 µs: the
/// servo follows it as phase and its residuals set the figure, but the spread stops at the
/// ceiling, so an hour on the bound is at most 2.5 times that, and a step of 800 µs is still
/// declared.
#[test]
fn a_step_followed_as_phase_widens_the_bound_no_further_than_the_ceiling() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(1200, 0.0), 0);
        assert!(!s.spread().measured);
        // Declared or followed, either way the stamps stay at the new level.
        assert!(s.steps_over(3600, 350e-6) <= 1, "seed {seed}");
        s.steps_over(1800, 350e-6);
        let spread = s.spread();
        assert!(spread.measured, "seed {seed}: {spread:?}");
        assert!(spread.s <= SPREAD_CEILING_S, "seed {seed}: {spread:?}");
        assert!(
            spread.bound_s(0.0) <= STEP_SPREADS * SPREAD_CEILING_S,
            "seed {seed}: {spread:?}"
        );
        assert!(
            s.step_at(350e-6 + 800e-6, 8).is_some(),
            "seed {seed}: {spread:?}"
        );
    });
}

/// A quiet relation (wander 12 µs, and the model's 33 µs) declares a step of 500 µs either
/// way at its third stamp, as the gate alone would.
#[test]
fn a_quiet_relation_declares_a_500_us_step_at_its_third_stamp() {
    for wander in WANDERS {
        per_seed(|seed| {
            let sign = if seed % 2 == 0 { 1.0 } else { -1.0 };
            let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES).wander(wander);
            let mut s = Sim::measuring(noise);
            assert_eq!(s.steps_over(4500, 0.0), 0);
            let spread = s.spread();
            assert!(spread.measured && spread.s < 200e-6, "{spread:?}");
            let at = s.step_at(sign * 500e-6, 8);
            assert_eq!(at, Some(4), "{wander} {seed}: {spread:?}");
            let text = s.t.step_stamps.text();
            assert!(text.contains("the relation's measured spread ±"), "{text}");
        });
    }
}

/// In its first hour a quiet relation reads the start value, and a step of 500 µs, beyond
/// 2.5 times that, is still declared at its third stamp.
#[test]
fn a_500_us_step_in_the_first_hour_is_declared() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(1200, 0.0), 0);
        assert!(!s.spread().measured);
        assert_eq!(s.step_at(500e-6, 8), Some(4), "{seed}: {:?}", s.spread());
        let text = s.t.step_stamps.text();
        let told =
            "the relation's spread not yet measured, taken as ±150 µs, steps told beyond ±375 µs";
        assert!(text.contains(told), "{text}");
    });
}

/// A step of 120 µs on a relation whose spread is 100 µs is no step: the servo follows it, and
/// the cross-rate windows, widened by the spread, do not read it as a rate step. Against the
/// same stamps without the step the tracked phase's error is the servo's own step response,
/// the same on every seed: no stamp of the step reaches the gate's knee, so the filter is
/// linear in it. It follows the step to 63 % in about three minutes, but has taken part of it
/// as rate while its phase lagged, and that rate carries the phase past the step (at about
/// six minutes): 15 minutes on it is 25 µs past, near the overshoot's peak, booked as the
/// stamps' wander (the wander estimate holds those 25 µs, so phase and wander together stay
/// on the stamps), with 0.09 ppm of rate still to return it over the next half hour.
#[test]
fn a_step_inside_the_spread_is_followed_as_phase() {
    per_seed(|seed| {
        let errs = [0.0, 120e-6].map(|late| {
            let mut s = Sim::quiet(seed);
            s.t.spread.pinned = Some(spread::Spread::measured(100e-6));
            assert_eq!(s.steps_over(600, 0.0), 0);
            assert_eq!(s.steps_over(900, late), 0);
            let r = s.report();
            assert!(!r.stepped && r.status.mode == Mode::Tracking, "{r:?}");
            assert_eq!(r.reacquired, 0, "{r:?}");
            s.phase_error(late)
        });
        let err = errs[1] - errs[0];
        assert!((err - 25e-6).abs() < 1e-6, "seed {seed}: {err:e}");
    });
}

/// A real break (the stamps jump by 23 ms for good): the servo re-acquires, and ten minutes
/// on the spread reads what it did before, not milliseconds: the stamps of the jump taken
/// before the re-acquire are fewer than a block's figure ignores, and the recovery until the
/// servo has settled is skipped. The open block the break cut may close with too few
/// residuals for a figure, so the spread can read a little less than with it.
#[test]
fn a_break_and_its_recovery_stay_out_of_the_spread() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(4500, 0.0), 0);
        let before = s.spread();
        assert!(before.measured);
        s.steps_over(600, 23e-3);
        let r = s.report();
        assert!(
            r.reacquired >= 1 && r.status.mode == Mode::Tracking,
            "{r:?}"
        );
        let after = s.spread();
        assert!(after.measured);
        assert!(
            after.s >= 0.8 * before.s && after.s <= 1.2 * before.s,
            "seed {seed}: {before:?} → {after:?}"
        );
    });
}

/// A break of the phase (a gap on the remote rig, a break or a move of this rig's own
/// stamps) is told seconds after it began: the stamps waiting to be figured may carry its
/// jump, and are dropped with it rather than figured later.
#[test]
fn a_phase_reset_drops_the_stamps_waiting_to_be_figured() {
    for own in [false, true] {
        let mut s = Sim::quiet(1);
        s.steps_over(400, 0.0);
        assert_eq!(s.t.spread.waiting(), STEP_OF as usize, "{own}");
        let at = s.latest();
        if own {
            s.t.own_stamps_moved(at);
        } else {
            s.t.reset_phase(at);
        }
        assert_eq!(s.t.spread.waiting(), 0, "{own}");
    }
}

/// Seconds (from 1) until the servo re-acquires once more than it had, within `secs`, the
/// stamps `late` s later than the clocks say.
fn reacquired_within(s: &mut Sim, secs: u32, late: f64) -> Option<u32> {
    let before = s.report().reacquired;
    (1..=secs).find(|_| {
        s.run_late(1.0, late * f64::from(RATE));
        s.report().reacquired > before
    })
}

/// The smaller of the two cross-rate windows' bounds on `s` as it stands, ppm.
fn least_rate_bound(s: &Sim) -> f64 {
    let short =
        s.t.spread
            .before(40.0)
            .rate_bound_ppm(SHORT_BOUND_PPM, 40.0);
    let long = s.t.spread.before(60.0).rate_bound_ppm(BOUND_PPM, 60.0);
    short.min(long)
}

/// The swinging relation's windows are widened by its spread, yet a rate step of 20 ppm still
/// re-acquires, within 30 s. The step's lagging residuals raise the spread as they come; the
/// windows are judged by the spread from before them, or the bound would grow with the rate.
#[test]
fn a_20_ppm_rate_step_on_a_swinging_relation_reacquires() {
    per_seed(|seed| {
        let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES)
            .wander(15e-6)
            .swinging();
        let mut s = Sim::measuring(noise);
        // A swing in the first ten minutes may cost one re-acquire, none after.
        assert_eq!(s.steps_over(600, 0.0), 0);
        let early = s.report().reacquired;
        assert!(early <= 1, "seed {seed}: {early}");
        assert_eq!(s.steps_over(4 * 3600 - 600, 0.0), 0);
        assert_eq!(s.report().reacquired, early, "seed {seed}");
        let bound = least_rate_bound(&s);
        assert!(bound < 15.0, "seed {seed}: {bound} ppm");
        s.step(7.0 + 20.0);
        let at = reacquired_within(&mut s, 60, 0.0);
        assert!(at.is_some_and(|n| n <= 30), "seed {seed}: {at:?}");
    });
}

/// A rate step on a quiet relation against the cross-rate windows' bounds as its spread
/// widens them: at 1.3 times the larger it re-acquires within 40 s; at 0.7 times the smaller
/// it is no re-acquire and no step. The servo follows that one as rate, its phase lagging the
/// stamps by hundreds of µs meanwhile, beyond the ceiling: the figure keeps what was measured,
/// the spread stops at the ceiling, and the text says the bound is held there.
#[test]
fn a_quiet_relation_reacquires_on_a_rate_step_beyond_its_widened_bound_only() {
    per_seed(|seed| {
        for (share, reacquires) in [(0.7, false), (1.3, true)] {
            let mut s = Sim::quiet(seed);
            assert_eq!(s.steps_over(4500, 0.0), 0);
            let spread = s.spread();
            assert!(spread.measured && spread.s < 60e-6, "{spread:?}");
            let short =
                s.t.spread
                    .before(40.0)
                    .rate_bound_ppm(SHORT_BOUND_PPM, 40.0);
            let long = s.t.spread.before(60.0).rate_bound_ppm(BOUND_PPM, 60.0);
            let by = if reacquires {
                share * short.max(long)
            } else {
                share * short.min(long)
            };
            s.step(7.0 + by);
            let at = reacquired_within(&mut s, 600, 0.0);
            let what = format!("seed {seed}: {by:.2} ppm, bounds {short:.2}/{long:.2}: {at:?}");
            if reacquires {
                assert!(at.is_some_and(|n| n <= 40), "{what}");
            } else {
                assert_eq!(at, None, "{what}");
                assert_eq!(s.steps_over(600, 0.0), 0, "{what}");
                let after = s.spread();
                assert!(after.s <= SPREAD_CEILING_S, "{what}: {after:?}");
                if after.scatter_s > SPREAD_CEILING_S {
                    assert_eq!(after.s, SPREAD_CEILING_S, "{what}");
                    let text = after.text(None);
                    assert!(
                        text.contains(
                            "beyond what steps can be told through; bound held at ±750 µs"
                        ),
                        "{text}"
                    );
                }
            }
        }
    });
}

/// A real break (the stamps jump by 23 ms for good) re-acquires within 5 s, on a quiet
/// relation and on a swinging one alike: milliseconds are far beyond any widening.
#[test]
fn a_23_ms_break_reacquires_within_5_s() {
    for swinging in [false, true] {
        per_seed(|seed| {
            let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES).wander(if swinging {
                15e-6
            } else {
                12e-6
            });
            let mut s = Sim::measuring(if swinging { noise.swinging() } else { noise });
            assert_eq!(s.steps_over(4500, 0.0), 0);
            let at = reacquired_within(&mut s, 5, 23e-3);
            assert!(at.is_some(), "seed {seed}: {:?}", s.report());
        });
    }
}

/// How a quiet relation acted on stamps that jumped 23 ms for good, within 5 s of the jump.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Acted {
    /// A step, its hold in force.
    Stepped,
    /// A re-acquire, with no hold.
    Reacquired,
}

/// Stamps 23 ms later from now on: a jump that far is acted on within 5 s, as a step or as a
/// re-acquire.
fn jump_23_ms(s: &mut Sim, seed: u64) -> Acted {
    let reacquired = s.report().reacquired;
    if s.step_at(23e-3, 5).is_some() {
        assert!(s.t.take_trip().is_some() && s.t.held(), "seed {seed}");
        return Acted::Stepped;
    }
    let r = s.report();
    assert!(
        r.reacquired > reacquired && !s.t.held(),
        "seed {seed}: not acted on within 5 s: {r:?}"
    );
    Acted::Reacquired
}

/// Either rig's stamps moving against its frame count, as declared by its stream.
/// A declared move told to a relation at a stream sample.
type TellMove = fn(&mut RigTrack, u64);

const MOVES: [(&str, TellMove); 2] = [
    ("own", RigTrack::own_stamps_moved),
    ("remote", RigTrack::remote_stamps_moved),
];

/// A step of 23 ms whose hold began just before this rig's own stream broke, or the remote
/// rig's (its stamps moved against its frame count, which moves the relation's stamps by as
/// much): the hold ends on the break, the servo re-acquiring at once; one that began longer
/// ago than [`MOVE_BREAK_S`] holds on. Where the jump was a re-acquire there is no hold: the
/// break re-acquires the phase and nothing else. Either way the stamps at the new level are
/// tracked again in the end.
#[test]
fn a_step_hold_ends_on_either_rigs_declared_move() {
    per_seed(|seed| {
        for ((whose, moved), (after_s, ends)) in MOVES
            .into_iter()
            .flat_map(|m| [(m, (2.0, true)), (m, (6.0, false))])
        {
            let mut s = Sim::quiet(seed);
            assert_eq!(s.steps_over(1200, 0.0), 0);
            let acted = jump_23_ms(&mut s, seed);
            let reacquired = s.report().reacquired;
            s.run_late(after_s, 23e-3 * f64::from(RATE));
            let at = format!("seed {seed}, {whose}, {acted:?}, {after_s} s");
            assert_eq!(s.t.held(), acted == Acted::Stepped, "{at}");
            let latest = s.latest();
            moved(&mut s.t, latest);
            let r = s.report();
            if acted == Acted::Stepped {
                assert_eq!(s.t.held(), !ends, "{at}");
                assert_eq!(r.stepped, !ends, "{at}");
                assert_eq!(r.reacquired, reacquired + u32::from(ends), "{at}");
            } else {
                assert!(!s.t.held() && !r.stepped, "{at}");
                assert_eq!(r.reacquired, reacquired, "{at}");
            }
            assert_eq!(s.steps_over(120, 23e-3), 0, "{at}");
            assert!(!s.t.held(), "{at}");
        }
    });
}

/// Stamps that jump within [`MOVE_BREAK_S`] after either rig's stream declared a move of its
/// stamps declare no step, though the same jump after any other break (a plain gap on the
/// remote rig, a backend's break here) is acted on (a step, or a re-acquire): the servo
/// re-acquires its phase on them. Stamps that jump later are told again.
#[test]
fn a_jump_just_after_either_rigs_declared_move_is_no_step() {
    per_seed(|seed| {
        let breaks = [None, Some(MOVES[0]), Some(MOVES[1])];
        for moved in breaks {
            let declared = moved.is_some();
            let mut s = Sim::quiet(seed);
            assert_eq!(s.steps_over(1200, 0.0), 0);
            let latest = s.latest();
            match moved {
                Some((_, moved)) => moved(&mut s.t, latest),
                None => s.t.reset_phase(latest),
            }
            // The stamps jump 2 s after the break, once the servo has its phase again: the
            // step is found up to 4 s later, its stamps from within 5 s of the break.
            assert_eq!(s.steps_over(2, 0.0), 0);
            let reacquired = s.report().reacquired;
            let steps = s.steps_over(8, 23e-3);
            if !declared {
                let told = steps == 1 || s.report().reacquired > reacquired;
                assert!(steps <= 1 && told, "seed {seed}: {steps}");
                continue;
            }
            assert_eq!(steps, 0, "seed {seed}");
            assert!(!s.t.held());
            assert_eq!(s.steps_over(30, 23e-3), 0);
            let reacquired = s.report().reacquired;
            let told = s.step_at(46e-3, 8).is_some() || s.report().reacquired > reacquired;
            assert!(told, "seed {seed}: a later step is told");
        }
    });
}

/// Two jumps of 5 ms eight minutes apart, inside one block: each is acted on, and the stamps
/// of each before it was declared are dropped with it rather than figured, so no block holds
/// four such residuals (it would be set aside) and the spread afterwards reads what it did
/// before.
#[test]
fn two_steps_in_one_block_leave_the_spread_as_it_was() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(4500, 0.0), 0);
        let before = s.spread();
        assert!(before.measured);
        let reacquired = s.report().reacquired;
        s.steps_over(480, 5e-3);
        s.steps_over(600, 10e-3);
        // A step's hold ends in a re-acquire, as a jump told as a rate step is one.
        let acted = s.report().reacquired - reacquired;
        let after = s.spread();
        let at = format!("seed {seed}: {acted} acted on, {before:?} → {after:?}");
        assert!(acted >= 2, "{at}");
        assert_eq!(s.t.spread.set_aside(), 0, "{at}");
        assert!(after.measured, "{at}");
        assert!(
            after.s >= 0.8 * before.s && after.s <= 1.2 * before.s,
            "{at}"
        );
    });
}

#[path = "track_slow_tests.rs"]
mod rate_windows;

/// The step bound is the one the next stamp would be judged by: none while the servo
/// acquires after a phase or a full reset, back once it has judged a stamp again.
#[test]
fn the_step_bound_waits_for_a_stamp_judged_since_a_reset() {
    let mut s = Sim::engaged_and_settled();
    assert!(s.report().step_bound_s.is_some(), "{:?}", s.report());
    for full in [false, true] {
        let latest = s.latest();
        if full {
            s.t.full_reset(latest);
        } else {
            s.t.reset_phase(latest);
        }
        let r = s.report();
        assert_eq!(r.status.mode, Mode::Acquiring, "{full}: {r:?}");
        assert_eq!(r.step_bound_s, None, "{full}: {r:?}");
        s.run(30.0);
        let r = s.report();
        assert!(r.status.mode != Mode::Acquiring, "{full}: {r:?}");
        assert!(r.step_bound_s.is_some(), "{full}: {r:?}");
    }
}

/// While a step holds the stamps aside, the cross-rate windows span the jump: no lag is
/// read off them until the hold ends.
#[test]
fn no_lag_is_reported_while_a_step_holds() {
    let mut s = Sim::engaged_and_settled();
    s.run(120.0);
    assert!(s.report().lag_s.is_some(), "{:?}", s.report());
    assert!(s.seconds_late(&[10.0; 5]).is_some(), "a step");
    assert!(s.t.held());
    let r = s.report();
    assert!(
        r.status.rate_ppm.is_some() && r.status.mode != Mode::Acquiring,
        "{r:?}"
    );
    assert_eq!(r.lag_s, None, "{r:?}");
}
