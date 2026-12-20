//! Output columns: the samples a callback hands the device on chosen outputs, kept so the
//! same callback can append them to its capture block.
//!
//! A transfer against an output's own samples measures only what lies after the renderer
//! (device buffers, link, DA, chain, AD) if the column at capture index `i` is the sample
//! written at output index `i`. That holds where one callback serves both directions on
//! one counter, and only if the block is rendered before it is captured: the renderer
//! records into preallocated scratch, the capture push reads it back.

use crate::block::{BlockProducer, BlockStamp, PushOutcome};

/// No column carries the output.
const NO_COLUMN: u16 = u16::MAX;

/// The outputs captured as columns and the scratch holding the latest rendered block of
/// each. Allocated once at open; the callback only writes and reads it.
#[derive(Debug)]
pub(crate) struct OutputTaps {
    /// Stream output of each column, in column order.
    outputs: Box<[u16]>,
    /// Column of each stream output up to the highest column, or [`NO_COLUMN`].
    column_of: Box<[u16]>,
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
    ///
    /// `max_frames` is each backend's stated bound, not a guarantee: JACK's period limit,
    /// ASIO's fixed buffer, and for Core Audio the device's buffer size range maximum or
    /// stated variable maximum, which no device here has verified. A larger callback is
    /// dropped and counted rather than refused at open, so a device whose cycles stay in
    /// bounds loses nothing.
    pub(crate) fn new(outputs: &[u16], max_frames: usize) -> Self {
        let capacity = if outputs.is_empty() { 0 } else { max_frames };
        let len = outputs.iter().max().map_or(0, |&o| usize::from(o) + 1);
        let mut column_of = vec![NO_COLUMN; len];
        for (j, &o) in outputs.iter().enumerate() {
            column_of[usize::from(o)] = j as u16;
        }
        Self {
            outputs: outputs.into(),
            column_of: column_of.into_boxed_slice(),
            buf: vec![0.0; capacity * outputs.len()].into_boxed_slice(),
            capacity,
            held: None,
        }
    }

    /// Keeps `v`, the sample the renderer hands the device on `output` at `frame` of the
    /// block. Outputs that are no column, and frames past the capacity, are not kept.
    #[inline]
    pub(super) fn store(&mut self, frame: usize, output: usize, v: f32) {
        if let Some(&j) = self.column_of.get(output)
            && j != NO_COLUMN
            && frame < self.capacity
        {
            self.buf[frame * self.outputs.len() + usize::from(j)] = v;
        }
    }

    /// Replaces each held sample by `device(frame, output, v)`: what the device holds after
    /// the backend converted `v` to its sample format, for a backend whose format is not
    /// `f32`. Called after the render, before the capture push.
    #[inline]
    #[cfg_attr(not(any(test, windows)), allow(dead_code))]
    pub(crate) fn map_held(&mut self, mut device: impl FnMut(usize, usize, f32) -> f32) {
        let cols = self.outputs.len();
        let Some((_, frames)) = self.held else {
            return;
        };
        for f in 0..frames as usize {
            for (j, &o) in self.outputs.iter().enumerate() {
                let v = &mut self.buf[f * cols + j];
                *v = device(f, usize::from(o), *v);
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
    /// the scratch), the block is dropped and counted apart from ring drops
    /// ([`TransportStats::blocks_oversize`](crate::TransportStats)), since a column that is
    /// not the device's samples would be a wrong reference rather than a missing one.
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
            return producer.drop_block_oversize(stamp.frames);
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
