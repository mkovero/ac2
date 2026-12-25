//! Level-steps job: reads one step at a time of a `level_steps.run`. Control tells it each
//! step once the level has been set ([`JobCmd::LevelStep`]): the sample from which the new
//! level holds at the inputs, how many samples to read and the frequency played. The job
//! feeds the reference and every measured input from that sample on to a fresh
//! [`StepReader`] and, once the dwell is in, hands control the reading. Only the step in
//! progress is kept.
//!
//! Audio lost while a step is read (a gap in the sample counter, an xrun or overflow flag,
//! a remote input's sample missing or moved) ends the run as a dropout: a level read
//! across a gap is not the level that played.

use std::sync::mpsc::Sender;

use ac2_core::level_steps::{ChannelReading, StepReader};
use ac2_proto::model::LevelStepsFailure;
use ac2_proto::units::LevelStepsId;

use super::take::Take;
use super::{Analysis, Emitter, Flush, JobCmd, StampArgs};
use crate::control::ControlMsg;
use crate::fanout::Block;

/// Why a run ended before its last step, with the detail for the operator.
pub(crate) type Failure = (LevelStepsFailure, String);

/// A step's reading: the reference's and each measured input's.
pub(crate) type StepRead = (ChannelReading, Vec<ChannelReading>);

/// One step to read, as control states it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StepCmd {
    /// The step, zero-based.
    pub(crate) step: u32,
    /// The first sample of the step's dwell: past the round trip and the level's ramp.
    pub(crate) from: u64,
    /// Samples read.
    pub(crate) len: u64,
    /// Frequency played, Hz.
    pub(crate) f0: f64,
}

struct Reading {
    cmd: StepCmd,
    reader: StepReader,
    /// Samples read so far.
    read: u64,
}

pub(crate) struct Stepper {
    id: LevelStepsId,
    fs: f64,
    n: usize,
    max_order: u32,
    take: Take,
    step: Option<Reading>,
    reference: Vec<f32>,
    inputs: Vec<Vec<f32>>,
    /// Ended: nothing more is read or reported.
    ended: bool,
    to: Sender<ControlMsg>,
}

impl Stepper {
    /// A job reading `take` with an `n`-point analysis at `fs`.
    pub(crate) fn new(
        id: LevelStepsId,
        fs: f64,
        n: usize,
        take: Take,
        to: Sender<ControlMsg>,
    ) -> Self {
        let inputs = take.recorded.iter().map(|_| Vec::new()).collect();
        Self {
            id,
            fs,
            n,
            max_order: super::spectrum::HARMONIC_MAX_ORDER,
            take,
            step: None,
            reference: Vec::new(),
            inputs,
            ended: false,
            to,
        }
    }

    fn report(&mut self, step: u32, result: Result<StepRead, Failure>) {
        if result.is_err() {
            self.ended = true;
        }
        let _ = self.to.send(ControlMsg::LevelStepRead {
            id: self.id,
            step,
            result: Box::new(result),
        });
    }
}

impl Analysis for Stepper {
    fn freshness(&self) -> Option<super::fresh::Freshness> {
        // A run is stored by the run itself; nothing gates its result.
        None
    }

    fn result_generation(&self) -> Option<u64> {
        // Not an operand of math traces.
        None
    }

    fn push(&mut self, b: &Block) {
        if self.ended {
            return;
        }
        let step = self.step.as_ref().map_or(0, |s| s.cmd.step);
        if let Err(why) = self.take.follows(b, "while reading", "run it again") {
            self.report(step, Err((LevelStepsFailure::Dropout, why)));
            return;
        }
        let Some(s) = self.step.as_mut() else {
            return;
        };
        let at = s.cmd.from + s.read;
        if b.end_sample() <= at {
            return;
        }
        let skip = usize::try_from(at.saturating_sub(b.start_sample)).unwrap_or(usize::MAX);
        let take = usize::try_from(s.cmd.len - s.read).unwrap_or(usize::MAX);
        let n = usize::from(b.channels).max(1);
        self.reference.clear();
        for v in &mut self.inputs {
            v.clear();
        }
        for frame in b.data.chunks(n).skip(skip).take(take) {
            self.reference.push(frame[self.take.reference]);
            for (v, &i) in self.inputs.iter_mut().zip(&self.take.recorded) {
                v.push(frame[i]);
            }
        }
        let inputs: Vec<&[f32]> = self.inputs.iter().map(Vec::as_slice).collect();
        s.reader.push(&self.reference, &inputs);
        s.read += self.reference.len() as u64;
        if s.read >= s.cmd.len
            && let Some(s) = self.step.take()
        {
            self.report(s.cmd.step, Ok(s.reader.read()));
        }
    }

    fn command(&mut self, c: JobCmd) {
        if let JobCmd::LevelStep(cmd) = c {
            let len = usize::try_from(cmd.len).unwrap_or(usize::MAX);
            self.step = Some(Reading {
                cmd,
                reader: StepReader::new(
                    self.fs,
                    self.n,
                    len,
                    cmd.f0,
                    self.max_order,
                    self.take.recorded.len(),
                ),
                read: 0,
            });
        }
    }

    fn emit(&mut self, _e: &Emitter) -> Flush {
        Flush::Done
    }

    fn capture(&mut self) -> Option<(StampArgs, ac2_proto::frame::FrameData)> {
        None
    }
}
