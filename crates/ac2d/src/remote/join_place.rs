//! Where each tracked input of a joined block comes from (`docs/design/tracked-clocks.md`
//! §3.2): the resampler at the position the rig's servo hands out, or, in a block the servo
//! does not place, the count path's ring, so a single-channel use of the input never loses
//! audio that arrived.

use std::time::Instant;

use ac2_proto::model::Anchor;

use super::super::track_input::Pulled;
use super::{Joiner, margin_seen, realign};
use crate::fanout::Block;
use crate::remote::ColumnMarks;

impl Joiner {
    /// The tracked inputs' outputs for block `b`, pulled where each rig's servo places it. A
    /// block of an engaged rig that the servo does not place (still acquiring, a pull before
    /// the retained input or wholly past the input arrived) and the hand-over block come
    /// from the count path, marked `count_placed`; a change between the two paths, either
    /// way, is marked `switched`.
    pub(super) fn place(&mut self, b: &Block, now: Instant, marks: &mut ColumnMarks) {
        let frames = b.frames as usize;
        for (r, rig) in self.rigs.iter_mut().enumerate() {
            self.placing[r] = rig.track.block(b.start_sample, frames);
        }
        let column = |slot: usize| u16::try_from(self.local_columns + slot).unwrap_or(u16::MAX);
        for (s, i) in self.inputs.iter_mut().enumerate() {
            i.pulled = None;
            i.hole = None;
            let rig = &mut self.rigs[i.rig];
            let (Some(placing), Some(t)) = (&self.placing[i.rig], &mut i.track) else {
                i.counted = false;
                continue;
            };
            let col = column(s);
            if !t.on_track {
                if !t.live() || i.anchor != Some(Anchor::SystemTime) {
                    i.counted = false;
                    continue;
                }
                // The hand-over: this block still from the count path, as the blocks before
                // it, the servo's from the next.
                t.on_track = true;
                i.counted = true;
                marks.count_placed(col);
                continue;
            }
            let pulled = match *placing {
                Ok((pos, step)) => match t.pull(pos, step, frames, self.rate) {
                    Pulled::Out { n, margin, hole } if n > 0 => Some((n, margin, hole, pos)),
                    Pulled::Out { .. } => {
                        // None of the block's input has arrived where the servo places it: a
                        // placement that stays ahead of the audio leaves the column to the
                        // count path, as one before the retained audio does.
                        rig.track.faulted();
                        None
                    }
                    Pulled::Head => None,
                    Pulled::Fault => {
                        if !std::mem::replace(&mut rig.track.warned, true) {
                            tracing::warn!(
                                "remote input {}: the clock servo placed it before its retained audio; it is taken as counted",
                                i.slot
                            );
                        }
                        rig.track.faulted();
                        None
                    }
                },
                Err(_) => None,
            };
            let Some((n, margin, hole, pos)) = pulled else {
                // k stays where the servo last placed the input: the count path takes over
                // from there.
                if !std::mem::replace(&mut i.counted, true) {
                    marks.switched(col);
                }
                marks.count_placed(col);
                continue;
            };
            margin_seen(i, margin, now);
            i.hole = hole;
            i.pulled = Some(n);
            // local = remote + k, to the nearest sample of the servo's position.
            let k = b.start_sample as i64 - pos.index() as i64 - i64::from(pos.fraction() >= 0.5);
            let by = realign(i, k);
            if std::mem::take(&mut i.counted) {
                marks.switched(col);
                if by != 0 {
                    marks.slip(col, by);
                }
            }
            if let Some(ppb) = rig.track.mark() {
                marks.tracked(col, ppb);
            }
        }
        for rig in &mut self.rigs {
            rig.track.placed(b.start_sample);
        }
    }
}
