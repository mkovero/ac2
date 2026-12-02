//! The step rule on scripted stamps: a step keeps its stamps on one side of the line from
//! before it; a disturbance that comes back does not, however the servo's pulled line
//! judged them as they came. Every step it finds, the rule counting three of four beyond the
//! gate as they came would find at the same stamp.

use super::step_watch::{LINE_STAMPS, tap, three_of_four_beyond_as_came};
use super::*;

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
    println!("{sequences} sequences, {seen} seconds, {steps} steps found");
    assert!(steps >= 10, "{steps} steps in {sequences} sequences");
}
