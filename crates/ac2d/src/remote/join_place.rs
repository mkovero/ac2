//! Where each tracked input of a joined block comes from (`docs/design/tracked-clocks.md`
//! §3.2): the resampler at the position the rig's servo hands out, or, in a block the servo
//! does not place, the count path's ring, so a single-channel use of the input never loses
//! audio that arrived.

use std::time::Instant;

use ac2_proto::model::{Anchor, ArrivalReason};
use ac2_resampler::servo::NotReady;

use super::super::track_input::Pulled;
use super::{
    CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S, Joiner, margin_seen, realign, realign_held,
};
use crate::fanout::Block;
use crate::remote::ColumnMarks;
use ac2_core::clock_rate::RateWindow;

/// A return to the servo after a counted stretch this long is told in the journal: a hold
/// or a re-acquire lasts this long at least, while a block or two the servo placed beyond
/// the audio held (which the count path covers) would be a line per block.
const BACK_LOGGED_S: f64 = 1.0;

/// The remote rig's index at local index `end` on the count path's map `k` (local = remote
/// + k).
fn remote_end(end: u64, k: Option<i64>) -> Option<u64> {
    u64::try_from(end as i64 - k?).ok()
}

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
                if let Some(end) = remote_end(b.end_sample(), i.k) {
                    t.read_to(end);
                }
                i.counted = true;
                i.counted_from = b.start_sample;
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
                    Pulled::Out {
                        n,
                        margin,
                        hole,
                        need,
                    } if n == frames || (n > 0 && !ring_has) => Some((n, margin, hole, pos, need)),
                    Pulled::Out {
                        n, margin, need, ..
                    } => {
                        // Not all of the block's input has arrived where the servo places it.
                        // Where the count path holds the whole block, the servo places beyond
                        // the audio held and the column falls back on the ring, which loses
                        // nothing.
                        if n == 0 && !ring_has && !i.counted {
                            // Nor has it where the count path holds it (a frame later than
                            // the link offset): a stall on the link, not the servo's
                            // placement. The column stays the servo's, a gap, rather than
                            // switching paths for nothing.
                            t.read_to(need);
                            margin_seen(i, margin, now);
                            i.pulled = Some(0);
                            if let Some(ppb) = rig.track.mark() {
                                marks.tracked(col, ppb);
                            }
                            continue;
                        }
                        // Where the servo places the block where the count path does (to the
                        // sample its map rounds to), it fell short only by the kernel's
                        // lookahead past the block: audio the map says should have arrived,
                        // so the servo's read is the block's and what it lacked comes late.
                        // Placed elsewhere (stamps stepped, a restarted source), its read is of
                        // audio no map placed: the count path's read alone was released.
                        let count_at = i.k.map(|k| b.start_sample as i64 - k);
                        let at = pos.index() as f64 + pos.fraction();
                        // k sits within half a sample of the servo's place on the block before;
                        // the place has walked by the block's own length off one since (the
                        // clocks apart), which at hundreds of ppm passes half a sample.
                        let walk = frames as f64 * (step.get() - 1.0).abs();
                        let short_by_lookahead =
                            count_at.is_some_and(|c| (at - c as f64).abs() <= 1.0 + walk);
                        if short_by_lookahead {
                            // k follows the servo's place to the nearest sample through the
                            // stretch, as on the servo's own blocks: the clocks apart move
                            // that place a sample in 1/ppm samples (some 3 s at 7 ppm), each
                            // a whole sample repeated or skipped, the step the map takes
                            // onto the servo's place at every switch, no slip. So the block
                            // lies within half a sample of its true time however long the
                            // delay lasts, and the next block's place agrees again.
                            let to = b.start_sample as i64
                                - pos.index() as i64
                                - i64::from(pos.fraction() >= 0.5);
                            let moved = realign_held(i, to, b.start_sample, b.end_sample());
                            if let Some(t) = &mut i.track {
                                if moved {
                                    t.forget_reads();
                                }
                                t.read_to(need);
                            }
                            margin_seen(i, margin, now);
                        }
                        // Unplaced either way: a delay that lasts in the window holds the servo
                        // off its own blocks until the inputs re-anchor on the arrival as it
                        // now is, which ends the lateness; a frame held up once or twice
                        // never lasts that long.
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
            let Some((n, margin, hole, pos, need)) = pulled else {
                // k stays where the servo last placed the input: the count path takes over
                // from there.
                if let (Some(t), Some(end)) = (&mut i.track, remote_end(b.end_sample(), i.k)) {
                    t.read_to(end);
                }
                if !std::mem::replace(&mut i.counted, true) {
                    marks.switched(col);
                    i.counted_from = b.start_sample;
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
            if let Some(t) = &mut i.track {
                // The map moved to the servo's place: what blocks before read through the old
                // one is no measure of lateness, this block's read is.
                if by != 0 {
                    t.forget_reads();
                }
                t.read_to(need);
            }
            if std::mem::take(&mut i.counted) {
                marks.switched(col);
                // Only the hand-over moves the input's map: k was the anchor's, the servo's
                // place is the drift since apart. After a counted stretch the servo places
                // the input where it would have had it placed throughout, so what k moves by
                // (the drift over the stretch, a span the rig lost) moved the counted audio
                // only, which no relation across the rigs used.
                // Not counted in the input's slips: no audio of it was lost, the servo took
                // over.
                let counted_s = b.start_sample.saturating_sub(i.counted_from) as f64 / self.rate;
                if std::mem::take(&mut i.handing) {
                    if by != 0 {
                        marks.slip(col, by);
                        tracing::info!(
                            "remote input {}: on the clock servo, its map moved {by} samples",
                            i.slot
                        );
                    }
                } else if counted_s >= BACK_LOGGED_S {
                    tracing::info!(
                        "remote input {}: back on the clock servo after {counted_s:.1} s taken by count, its map moved {by} samples",
                        i.slot
                    );
                }
            }
            if let Some(ppb) = rig.track.mark() {
                marks.tracked(col, ppb);
            }
        }
        let rate = self.rate;
        for rig in &mut self.rigs {
            rig.track.placed(b.start_sample);
            rig.agree
                .placed(rig.track.clean_from(), b.start_sample, rate);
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

    /// Whether an input of rig `r` is on arrival for clocks that disagreed. Its inputs anchor
    /// alike ([`super::anchor`]); any one on arrival is enough that nothing vouches for the
    /// rig's placement and that the rig is re-decided.
    pub(super) fn on_arrival_disagreeing(&self, r: usize) -> bool {
        self.inputs.iter().any(|i| {
            i.rig == r
                && i.k.is_some()
                && matches!(
                    i.anchor,
                    Some(Anchor::Arrival {
                        reason: ArrivalReason::ClocksDisagree { .. }
                    })
                )
        })
    }

    /// Inputs on arrival because the system clocks disagreed go back to system time once
    /// the clocks agree, by a step or a slew ([`Agreeing`]); each second also says how far
    /// apart the clocks are now. `placed`: this frame's capture by system time, none without
    /// a synced clock or a map.
    pub(super) fn redecide(&mut self, r: usize, frames: u32, placed: Option<f64>, now: Instant) {
        let disagreeing = self.on_arrival_disagreeing(r);
        let span = Span {
            rate: self.rate,
            link: self.link as i64,
            period: i64::from(self.period),
        };
        let latest = self.latest;
        let rig = &mut self.rigs[r];
        let Some(l) = placed.filter(|l| disagreeing && *l >= 0.0) else {
            rig.agree.drop_run();
            return;
        };
        // How long before now the frame's end was captured, by system time, as the anchor
        // reads it.
        let age = latest as i64 - (l.round() as i64 + i64::from(frames));
        let Some(read) = rig.agree.read(latest, age, span) else {
            return;
        };
        rig.disagree = read.by;
        if !read.reanchor {
            return;
        }
        tracing::info!(
            "the system clocks of {} agree again: its inputs re-anchor on system time",
            rig.rig
        );
        self.reanchor(r, now, false);
    }

    /// `r`'s inputs re-anchor as a new stream of the rig does: `forward`, the servo placed
    /// its audio outside what arrived ([`super::super::track::REANCHOR_S`]), whose next one
    /// waits longer; else the clocks agree again (the count of re-anchors kept: only clean
    /// placement refills it). They anchor on system time where the clocks are within the
    /// link offset (the servo started afresh), else on arrival with how far apart they are.
    /// The move of each input's map is one slip.
    fn reanchor(&mut self, r: usize, now: Instant, forward: bool) {
        let rig = &mut self.rigs[r];
        rig.since = Some(now);
        rig.long = RateWindow::new(self.rate, CROSS_LONG_S, CROSS_STEP_S);
        rig.short = RateWindow::new(self.rate, CROSS_SHORT_S, CROSS_STEP_S);
        rig.window_gap = false;
        rig.deciding.clear();
        if forward {
            rig.track.bump_reanchored();
        } else {
            rig.track.bump_kept();
        }
        let stream = self.rigs[r].fed.map(|(stream, _)| stream);
        for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
            let was = i.k;
            i.restart();
            i.reanchored_from = was;
            i.counted = false;
            i.rejoin = stream;
        }
    }
}

/// The wait for clocks that agree again before inputs on arrival re-anchor on system time:
/// the stamp line's minute plus slack, so a step's ramp is behind it.
pub(super) const AGREE_S: f64 = 90.0;
/// Each re-anchor that found the clocks disagreeing after all, and each disagreement that
/// comes before the servo has placed cleanly for [`AGREE_REFILL_S`] since the inputs went
/// back to system time, doubles the wait, up to this.
pub(super) const AGREE_MAX_S: f64 = 3600.0;
/// The servo placing every block of the rig, unheld, this long after its inputs went back
/// to system time: a disagreement after it is a separate event, met at the first wait
/// again. Time on system time alone is not enough: a disagreement the wait let through
/// leaves the servo placing outside what arrived, and the tracker's own re-anchor, which
/// backs off to the hour, would keep the inputs there past any fixed time.
const AGREE_REFILL_S: f64 = 600.0;
/// Frames of the rig this far apart have a stall between them: the second it fell in reads
/// stale.
const AGREE_STALL_S: f64 = 2.0;

/// What a rig's frame ages are judged against, samples of this rig.
#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    pub(super) rate: f64,
    pub(super) link: i64,
    pub(super) period: i64,
}

/// A second closed by [`Agreeing::read`].
#[derive(Debug, PartialEq)]
pub(super) struct Read {
    /// How far apart the clocks read, s (positive: the source's ahead); none inside the
    /// anchor's span.
    pub(super) by: Option<f64>,
    /// The inputs re-anchor now.
    pub(super) reanchor: bool,
}

/// Whether a rig's inputs on arrival for clocks that disagreed may go back to system time:
/// once each second's frames have read inside the anchor's span `[−period, link]`, a guard
/// in from either edge, for the wait. A frame's age is this rig's index less the frame's end
/// by system time (negative: read ahead, the source ahead), so delivery only ever adds to
/// it. Past the link side delay cannot bring a source behind into the band: a frame inside
/// it beside ones past it decides, those being frames queued past the link offset. On the
/// read-ahead side two things put frames beside ones inside: this rig's own hand-off
/// falling behind a period or more, which any hiccup of it does and which reads the few
/// frames of the hiccup ahead; and a source ahead, whose frames read inside wherever
/// delivery delayed them by its lead less a period, the rest reading ahead. A hiccup holds
/// a few frames of a second, a source ahead all but its delayed ones, so on that side the
/// frames inside must clearly outnumber those read ahead (frames past the link side count
/// for neither). How far apart the clocks are is read from the frame nearest the band, as the
/// anchor reads it; in a second short of that majority, from the read-ahead frame nearest
/// it against the inner edge, never as agreeing. A guard inside both edges, so a clock that agrees
/// only at the span's very edge, where one frame's delivery decides, does not re-anchor.
/// Nothing asks the clocks to stand still: the age carries the phase of both rigs'
/// hand-offs, which walks at their clocks' rate apart and wraps by a period, and no reading
/// of the age tells that walk from a slew. An anchor during a slew fixes the map where the
/// clocks stood then; the servo, some 30 s acquiring from it, takes over where the slew has
/// carried them since, so its hand-over moves the map by the slew's rate over that (about
/// 140 samples at 100 ppm, 700 at 500 ppm), plus what the stamp line's fit was off by at the
/// anchor: one marked slip. The slew's end is a step of the rate, which the servo
/// re-acquires, the inputs taken by count meanwhile (about 80 s).
#[derive(Debug)]
pub(super) struct Agreeing {
    /// This rig's index from which every second read inside the inner band.
    since: Option<u64>,
    /// The second being read.
    second: Option<Second>,
    /// This rig's index at the rig's last frame read.
    last: Option<u64>,
    wait_s: f64,
    /// This rig's index when the inputs last went back to system time.
    agreed_at: Option<u64>,
    /// The servo has placed cleanly for [`AGREE_REFILL_S`] since then.
    refilled: bool,
    /// A re-anchor for agreeing clocks has yet to anchor.
    pending: bool,
}

/// The frames of a second read by [`Agreeing`], ages in samples.
#[derive(Clone, Copy, Debug)]
struct Second {
    /// Its first index of this rig.
    from: u64,
    /// The age nearest the inner band.
    nearest: i64,
    /// The age nearest the band of the frames read ahead of it.
    ahead: Option<i64>,
    /// Frames read ahead of the inner band.
    read_ahead: u32,
    /// Frames inside the inner band.
    inside: u32,
}

impl Agreeing {
    pub(super) fn new() -> Self {
        Self {
            since: None,
            second: None,
            last: None,
            wait_s: AGREE_S,
            agreed_at: None,
            refilled: false,
            pending: false,
        }
    }

    /// No reading, or this rig's index stepped: the run in the band starts over.
    pub(super) fn drop_run(&mut self) {
        self.since = None;
        self.second = None;
        self.last = None;
    }

    /// A frame of the rig `age` samples old at this rig's index `latest`: the second it
    /// closes, if it closes one.
    pub(super) fn read(&mut self, latest: u64, age: i64, span: Span) -> Option<Read> {
        if self.agreed_at.take().is_some() {
            // Disagreeing again after system time: a clock that keeps going away and coming
            // back costs at most a re-anchor a wait, each twice the last.
            self.wait_s = if std::mem::take(&mut self.refilled) {
                AGREE_S
            } else {
                (self.wait_s * 2.0).min(AGREE_MAX_S)
            };
        }
        match self.last {
            Some(last) if latest < last => self.drop_run(),
            Some(last) if (latest - last) as f64 > AGREE_STALL_S * span.rate => {
                // The frames stopped: what the second held is stale, and the stall is no
                // time the clocks were seen to agree.
                self.second = None;
                if let Some(since) = &mut self.since {
                    *since += latest - last;
                }
            }
            _ => {}
        }
        self.last = Some(latest);
        let guard = span.period / 8;
        let inner = -span.period + guard..=span.link - guard;
        let outside = |a: i64| (inner.start() - a).max(a - inner.end()).max(0);
        let s = self.second.get_or_insert(Second {
            from: latest,
            nearest: age,
            ahead: None,
            read_ahead: 0,
            inside: 0,
        });
        if outside(age) < outside(s.nearest) {
            s.nearest = age;
        }
        if inner.contains(&age) {
            s.inside += 1;
        } else if age < *inner.start() {
            s.read_ahead += 1;
            s.ahead = Some(s.ahead.map_or(age, |a| a.max(age)));
        }
        if (latest.saturating_sub(s.from) as f64) < span.rate {
            return None;
        }
        let Second {
            from,
            nearest,
            ahead,
            read_ahead,
            inside,
        } = *s;
        self.second = None;
        // Frames queued past the link offset say nothing of a source ahead: only those read
        // ahead stand against the ones inside, which must outnumber them by a tenth of both.
        // The ages of a second sweep a few levels of the periods' beat, and a second holds
        // no whole number of sweeps: with exactly half the levels inside, a bare majority
        // would flip with each second's count of frames. The margin moves the boundary off
        // the shares whole periods can hold (halves, thirds, quarters) to 55 %; a second
        // that alternates there only costs time, as the wait needs its whole run inside.
        let short = ahead.filter(|_| inner.contains(&nearest) && 9 * inside <= 11 * read_ahead);
        let by = if let Some(a) = short {
            // Most of the second read ahead: the source is ahead of where the wait would
            // pass it, by at least this. Measured from the inner edge, as that is the edge
            // the wait asks for, so the reading is never the none of agreeing clocks.
            Some((inner.start() - a) as f64 / span.rate)
        } else if nearest < -span.period {
            Some((-nearest - span.period) as f64 / span.rate)
        } else if nearest > span.link {
            Some(-(nearest - span.link) as f64 / span.rate)
        } else {
            None
        };
        if short.is_some() || !inner.contains(&nearest) {
            self.since = None;
            return Some(Read {
                by,
                reanchor: false,
            });
        }
        let since = *self.since.get_or_insert(from);
        let reanchor = latest.saturating_sub(since) as f64 >= self.wait_s * span.rate;
        if reanchor {
            self.since = None;
            self.pending = true;
        }
        Some(Read { by, reanchor })
    }

    /// The block from this rig's index `at` is placed, the servo having placed every block
    /// cleanly from `clean_from`.
    pub(super) fn placed(&mut self, clean_from: Option<u64>, at: u64, rate: f64) {
        if let (Some(t), Some(from)) = (self.agreed_at, clean_from) {
            let from = from.max(t);
            self.refilled |= at.saturating_sub(from) as f64 >= AGREE_REFILL_S * rate;
        }
    }

    /// An input of the rig anchored at this rig's index `latest`, on `anchor`.
    pub(super) fn anchored(&mut self, anchor: &Anchor, latest: u64) {
        if std::mem::take(&mut self.pending) {
            match anchor {
                Anchor::SystemTime => {
                    self.agreed_at = Some(latest);
                    self.refilled = false;
                }
                Anchor::Arrival {
                    reason: ArrivalReason::ClocksDisagree { .. },
                } => self.wait_s = (self.wait_s * 2.0).min(AGREE_MAX_S),
                // On arrival for want of a synced clock, a map or stamps: the clocks were not
                // compared, neither back on system time nor found to disagree.
                Anchor::Arrival { .. } => {}
            }
        }
    }
}
