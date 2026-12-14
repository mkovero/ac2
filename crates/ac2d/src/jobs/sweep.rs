//! Sweep recorder: the reference and every measurement input of an `ir.capture` run, from the
//! moment it is attached until the whole train of sweeps (and the silence after the last
//! one) is in. A run of several levels plays one train of every level's sweeps; the recorder
//! hands each level's part on as soon as it is in, the part laid out as a one-level run's
//! recording (the lead, then its sweeps with their silences), and keeps no more than the
//! part under way, so a long list of levels holds one level's audio at a time. It only
//! records; the analysis runs on its own thread once a part is handed to the control
//! thread, so this job never holds up the fan-out.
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

/// How a run's train is laid out, in samples.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Layout {
    /// Samples before the first sweep can arrive at the latest (output → input latency).
    pub(crate) lead: usize,
    /// One sweep with its silence.
    pub(crate) period: usize,
    /// Sweeps per level.
    pub(crate) repeats: u8,
    /// Levels, played one after another.
    pub(crate) levels: u8,
}

impl Layout {
    /// One level's sweeps with their silences: where each level starts after the one before.
    fn stride(self) -> usize {
        usize::from(self.repeats) * self.period
    }

    /// One level's part: the lead before its first sweep, then its sweeps.
    fn part(self) -> usize {
        self.lead + self.stride()
    }

    /// The whole recording.
    fn total(self) -> usize {
        self.lead + usize::from(self.levels) * self.stride()
    }
}

pub(crate) struct Recorder {
    id: SweepId,
    ref_idx: usize,
    mic_idx: Vec<usize>,
    layout: Layout,
    /// The part under way and what of the next has come in: the recording from `base` on.
    reference: Vec<f32>,
    measurements: Vec<Vec<f32>>,
    /// Samples of the recording dropped from the front of the buffers.
    base: usize,
    /// Levels whose part was handed on.
    handed: u8,
    end: Option<u64>,
    /// The first sample to record: 0 records from the first block on.
    from: u64,
    /// Measured columns carrying another rig's audio, with their names.
    remote: Vec<(usize, String)>,
    /// Sweeps reported started, over every level.
    reported: usize,
    done: bool,
    to: Sender<ControlMsg>,
}

impl Recorder {
    pub(crate) fn new(
        id: SweepId,
        ref_idx: usize,
        mic_idx: Vec<usize>,
        layout: Layout,
        to: Sender<ControlMsg>,
    ) -> Self {
        let layout = Layout {
            period: layout.period.max(1),
            repeats: layout.repeats.max(1),
            levels: layout.levels.max(1),
            ..layout
        };
        let cap = layout.part() + layout.period;
        let measurements = mic_idx.iter().map(|_| Vec::with_capacity(cap)).collect();
        Self {
            id,
            ref_idx,
            mic_idx,
            layout,
            reference: Vec::with_capacity(cap),
            measurements,
            base: 0,
            handed: 0,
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

    /// The recording ends with an error at the level under way: nothing more is handed on.
    fn fail(&mut self, msg: String) {
        self.done = true;
        let _ = self.to.send(ControlMsg::SweepRecorded {
            id: self.id,
            level: self.handed + 1,
            result: Box::new(Err(msg)),
        });
    }

    /// Hands on every level whose part is in. A level's part overlaps the next one's by the
    /// lead: the next level's lead is the silence at the end of this one.
    fn hand_on(&mut self) {
        let l = self.layout;
        while self.handed < l.levels && self.reference.len() >= l.part() {
            self.handed += 1;
            let last = self.handed == l.levels;
            let part = |v: &mut Vec<f32>| {
                if last {
                    v.truncate(l.part());
                    std::mem::take(v)
                } else {
                    let p = v[..l.part()].to_vec();
                    v.drain(..l.stride());
                    p
                }
            };
            let r = Recording {
                reference: part(&mut self.reference),
                measurements: self.measurements.iter_mut().map(part).collect(),
            };
            self.base += l.stride();
            self.done = last;
            let _ = self.to.send(ControlMsg::SweepRecorded {
                id: self.id,
                level: self.handed,
                result: Box::new(Ok(r)),
            });
        }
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
            self.fail(format!(
                "{}; play the sweep again",
                super::broken_at(b, e, "during the sweep")
            ));
            return;
        }
        self.end = Some(b.end_sample());
        if b.end_sample() <= self.from {
            return;
        }
        if let Some((_, name)) = self.remote.iter().find(|(c, _)| b.marks.breaks(*c)) {
            let msg = format!(
                "remote input {name}: audio was lost during the sweep; play the sweep again"
            );
            self.fail(msg);
            return;
        }
        let n = usize::from(b.channels).max(1);
        let l = self.layout;
        let recorded = self.base + self.reference.len();
        let want = l.total().saturating_sub(recorded);
        let skip = usize::try_from(self.from.saturating_sub(b.start_sample)).unwrap_or(usize::MAX);
        for frame in b.data.chunks(n).skip(skip).take(want) {
            self.reference.push(frame[self.ref_idx]);
            for (m, &i) in self.measurements.iter_mut().zip(&self.mic_idx) {
                m.push(frame[i]);
            }
        }
        let recorded = self.base + self.reference.len();
        let sweeps = usize::from(l.levels) * usize::from(l.repeats);
        let started = (recorded.saturating_sub(l.lead) / l.period + 1).min(sweeps);
        if started > self.reported {
            self.reported = started;
            let at = started - 1;
            let r = usize::from(l.repeats);
            let _ = self.to.send(ControlMsg::SweepProgress {
                id: self.id,
                level: u8::try_from(at / r + 1).unwrap_or(l.levels),
                repeat: u8::try_from(at % r + 1).unwrap_or(l.repeats),
            });
        }
        self.hand_on();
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

    /// Lead 100, period 400.
    fn layout(repeats: u8, levels: u8) -> Layout {
        Layout {
            lead: 100,
            period: 400,
            repeats,
            levels,
        }
    }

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
        let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], layout(2, 1), tx);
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
        assert_eq!(rec.reference.len(), 900);
        assert_eq!(rec.reference[899], -899.0);
        assert_eq!(rec.measurements.len(), 2);
        assert_eq!(rec.measurements[0][899], 899.0);
        assert_eq!(rec.measurements[1].len(), 900);
        assert_eq!(rec.measurements[1][899], 0.5);
    }

    /// Each level's part is handed on as it is in, laid out as a one-level recording: its
    /// lead (the end of the level before) and its own sweeps.
    #[test]
    fn hands_on_each_levels_part_as_it_is_in() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Recorder::new(SweepId(1), 1, vec![0], layout(2, 3), tx);
        let mut s = 0;
        while s < 2600 {
            r.push(&block(s, 128, BlockFlags::NONE));
            s += 128;
        }
        let msgs: Vec<ControlMsg> = rx.try_iter().collect();
        let progress: Vec<(u8, u8)> = msgs
            .iter()
            .filter_map(|m| match m {
                ControlMsg::SweepProgress { level, repeat, .. } => Some((*level, *repeat)),
                _ => None,
            })
            .collect();
        assert_eq!(progress, [(1, 1), (1, 2), (2, 1), (2, 2), (3, 1), (3, 2)]);
        let parts: Vec<(u8, Recording)> = msgs
            .into_iter()
            .filter_map(|m| match m {
                ControlMsg::SweepRecorded { level, result, .. } => Some((level, result.ok()?)),
                _ => None,
            })
            .collect();
        assert_eq!(parts.len(), 3);
        for (k, (level, rec)) in parts.iter().enumerate() {
            assert_eq!(usize::from(*level), k + 1);
            assert_eq!(rec.reference.len(), 900);
            let first = (k * 800) as f32;
            assert_eq!(rec.reference[0], -first);
            assert_eq!(rec.reference[899], -(first + 899.0));
            assert_eq!(rec.measurements[0][899], first + 899.0);
        }
    }

    /// The fan-out hands blocks over per period, per spectrum hop or in batches: the
    /// recording is the same samples whatever their block shape.
    #[test]
    fn the_recording_does_not_depend_on_block_shapes() {
        let record = |sizes: &[u32]| {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], layout(3, 1), tx);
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
        let mut r = Recorder::new(SweepId(1), 0, vec![1], layout(1, 1), tx);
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
        let mut r = Recorder::new(SweepId(1), 0, vec![1], layout(1, 1), tx);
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
        let mut r = Recorder::new(SweepId(1), 1, vec![0, 2], layout(2, 1), tx)
            .joined(500, vec![(2, "rig-b In 2".into())]);
        let mut s = 37;
        while s < 1600 {
            r.push(&block(s, 128, BlockFlags::NONE));
            s += 128;
        }
        let rec = recorded(&rx).expect("recorded").expect("ok");
        assert_eq!(rec.reference.len(), 900);
        assert_eq!(rec.reference[0], -500.0);
        assert_eq!(rec.reference[899], -1399.0);
        assert_eq!(rec.measurements[0][0], 500.0);
    }

    /// A remote sample missing or a move of the remote map ends the run, naming the input;
    /// a mark on audio before the anchor or on a column not recorded does not.
    #[test]
    fn a_break_of_the_remote_column_ends_the_recording() {
        for slip in [false, true] {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut r = Recorder::new(SweepId(1), 0, vec![1, 2], layout(1, 1), tx)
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
