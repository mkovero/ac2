//! The step rule on scripted stamps: a step keeps its stamps on one side of the line from
//! before it; a disturbance that comes back does not, however the servo's pulled line
//! judged them as they came.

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
    /// the second (from 1) at which the stamps were set aside as a step, if any.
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

/// Two seconds of stamps late, then back (the shape of a transient seen on a rig, as gates:
/// against the line from before them about +1.6, +3.2, +0.7, −0.9): the servo's line, pulled
/// by the two late ones, read the fourth beyond on the early side, and the rule that judged
/// each stamp against the line as it came counted three of four and set the stamps aside.
/// Against the line from before them the last two are inside: no step, no hold, tracking on.
/// Failed before the rule took sides.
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

/// Three seconds beyond the gate on one side that stay there (decaying slowly) are a step,
/// either sign: set aside at the third.
#[test]
fn three_lasting_stamps_on_one_side_are_a_step_either_sign() {
    for sign in [1.0, -1.0] {
        let mut s = Sim::engaged_and_settled();
        let at = s.seconds_late(&[2.5, 2.4, 2.3, 2.2].map(|g| sign * g));
        assert_eq!(at, Some(4), "{sign}: {:?}", s.report());
    }
}

/// A step of either sign trips at the third second after it, as under the rule that judged
/// each stamp as it came: the line from before the run changes nothing for a step.
#[test]
fn a_true_step_trips_at_its_third_second_either_sign() {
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
/// never three on one. Under the rule that took no sides, three of four beyond tripped at the
/// third. Failed before the rule took sides.
#[test]
fn stamps_beyond_by_turns_either_side_are_no_step() {
    let mut s = Sim::engaged_and_settled();
    let at = s.seconds_late(&[3.0, -3.0, 3.0, -3.0, 3.0, -3.0, 0.0, 0.0]);
    assert_eq!(at, None, "{:?}", s.report());
    s.run(20.0);
    let r = s.report();
    assert!(r.engaged && !r.stepped && r.reacquired == 0, "{r:?}");
}
