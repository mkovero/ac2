//! Where each tracked input of a joined block comes from (`docs/design/tracked-clocks.md`
//! §3.2): the resampler at the position the rig's servo hands out, or, in a block the servo
//! does not place, the count path's ring, so a single-channel use of the input never loses
//! audio that arrived.

use std::time::Instant;

use ac2_proto::model::{Anchor, ArrivalReason};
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
                marks.count_placed(col, rig.rig, i.k);
                continue;
            }
            // Stamps set aside after a step leave the servo coasting on a rate a rate step
            // may have made wrong: no placement from it is vouched for, so the count path's
            // exact samples are what the column holds.
            let held = rig.track.held();
            let pulled = match *placing {
                _ if held => {
                    rig.track.counted_held(ring_has);
                    None
                }
                Ok((pos, step)) => match t.pull(pos, step, frames, self.rate) {
                    // Wholly placed, or the part that arrived where the count path holds
                    // none of it either (a frame on its way: the rest a gap).
                    Pulled::Out { n, margin, hole } if n == frames || (n > 0 && !ring_has) => {
                        Some((n, margin, hole, pos))
                    }
                    Pulled::Out { n, margin, .. } => {
                        // Not all of the block's input has arrived where the servo places it.
                        // Where the count path holds the whole block, the servo places beyond
                        // the audio held and the column falls back on the ring, which loses
                        // nothing.
                        if n == 0 && !ring_has && !i.counted {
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
                marks.count_placed(col, rig.rig, i.k);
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
                // Not counted in the input's slips: no audio of it was lost, the servo took
                // over.
                if std::mem::take(&mut i.handing) && by != 0 {
                    marks.slip(col, by);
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
                tracing::warn!(
                    "{}'s capture stamps place its audio outside what arrived: its inputs re-anchor",
                    self.rigs[r].rig
                );
                self.reanchor(r, now, true);
            }
        }
    }

    /// Inputs on arrival because the system clocks disagreed go back to system time once
    /// the clocks agree, by a step or a slew: when each second's least age of the rig's
    /// frames by system time (`placed`, this frame's capture; none without a synced clock or
    /// a map) has lain one hand-off inside the anchor's own span for the wait. Each
    /// second also says how far apart the clocks are now.
    pub(super) fn redecide(&mut self, r: usize, frames: u32, placed: Option<f64>, now: Instant) {
        let mut anchored = self
            .inputs
            .iter()
            .filter(|i| i.rig == r && i.k.is_some())
            .peekable();
        let disagreeing = anchored.peek().is_some()
            && anchored.all(|i| {
                matches!(
                    i.anchor,
                    Some(Anchor::Arrival {
                        reason: ArrivalReason::ClocksDisagree { .. }
                    })
                )
            });
        let (latest, rate) = (self.latest, self.rate);
        let (link, period) = (self.link as i64, i64::from(self.period));
        let rig = &mut self.rigs[r];
        let a = &mut rig.agree;
        let Some(l) = placed.filter(|l| disagreeing && *l >= 0.0) else {
            a.since = None;
            a.second = None;
            return;
        };
        // How long before now the frame's end was captured, by system time, as the anchor
        // reads it.
        let age = latest as i64 - (l.round() as i64 + i64::from(frames));
        let (from, least) = a.second.get_or_insert((latest, age));
        *least = (*least).min(age);
        if ((latest - *from) as f64) < rate {
            return;
        }
        let (from, least) = (*from, *least);
        a.second = None;
        rig.disagree = if least < -period {
            Some((-least - period) as f64 / rate)
        } else if least > link {
            Some(-(least - link) as f64 / rate)
        } else {
            None
        };
        // One hand-off inside the anchor's span on either side, so a clock that agrees only
        // at its edge, where one second's delivery decides, never re-anchors.
        if !(0..=link - period).contains(&least) {
            a.since = None;
            return;
        }
        let since = *a.since.get_or_insert(from);
        if ((latest - since) as f64) < a.wait_s * rate {
            return;
        }
        a.since = None;
        a.pending = true;
        tracing::info!(
            "the system clocks of {} agree again: its inputs re-anchor on system time",
            rig.rig
        );
        self.reanchor(r, now, false);
    }

    /// `r`'s inputs re-anchor as a new stream of the rig does: `forward`, the servo placed
    /// its audio outside what arrived ([`super::super::track::REANCHOR_S`]), whose next one
    /// waits longer; else the clocks agree again. They anchor on system time where the clocks
    /// are within the link offset (the servo started afresh), else on arrival with how far
    /// apart they are. The move of each input's map is one slip.
    fn reanchor(&mut self, r: usize, now: Instant, forward: bool) {
        let rig = &mut self.rigs[r];
        rig.since = Some(now);
        rig.long = RateWindow::new(self.rate, CROSS_LONG_S, CROSS_STEP_S);
        rig.short = RateWindow::new(self.rate, CROSS_SHORT_S, CROSS_STEP_S);
        rig.window_gap = false;
        if forward {
            rig.track.bump_reanchored();
        } else {
            rig.track.bump();
        }
        for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
            let was = i.k;
            i.restart();
            i.reanchored_from = was;
            i.counted = false;
            i.rejoin = true;
        }
    }
}

/// The wait for clocks that agree again before inputs on arrival re-anchor on system time:
/// the stamp line's minute plus slack, so a step's ramp is behind it.
const AGREE_S: f64 = 90.0;
/// Each re-anchor that found the clocks disagreeing after all doubles the wait, up to this.
const AGREE_MAX_S: f64 = 3600.0;

/// Whether a rig's inputs on arrival for clocks that disagreed may go back to system time.
#[derive(Debug)]
pub(super) struct Agreeing {
    /// This rig's index from which every second's least age lay in the inner band.
    since: Option<u64>,
    /// The second being read: its first index of this rig, and the least age, in samples,
    /// of the rig's frames placed in it.
    second: Option<(u64, i64)>,
    wait_s: f64,
    /// A re-anchor for agreeing clocks has yet to anchor.
    pending: bool,
}

impl Agreeing {
    pub(super) fn new() -> Self {
        Self {
            since: None,
            second: None,
            wait_s: AGREE_S,
            pending: false,
        }
    }

    /// An input of the rig anchored; `disagree`: on arrival for clocks that disagree.
    pub(super) fn anchored(&mut self, disagree: bool) {
        if std::mem::take(&mut self.pending) {
            self.wait_s = if disagree {
                (self.wait_s * 2.0).min(AGREE_MAX_S)
            } else {
                AGREE_S
            };
        }
    }
}
