//! Sweep recorder: the reference and every measurement input of an `ir.capture` run, from the
//! moment it is attached until the whole train of sweeps (and the silence after the last
//! one) is in. It only records; the analysis runs on its own thread once the recording is
//! handed to the control thread, so this job never holds up the fan-out.
//!
//! Audio lost while recording (a gap in the sample counter, an xrun or overflow flag, or the
//! stream's own stamps moving against its count) ends the recording as a dropout: a sweep
//! deconvolved across a gap would show a wrong IR, never a missing one. A move of the stamps
//! is told only once it has held for a few seconds: a recording that ended inside those
//! seconds was handed on whole and is analysed across the move.

use std::sync::mpsc::Sender;

use ac2_proto::units::SweepId;

use super::{Analysis, Emitter, Flush, JobCmd, StampArgs};
use crate::control::ControlMsg;
use crate::fanout::Block;
use crate::sweep::Recording;

pub(crate) struct Recorder {
    id: SweepId,
    ref_idx: usize,
    mic_idx: Vec<usize>,
    /// Samples to record.
    total: usize,
    /// Samples before the first sweep can arrive at the latest (output → input latency).
    lead: usize,
    /// One sweep with its silence, samples.
    period: usize,
    repeats: u8,
    reference: Vec<f32>,
    measurements: Vec<Vec<f32>>,
    end: Option<u64>,
    /// The first sample to record: 0 records from the first block on.
    from: u64,
    /// Measured columns carrying another rig's audio, with their names.
    remote: Vec<(usize, String)>,
    reported: u8,
    done: bool,
    to: Sender<ControlMsg>,
}

impl Recorder {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        id: SweepId,
        ref_idx: usize,
        mic_idx: Vec<usize>,
        total: usize,
        lead: usize,
        period: usize,
        repeats: u8,
        to: Sender<ControlMsg>,
    ) -> Self {
        let measurements = mic_idx.iter().map(|_| Vec::with_capacity(total)).collect();
        Self {
            id,
            ref_idx,
            mic_idx,
            total,
            lead,
            period: period.max(1),
            repeats,
            reference: Vec::with_capacity(total),
            measurements,
            end: None,
            from: 0,
            remote: Vec::new(),
            reported: 0,
            done: false,
            to,
        }
    }

    /// Records from sample `from` on, with `remote` (column, name) read from the joined feed:
    /// a remote sample missing or moved within the train would deconvolve to a wrong IR.
    pub(crate) fn joined(mut self, from: u64, remote: Vec<(usize, String)>) -> Self {
        self.from = from;
        self.remote = remote;
        self
    }

    fn finish(&mut self, result: Result<Recording, String>) {
        self.done = true;
        let _ = self.to.send(ControlMsg::SweepRecorded {
            id: self.id,
            result: Box::new(result),
        });
    }
}

impl Analysis for Recorder {
    fn freshness(&self) -> Option<super::fresh::Freshness> {
        // Each run is stored as a trace by the run itself.
        None
    }

    fn result_generation(&self) -> Option<u64> {
        // Not an operand of math traces.
        None
    }

    fn push(&mut self, b: &Block) {
        if self.done {
            return;
        }
        if let Some(e) = self.end
            && (b.start_sample != e || b.flags.breaks_continuity())
        {
            self.finish(Err(format!(
                "{}; play the sweep again",
                super::broken_at(b, e, "during the sweep")
            )));
            return;
        }
        self.end = Some(b.end_sample());
        if b.end_sample() <= self.from {
            return;
        }
        if let Some((_, name)) = self.remote.iter().find(|(c, _)| b.marks.breaks(*c)) {
            self.finish(Err(format!(
                "remote input {name}: audio was lost during the sweep; play the sweep again"
            )));
            return;
        }
        let n = usize::from(b.channels).max(1);
        let want = self.total - self.reference.len();
        let skip = usize::try_from(self.from.saturating_sub(b.start_sample)).unwrap_or(usize::MAX);
        for frame in b.data.chunks(n).skip(skip).take(want) {
            self.reference.push(frame[self.ref_idx]);
            for (m, &i) in self.measurements.iter_mut().zip(&self.mic_idx) {
                m.push(frame[i]);
            }
        }
        let repeat = (self.reference.len().saturating_sub(self.lead) / self.period + 1)
            .min(usize::from(self.repeats));
        let repeat = u8::try_from(repeat).unwrap_or(self.repeats);
        if repeat > self.reported {
            self.reported = repeat;
            let _ = self.to.send(ControlMsg::SweepProgress {
                id: self.id,
                repeat,
            });
        }
        if self.reference.len() >= self.total {
            let r = Recording {
                reference: std::mem::take(&mut self.reference),
                measurements: std::mem::take(&mut self.measurements),
            };
            self.finish(Ok(r));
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

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_audio::BlockFlags;

    fn block(start: u64, frames: u32, flags: BlockFlags) -> Block {
        let data: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let n = (start + u64::from(i)) as f32;
                [n, -n, 0.5]
            })
            .collect();
        Block::new(start, frames, 3, flags, 0, data)
    }

    #[test]
    fn records_every_input_reports_progress_and_stops_at_the_length() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], 1000, 100, 400, 2, tx);
        let mut s = 0;
        while s < 1500 {
            r.push(&block(s, 128, BlockFlags::NONE));
            s += 128;
        }
        let msgs: Vec<ControlMsg> = rx.try_iter().collect();
        let repeats: Vec<u8> = msgs
            .iter()
            .filter_map(|m| match m {
                ControlMsg::SweepProgress { repeat, .. } => Some(*repeat),
                _ => None,
            })
            .collect();
        assert_eq!(repeats, [1, 2]);
        let rec = msgs
            .into_iter()
            .find_map(|m| match m {
                ControlMsg::SweepRecorded { result, .. } => Some(*result),
                _ => None,
            })
            .expect("recorded")
            .expect("ok");
        assert_eq!(rec.reference.len(), 1000);
        assert_eq!(rec.reference[999], -999.0);
        assert_eq!(rec.measurements.len(), 2);
        assert_eq!(rec.measurements[0][999], 999.0);
        assert_eq!(rec.measurements[1].len(), 1000);
        assert_eq!(rec.measurements[1][999], 0.5);
    }

    /// The fan-out hands blocks over per period, per spectrum hop or in batches: the
    /// recording is the same samples whatever their block shape.
    #[test]
    fn the_recording_does_not_depend_on_block_shapes() {
        let record = |sizes: &[u32]| {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], 5000, 100, 400, 3, tx);
            let mut s = 37;
            for &n in sizes.iter().cycle() {
                if s > 6000 {
                    break;
                }
                r.push(&block(s, n, BlockFlags::NONE));
                s += u64::from(n);
            }
            rx.try_iter()
                .find_map(|m| match m {
                    ControlMsg::SweepRecorded { result, .. } => Some(*result),
                    _ => None,
                })
                .expect("recorded")
                .expect("ok")
        };
        let one = record(&[128]);
        for sizes in [&[1u32][..], &[8192], &[64, 4096, 3, 1000], &[2048, 6144]] {
            let r = record(sizes);
            assert_eq!(r.reference, one.reference, "{sizes:?}");
            assert_eq!(r.measurements, one.measurements, "{sizes:?}");
        }
    }

    #[test]
    fn a_gap_ends_the_recording_as_a_dropout() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Recorder::new(SweepId(1), 0, vec![1], 1000, 100, 400, 1, tx);
        r.push(&block(0, 128, BlockFlags::NONE));
        r.push(&block(256, 128, BlockFlags::NONE));
        let failed = rx
            .try_iter()
            .any(|m| matches!(m, ControlMsg::SweepRecorded { result, .. } if result.is_err()));
        assert!(failed);
    }

    /// A block flagged for a move of the stream's own stamps follows the last one in the
    /// count, yet ends the recording: frames can be lost with no gap in it. The message says
    /// what moved rather than that audio was lost there.
    #[test]
    fn a_move_of_the_streams_stamps_ends_the_recording_and_says_so() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Recorder::new(SweepId(1), 0, vec![1], 1000, 100, 400, 1, tx);
        r.push(&block(0, 128, BlockFlags::NONE));
        let moved = BlockFlags::DISCONTINUITY | BlockFlags::STAMPS_MOVED;
        r.push(&block(128, 128, moved));
        let err = rx
            .try_iter()
            .find_map(|m| match m {
                ControlMsg::SweepRecorded { result, .. } => result.err(),
                _ => None,
            })
            .expect("failed");
        assert_eq!(
            err,
            "the stream's capture stamps moved against its frame count during the sweep \
             (frames lost, or the capture path's delay changed), in the seconds up to sample \
             128; play the sweep again"
        );
    }

    fn recorded(rx: &std::sync::mpsc::Receiver<ControlMsg>) -> Option<Result<Recording, String>> {
        rx.try_iter().find_map(|m| match m {
            ControlMsg::SweepRecorded { result, .. } => Some(*result),
            _ => None,
        })
    }

    /// The joined feed starts with audio held back by the link offset: the recording still
    /// starts at the sample it was anchored to and runs its whole length from there.
    #[test]
    fn a_joined_recording_starts_at_its_anchor() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], 1000, 100, 400, 2, tx)
            .joined(500, vec![(2, "rig-b In 2".into())]);
        let mut s = 37;
        while s < 1600 {
            r.push(&block(s, 128, BlockFlags::NONE));
            s += 128;
        }
        let rec = recorded(&rx).expect("recorded").expect("ok");
        assert_eq!(rec.reference.len(), 1000);
        assert_eq!(rec.reference[0], -500.0);
        assert_eq!(rec.reference[999], -1499.0);
        assert_eq!(rec.measurements[0][0], 500.0);
    }

    /// A remote sample missing or a move of the remote map ends the run, naming the input;
    /// a mark on audio before the anchor or on a column not recorded does not.
    #[test]
    fn a_break_of_the_remote_column_ends_the_recording() {
        for slip in [false, true] {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut r = Recorder::new(SweepId(1), 0, vec![1, 2], 1000, 100, 400, 1, tx)
                .joined(256, vec![(2, "rig-b In 2".into())]);
            let mut early = block(0, 128, BlockFlags::NONE);
            early.marks.gap_span(2, 0..10);
            r.push(&early);
            r.push(&block(128, 128, BlockFlags::NONE));
            let mut other = block(256, 128, BlockFlags::NONE);
            other.marks.gap_span(1, 0..10);
            r.push(&other);
            assert!(recorded(&rx).is_none());
            let mut broken = block(384, 128, BlockFlags::NONE);
            if slip {
                broken.marks.slip(2, 3);
            } else {
                broken.marks.gap_span(2, 5..9);
            }
            r.push(&broken);
            let err = recorded(&rx).expect("ended").expect_err("failed");
            assert_eq!(
                err,
                "remote input rig-b In 2: audio was lost during the sweep; play the sweep again"
            );
        }
    }
}
