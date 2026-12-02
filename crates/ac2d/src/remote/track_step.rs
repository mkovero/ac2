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
/// A run's line is dropped after this many stamps: a step declares itself in
/// [`STEP_STAMPS`](super::STEP_STAMPS), and a line older than this has its gate widened by
/// the time it coasts and misses a rate the servo has since followed.
const RUN_STAMPS: u32 = 2 * STEP_OF;

/// A run of stamps beyond the gate: the servo's line from before it, this rig's index at its
/// first stamp, and the stamps judged against the line so far.
#[derive(Debug, Clone, Copy)]
struct Run {
    line: Snapshot,
    first: u64,
    age: u32,
}

/// A step the watch found.
#[derive(Debug, Clone, Copy)]
pub(super) struct Found {
    /// The step's stamps against the line put back.
    pub(super) stamps: StepStamps,
    /// This rig's index at the first stamp of the run beyond the gate as the stamps came,
    /// which the step can have begun up to [`STEP_REACH_S`](super::STEP_REACH_S) before.
    pub(super) outliers_from: u64,
    /// This rig's index at the first stamp of the run judged against the line put back.
    pub(super) run_from: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StepWatch {
    /// The servo's estimate before each of the last [`STEP_OF`] stamps, oldest at `snap`,
    /// each with its stamp: a step's ramp can pass its first stamp inside the gate, so the
    /// line a run is judged against is from before all of the window it opened in.
    snaps: [Option<(Snapshot, Kept)>; N],
    snap: usize,
    /// The last stamps beyond the gate as they came, newest in bit 0, and this rig's index
    /// at the first of the current run of them.
    outliers: (u8, u64),
    /// Open while a stamp of the window is beyond the gate against its line, for at most
    /// [`RUN_STAMPS`].
    run: Option<Run>,
}

impl StepWatch {
    /// One stamp fed to `servo`, its capture at `index` of this rig: whether the servo found
    /// it beyond its gate, and the step it completes, if any (the servo then restored to the
    /// line from before the run). The rule runs once the servo has `acquired`.
    pub(super) fn feed(
        &mut self,
        servo: &mut Servo,
        stamped: u64,
        at: MediaTime,
        index: u64,
        acquired: bool,
    ) -> (bool, Option<Found>) {
        let before = acquired.then(|| servo.snapshot());
        let stamp = servo.observe_stamp(stamped, at);
        let beyond = stamp.used == StampUse::Outlier;
        let Some(before) = before else {
            return (beyond, None);
        };
        let window = (1u8 << STEP_OF) - 1;
        let (bits, first) = self.outliers;
        let first = if bits & window == 0 { index } else { first };
        self.outliers = ((bits << 1 | u8::from(beyond)) & window, first);
        let kept = Kept {
            index: stamped,
            at,
            judged: stamp.innovation,
            beyond,
        };
        self.snaps[self.snap] = Some((before, kept));
        self.snap = (self.snap + 1) % N;
        if let Some(r) = &mut self.run {
            r.age += 1;
            if r.age > RUN_STAMPS {
                self.run = None;
            }
        }
        if self.run.is_none() && beyond {
            let line = self.window().into_iter().flatten().next().map(|k| k.0);
            self.run = line.map(|line| Run {
                line,
                first: index,
                age: 1,
            });
        }
        let Some(run) = self.run else {
            return (beyond, None);
        };
        // A stamp counts only when the servo found it beyond as it came and it is beyond the
        // line from before the run too: so no stamp counts that the rule judging each against
        // the line as it came would not have counted, and one that a line pulled by the late
        // ones put beyond on the other side does not.
        let sides = self.window().map(|k| match k {
            Some((_, k)) if k.beyond => {
                Side::of_innovation(servo.innovation_against(&run.line, k.index, k.at))
            }
            _ => Side::Inside,
        });
        if is_step(&sides) {
            servo.restore(run.line);
            let stamps = StepStamps::new(servo, self.window().map(|k| k.map(|k| k.1)));
            let outliers_from = self.outliers.1;
            *self = Self::default();
            return (
                beyond,
                Some(Found {
                    stamps,
                    outliers_from,
                    run_from: run.first,
                }),
            );
        }
        if sides.iter().all(|s| *s == Side::Inside) {
            self.run = None;
        }
        (beyond, None)
    }

    /// This rig's index at the first stamp of the current run beyond the gate as the stamps
    /// came, while one of the last [`STEP_OF`] is: it may still become a step.
    pub(super) fn outliers_from(&self) -> Option<u64> {
        (self.outliers.0 != 0).then_some(self.outliers.1)
    }

    #[cfg(test)]
    pub(super) fn run_open(&self) -> bool {
        self.run.is_some()
    }

    fn window(&self) -> [Option<(Snapshot, Kept)>; N] {
        std::array::from_fn(|j| self.snaps[(self.snap + j) % N])
    }
}

/// Three of the last four stamps beyond the gate as each came, the newest among them, sign
/// and line aside: every step the watch finds meets it at the same stamp.
#[cfg(test)]
pub(super) fn three_of_four_beyond_as_came(window: &[bool; N]) -> bool {
    window[N - 1] && window.iter().filter(|b| **b).count() as u32 >= super::STEP_STAMPS
}
