//! Dynamics job: feeds the reference and every measured input of a `dynamics.run` to the
//! streaming analysis as the audio arrives, publishes the rests it finds recovered to the
//! programme source (one atomic store), reports progress, and hands the result to the
//! control thread once the last rest is in. Only the step in progress is kept, inside the
//! analysis; nothing here holds the whole run.
//!
//! Audio lost while recording (a gap in the sample counter, an xrun or overflow flag, or the
//! stream's own stamps moving against its count) ends the run as a dropout: an edge or a
//! release time measured across a gap would be wrong, never missing. A move of the stamps is
//! told only once it has held for a few seconds: a run that ended inside those seconds was
//! already analysed across the move.

use std::sync::mpsc::Sender;

use ac2_core::dynamics::{Analyser, DynamicsError, Phase, Release};
use ac2_proto::model::DynamicsFailure;
use ac2_proto::units::DynamicsId;
use ac2_scene::not_measured::{self, Stimulus};

use super::{Analysis, Emitter, Flush, JobCmd, StampArgs};
use crate::control::ControlMsg;
use crate::fanout::Block;

/// Why a run ended without a result, with the detail for the operator.
pub(crate) type Failure = (DynamicsFailure, String);

pub(crate) struct Recorder {
    id: DynamicsId,
    ref_idx: usize,
    in_idx: Vec<usize>,
    analyser: Option<Analyser>,
    release: Release,
    reference: Vec<f32>,
    inputs: Vec<Vec<f32>>,
    end: Option<u64>,
    /// The first sample to analyse: 0 analyses from the first block on.
    from: u64,
    /// Measured columns carrying another rig's audio, with their names.
    remote: Vec<(usize, String)>,
    /// The measured inputs as a run's texts name them, in feed order.
    titles: Vec<String>,
    phase: Phase,
    to: Sender<ControlMsg>,
}

impl Recorder {
    pub(crate) fn new(
        id: DynamicsId,
        ref_idx: usize,
        in_idx: Vec<usize>,
        titles: Vec<String>,
        analyser: Analyser,
        release: Release,
        to: Sender<ControlMsg>,
    ) -> Self {
        let inputs = in_idx.iter().map(|_| Vec::new()).collect();
        Self {
            id,
            ref_idx,
            in_idx,
            analyser: Some(analyser),
            release,
            reference: Vec::new(),
            inputs,
            end: None,
            from: 0,
            remote: Vec::new(),
            titles,
            phase: Phase::Waiting,
            to,
        }
    }

    /// Analyses from sample `from` on, with `remote` (column, name) read from the joined
    /// feed: an edge or a release time measured across a remote sample missing or moved would
    /// be wrong.
    pub(crate) fn joined(mut self, from: u64, remote: Vec<(usize, String)>) -> Self {
        self.from = from;
        self.remote = remote;
        self
    }

    fn finish(&mut self, result: Result<ac2_core::dynamics::DynamicsResult, Failure>) {
        self.analyser = None;
        let _ = self.to.send(ControlMsg::DynamicsDone {
            id: self.id,
            result: Box::new(result),
        });
    }
}

/// The run's failure for an analysis error; `titles` name the measured inputs.
pub(crate) fn failure(e: &DynamicsError, titles: &[String]) -> Failure {
    let reason = match e {
        DynamicsError::NoReference => DynamicsFailure::NoReference,
        DynamicsError::PilotNotBelowThreshold { .. } => DynamicsFailure::PilotNotBelowThreshold,
        DynamicsError::Mismatch(_) => DynamicsFailure::Mismatch,
        DynamicsError::NoCarrier { input } => {
            let msg = match titles.get(*input) {
                Some(t) => not_measured::text(std::slice::from_ref(t), &Stimulus::Programme),
                None => e.to_string(),
            };
            return (DynamicsFailure::NoStimulus, msg);
        }
    };
    (reason, e.to_string())
}

impl Analysis for Recorder {
    fn freshness(&self) -> Option<super::fresh::Freshness> {
        // A run is stored by the run itself; nothing gates its result.
        None
    }

    fn result_generation(&self) -> Option<u64> {
        // Not an operand of math traces.
        None
    }

    fn push(&mut self, b: &Block) {
        if self.analyser.is_none() {
            return;
        }
        if let Some(e) = self.end
            && (b.start_sample != e || b.flags.breaks_continuity())
        {
            self.finish(Err((
                DynamicsFailure::Dropout,
                format!(
                    "{}; run it again",
                    super::broken_at(b, e, "while recording")
                ),
            )));
            return;
        }
        self.end = Some(b.end_sample());
        if b.end_sample() <= self.from {
            return;
        }
        if let Some((_, name)) = self.remote.iter().find(|(c, _)| b.marks.breaks(*c)) {
            let why = format!("remote input {name}: audio was lost while recording; run it again");
            self.finish(Err((DynamicsFailure::Dropout, why)));
            return;
        }
        let n = usize::from(b.channels).max(1);
        self.reference.clear();
        for v in &mut self.inputs {
            v.clear();
        }
        let skip = usize::try_from(self.from.saturating_sub(b.start_sample)).unwrap_or(usize::MAX);
        for frame in b.data.chunks(n).skip(skip) {
            self.reference.push(frame[self.ref_idx]);
            for (v, &i) in self.inputs.iter_mut().zip(&self.in_idx) {
                v.push(frame[i]);
            }
        }
        let Some(a) = self.analyser.as_mut() else {
            return;
        };
        let inputs: Vec<&[f32]> = self.inputs.iter().map(Vec::as_slice).collect();
        if let Err(e) = a.push(&self.reference, &inputs) {
            self.finish(Err(failure(&e, &self.titles)));
            return;
        }
        self.release.publish(a.released());
        let phase = a.phase();
        if phase != self.phase {
            self.phase = phase;
            let _ = self
                .to
                .send(ControlMsg::DynamicsProgress { id: self.id, phase });
        }
        if phase == Phase::Done
            && let Some(a) = self.analyser.take()
        {
            let r = a.finish().map_err(|e| failure(&e, &self.titles));
            self.finish(r);
        }
    }

    fn command(&mut self, _c: JobCmd) {}

    fn emit(&mut self, _e: &Emitter) -> Flush {
        Flush::Done
    }

    fn capture(&mut self) -> Option<(StampArgs, ac2_proto::frame::FrameData)> {
        None
    }
}
