//! Output columns: the samples a callback hands the device on chosen outputs, kept so the
//! same callback can append them to its capture block.
//!
//! A transfer against an output's own samples measures only what lies after the renderer
//! (device buffers, link, DA, chain, AD) if the column at capture index `i` is the sample
//! written at output index `i`. That holds where one callback serves both directions on
//! one counter, and only if the block is rendered before it is captured: the renderer
//! records into preallocated scratch, the capture push reads it back.

use crate::block::{BlockProducer, BlockStamp, PushOutcome};

/// The outputs captured as columns and the scratch holding the latest rendered block of
/// each. Allocated once at open; the callback only writes and reads it.
#[derive(Debug)]
pub(crate) struct OutputTaps {
    /// Stream output of each column, in column order.
    outputs: Box<[u16]>,
    /// `capacity` frames of all columns, interleaved by frame.
    buf: Box<[f32]>,
    capacity: usize,
    /// Start index and frame count of the block the scratch holds; `None` when the last
    /// rendered block did not fit and the scratch holds no whole block.
    held: Option<(u64, u32)>,
}

impl OutputTaps {
    /// No output columns: nothing is allocated or recorded.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self::new(&[], 0)
    }

    /// Columns for `outputs` (validated by the caller: each a stream output, no repeats),
    /// with room for callbacks of up to `max_frames` frames.
    pub(crate) fn new(outputs: &[u16], max_frames: usize) -> Self {
        let capacity = if outputs.is_empty() { 0 } else { max_frames };
        Self {
            outputs: outputs.into(),
            buf: vec![0.0; capacity * outputs.len()].into_boxed_slice(),
            capacity,
            held: None,
        }
    }

    /// Column count.
    pub(crate) fn columns(&self) -> usize {
        self.outputs.len()
    }

    /// Records frames `at..at + n` of a block from `value(frame, output)`, the sample the
    /// renderer hands the device. Frames past the capacity are not kept.
    #[inline]
    pub(super) fn record(
        &mut self,
        at: usize,
        n: usize,
        mut value: impl FnMut(usize, usize) -> f32,
    ) {
        let cols = self.outputs.len();
        if cols == 0 {
            return;
        }
        let end = (at + n).min(self.capacity);
        for f in at..end {
            for (j, &o) in self.outputs.iter().enumerate() {
                self.buf[f * cols + j] = value(f - at, usize::from(o));
            }
        }
    }

    /// Marks the scratch as holding the block `start_sample`, `frames` frames, if it fit.
    pub(super) fn finish(&mut self, start_sample: u64, frames: u32) {
        self.held = (frames as usize <= self.capacity).then_some((start_sample, frames));
    }

    /// Pushes a capture block of `inputs` input channels from `input(frame, channel)`,
    /// followed by the output columns. Called after the same callback's render: with no
    /// whole rendered block of exactly this start and length held (a callback larger than
    /// the scratch), the block is dropped and counted as a ring drop, since a column that
    /// is not the device's samples would be a wrong reference rather than a missing one.
    #[inline]
    pub(crate) fn push_capture(
        &self,
        producer: &mut BlockProducer,
        stamp: BlockStamp,
        inputs: usize,
        mut input: impl FnMut(usize, usize) -> f32,
    ) -> PushOutcome {
        let cols = self.outputs.len();
        if cols == 0 {
            return producer.push_with(stamp, input);
        }
        if self.held != Some((stamp.start_sample, stamp.frames)) {
            return producer.drop_block_unfilled(stamp.frames);
        }
        let buf = &self.buf;
        producer.push_with(stamp, |f, c| {
            if c < inputs {
                input(f, c)
            } else {
                buf[f * cols + (c - inputs)]
            }
        })
    }
}
