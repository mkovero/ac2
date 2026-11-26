//! Where each tracked input of a joined block comes from (`docs/design/tracked-clocks.md`
//! §3.2): the resampler at the position the rig's servo hands out, or, in a block the servo
//! does not place, the count path's ring, so a single-channel use of the input never loses
//! audio that arrived.

use std::time::Instant;

use ac2_proto::model::Anchor;
use ac2_resampler::servo::NotReady;

use super::super::track_input::Pulled;
use super::{CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S, Joiner, margin_seen, realign};
use crate::fanout::Block;
use crate::remote::ColumnMarks;
use ac2_core::clock_rate::RateWindow;

impl Joiner {
    /// The tracked inputs' outputs for block `b`, pulled where each rig's servo places it. A
    /// block of an engaged rig that the servo does not place (still acquiring, a pull before
    /// the retained input or wholly past the input arrived where the count path holds it,
    /// stamps set aside after a step) and the hand-over block come from the count path,
    /// marked `count_placed`; a change between the two paths, either way, is marked
    /// `switched`.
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
            // The count path's ring holds the whole block: the column can fall back on it.
            let ring_has = i.ring_end() >= b.end_sample();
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
                i.handing = true;
                marks.count_placed(col, rig.rig);
                continue;
            }
            // Stamps set aside after a step leave the servo coasting on a rate a rate step
            // may have made wrong: no placement from it is vouched for, so the count path's
            // exact samples are what the column holds.
            let held = rig.track.held();
            let pulled = match *placing {
                _ if held => None,
                Ok((pos, step)) => match t.pull(pos, step, frames, self.rate) {
                    Pulled::Out { n, margin, hole } if n > 0 => Some((n, margin, hole, pos)),
                    Pulled::Out { margin, .. } => {
                        // None of the block's input has arrived where the servo places it.
                        if !ring_has && !i.counted {
                            // Nor has it where the count path holds it (a frame later than
                            // the link offset): a stall on the link, not the servo's
                            // placement. The column stays the servo's, a gap, rather than
                            // switching paths for nothing.
                            margin_seen(i, margin, now);
                            i.pulled = Some(0);
                            if let Some(ppb) = rig.track.mark() {
                                marks.tracked(col, ppb);
                            }
                            continue;
                        }
                        rig.track.faulted(ring_has);
                        None
                    }
                    Pulled::Head => {
                        // Before the resampler's base: after its reset only for the kernel's
                        // history, so one that lasts is a placement the servo cannot reach.
                        rig.track.faulted(ring_has);
                        None
                    }
                    Pulled::Fault => {
                        if !std::mem::replace(&mut rig.track.warned, true) {
                            tracing::warn!(
                                "remote input {}: the clock servo placed it before its retained audio; it is taken as counted",
                                i.slot
                            );
                        }
                        rig.track.faulted(ring_has);
                        None
                    }
                },
                Err(NotReady::Acquiring) => None,
                Err(NotReady::OutOfRange) => {
                    // Before the rig's index 0: a placement no audio will ever fill.
                    rig.track.faulted(ring_has);
                    None
                }
            };
            let Some((n, margin, hole, pos)) = pulled else {
                // k stays where the servo last placed the input: the count path takes over
                // from there.
                if !std::mem::replace(&mut i.counted, true) {
                    marks.switched(col);
                }
                marks.count_placed(col, rig.rig);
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
                // Only the hand-over moves the input's map: k was the anchor's, the servo's
                // place is the drift since apart. After a counted stretch the servo places
                // the input where it would have had it placed throughout, so what k moves by
                // (the drift over the stretch, a span the rig lost) moved the counted audio
                // only, which no relation across the rigs used.
                if std::mem::take(&mut i.handing) && by != 0 {
                    marks.slip(col, by);
                    i.slips += 1;
                    i.last_slip = Some(by);
                    tracing::info!(
                        "remote input {}: on the clock servo, its map moved {by} samples",
                        i.slot
                    );
                }
            }
            if let Some(ppb) = rig.track.mark() {
                marks.tracked(col, ppb);
            }
        }
        for rig in &mut self.rigs {
            rig.track.placed(b.start_sample);
        }
        for r in 0..self.rigs.len() {
            if self.rigs[r].track.wants_reanchor(self.latest) {
                self.reanchor(r, now);
            }
        }
    }

    /// The servo has placed `r`'s audio outside what this rig holds of it for
    /// [`super::super::track::REANCHOR_S`] (a system clock stepped by more than that audio):
    /// its inputs re-anchor as a new stream of the rig does, once in its incarnation. They
    /// anchor on system time again where the clocks are back within the link offset (and
    /// the servo is started afresh), else on arrival with how far apart they are. The move
    /// of each input's map is one slip.
    fn reanchor(&mut self, r: usize, now: Instant) {
        let rig = &mut self.rigs[r];
        tracing::warn!(
            "{}'s capture stamps place its audio outside what this rig holds of it: its inputs re-anchor",
            rig.rig
        );
        rig.since = Some(now);
        rig.long = RateWindow::new(self.rate, CROSS_LONG_S, CROSS_STEP_S);
        rig.short = RateWindow::new(self.rate, CROSS_SHORT_S, CROSS_STEP_S);
        rig.window_gap = false;
        rig.track.bump_reanchored();
        for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
            let was = i.k;
            i.restart();
            i.reanchored_from = was;
            i.counted = false;
            i.rejoin = true;
        }
    }
}
