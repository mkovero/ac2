//! The step rule's watch on a tracked rig's stamps: which of the last [`STEP_OF`] lie beyond
//! the servo's gate, and on which side, against one line from before the run of them.
//!
//! The servo, once acquired, takes a stamp beyond its gate at a limited weight rather than
//! dropping it, so a stamp late for a second or two pulls its line; the next good stamp then
//! reads beyond on the other side of the pulled line, and a rule judging each stamp against
//! the line as it came counts that one too. Against the line from before the run, a
//! disturbance that came back reads back inside, while a step keeps every later stamp on one
//! side of it.

use ac2_resampler::servo::{MediaTime, Servo, Snapshot, StampUse};

use super::STEP_OF;
use super::journal::{Kept, Side, StepStamps, is_step};

const N: usize = STEP_OF as usize;

/// A run of stamps beyond the gate: the servo's line from before it, and this rig's index at
/// its first stamp.
#[derive(Debug, Clone, Copy)]
struct Run {
    line: Snapshot,
    first: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StepWatch {
    /// The servo's estimate before each of the last [`STEP_OF`] stamps, oldest at `snap`,
    /// each with its stamp: a step's ramp can pass its first stamp inside the gate, so the
    /// line a run is judged against is from before all of the window it opened in.
    snaps: [Option<(Snapshot, Kept)>; N],
    snap: usize,
    /// Open while a stamp of the window is beyond the gate against its line.
    run: Option<Run>,
}

impl StepWatch {
    /// One stamp fed to `servo`, its capture at `index` of this rig: whether the servo found
    /// it beyond its gate, and, when it completes a step, the step's stamps against the line
    /// put back (the servo restored to it) and this rig's index at the run's first stamp.
    /// The rule runs once the servo has `acquired`.
    pub(super) fn feed(
        &mut self,
        servo: &mut Servo,
        stamped: u64,
        at: MediaTime,
        index: u64,
        acquired: bool,
    ) -> (bool, Option<(StepStamps, u64)>) {
        let before = acquired.then(|| servo.snapshot());
        let stamp = servo.observe_stamp(stamped, at);
        let beyond = stamp.used == StampUse::Outlier;
        let Some(before) = before else {
            return (beyond, None);
        };
        let kept = Kept {
            index: stamped,
            at,
            judged: stamp.innovation,
            beyond,
        };
        self.snaps[self.snap] = Some((before, kept));
        self.snap = (self.snap + 1) % N;
        if self.run.is_none() && beyond {
            let line = self.window().into_iter().flatten().next().map(|k| k.0);
            self.run = line.map(|line| Run { line, first: index });
        }
        let Some(run) = self.run else {
            return (beyond, None);
        };
        let sides = self.window().map(|k| {
            Side::of_innovation(
                k.and_then(|(_, k)| servo.innovation_against(&run.line, k.index, k.at)),
            )
        });
        if is_step(&sides) {
            servo.restore(run.line);
            let stamps = StepStamps::new(servo, self.window().map(|k| k.map(|k| k.1)));
            *self = Self::default();
            return (beyond, Some((stamps, run.first)));
        }
        if sides.iter().all(|s| *s == Side::Inside) {
            self.run = None;
        }
        (beyond, None)
    }

    /// This rig's index at the first stamp of an open run: it may still become a step.
    pub(super) fn run_from(&self) -> Option<u64> {
        self.run.map(|r| r.first)
    }

    fn window(&self) -> [Option<(Snapshot, Kept)>; N] {
        std::array::from_fn(|j| self.snaps[(self.snap + j) % N])
    }
}
