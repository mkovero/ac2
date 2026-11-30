//! Where each tracked input of a joined block comes from (`docs/design/tracked-clocks.md`
//! §3.2): the resampler at the position the rig's servo hands out, or, in a block the servo
//! does not place, the count path's ring, so a single-channel use of the input never loses
//! audio that arrived.

use std::collections::VecDeque;
use std::time::Instant;

use ac2_proto::model::{Anchor, ArrivalReason};
use ac2_resampler::servo::NotReady;

use super::super::track_input::Pulled;
use super::{CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S, Joiner, margin_seen, realign};
use crate::fanout::Block;
use crate::remote::ColumnMarks;
use ac2_core::clock_rate::RateWindow;

/// A return to the servo after a counted stretch this long is told in the journal: a hold
/// or a re-acquire lasts this long at least, while a block or two the servo placed beyond
/// the audio held (which the count path covers) would be a line per block.
const BACK_LOGGED_S: f64 = 1.0;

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
    /// placement refills it). They anchor on system time where the clocks
    /// are within the link offset (the servo started afresh), else on arrival with how far
    /// apart they are. The move of each input's map is one slip.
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
/// comes within [`AGREE_REFILL_S`] of the inputs going back to system time, doubles the
/// wait, up to this.
pub(super) const AGREE_MAX_S: f64 = 3600.0;
/// The inputs on system time this long before the clocks disagree again: a separate event,
/// met at the first wait again.
const AGREE_REFILL_S: f64 = 600.0;
/// The clocks stand still where the seconds of the last [`AGREE_S`] lie within this of one
/// another, and only then do the inputs re-anchor. An anchor read off a stamp line whose
/// minute still holds a slew is off by the fit's error (about 100 samples 40 s after a
/// 500 ppm slew), which the servo's hand-over then moves the map by, and a slew still under
/// way can carry the clocks out of the band again: a second re-anchor. NTP's fastest slew
/// (500 ppm) moves this far in 10 s, so a minute that holds still holds none of it; slews
/// slower than about 55 ppm can end inside the minute, their fit's error a tenth of that or
/// less. The window is the last `AGREE_S` alone, not the whole run: the least age also
/// carries the phase between the two rigs' block edges, which walks at the audio clocks'
/// rate apart and wraps by a period, and held against a run of an hour it would never be
/// still. Over 90 s that walk stays within this up to 55 ppm, and a wrap costs 90 s. Audio
/// clocks further apart never read still, and a slew and that walk are both a straight walk
/// of the age: only time tells them apart. A slew at this limit or faster leaves the band
/// within its width over this rate; the phase stays in it, so a run in the band that long
/// past the wait re-anchors still or not (about 25 min at 1024 frames both sides).
const AGREE_STEADY_S: f64 = 0.005;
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
/// once each second's least frame age has lain inside the anchor's span `[−period, link]`,
/// a guard in from either edge, for the wait. The anchor judges each frame against the lower
/// edge and the least over a second against the upper one; the second's least, a guard
/// inside both, passes either with margin, so a clock that agrees only at the span's very
/// edge, where one frame's delivery decides, does not re-anchor. The last [`AGREE_S`] of the
/// wait must also find the clocks standing still ([`AGREE_STEADY_S`]).
#[derive(Debug)]
pub(super) struct Agreeing {
    /// This rig's index from which every second's least age lay in the inner band.
    since: Option<u64>,
    /// The least ages of the run's last [`AGREE_S`] seconds.
    trail: VecDeque<i64>,
    /// The second being read: its first index of this rig, and the least age, in samples,
    /// of the rig's frames placed in it.
    second: Option<(u64, i64)>,
    /// This rig's index at the rig's last frame read.
    last: Option<u64>,
    wait_s: f64,
    /// This rig's index when the inputs last went back to system time.
    agreed_at: Option<u64>,
    /// A re-anchor for agreeing clocks has yet to anchor.
    pending: bool,
}

impl Agreeing {
    pub(super) fn new() -> Self {
        Self {
            since: None,
            trail: VecDeque::new(),
            second: None,
            last: None,
            wait_s: AGREE_S,
            agreed_at: None,
            pending: false,
        }
    }

    /// No reading, or this rig's index stepped: the run in the band starts over.
    pub(super) fn drop_run(&mut self) {
        self.since = None;
        self.trail.clear();
        self.second = None;
        self.last = None;
    }

    /// A frame of the rig `age` samples old at this rig's index `latest`: the second it
    /// closes, if it closes one.
    pub(super) fn read(&mut self, latest: u64, age: i64, span: Span) -> Option<Read> {
        if let Some(t) = self.agreed_at.take() {
            // Disagreeing again after system time: a clock that keeps going away and coming
            // back costs at most a re-anchor a wait, each twice the last.
            self.wait_s = if latest.saturating_sub(t) as f64 >= AGREE_REFILL_S * span.rate {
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
                // Nothing was seen of the clocks while it lasted: the still minute and a
                // half is read afresh.
                self.trail.clear();
            }
            _ => {}
        }
        self.last = Some(latest);
        let (from, least) = self.second.get_or_insert((latest, age));
        *least = (*least).min(age);
        if (latest.saturating_sub(*from) as f64) < span.rate {
            return None;
        }
        let (from, least) = (*from, *least);
        self.second = None;
        let by = if least < -span.period {
            Some((-least - span.period) as f64 / span.rate)
        } else if least > span.link {
            Some(-(least - span.link) as f64 / span.rate)
        } else {
            None
        };
        let guard = span.period / 8;
        let inner = -span.period + guard..=span.link - guard;
        if !inner.contains(&least) {
            self.since = None;
            self.trail.clear();
            return Some(Read {
                by,
                reanchor: false,
            });
        }
        let since = *self.since.get_or_insert(from);
        self.trail.push_back(least);
        if self.trail.len() > AGREE_S as usize {
            self.trail.pop_front();
        }
        let (lo, hi) = self
            .trail
            .iter()
            .fold((i64::MAX, i64::MIN), |(lo, hi), &a| (lo.min(a), hi.max(a)));
        let still =
            self.trail.len() == AGREE_S as usize && (hi - lo) as f64 <= AGREE_STEADY_S * span.rate;
        let in_band = latest.saturating_sub(since) as f64;
        let waited = in_band >= self.wait_s * span.rate;
        // A clock slewing at the still rule's limit or faster crosses the whole band in
        // this long (samples of this rig): a run longer in the band is no slew, whatever
        // walk the block edges' phase puts on the age.
        let crossing = (span.link + span.period - 2 * guard) as f64 * AGREE_S / AGREE_STEADY_S;
        let reanchor = waited && (still || in_band >= self.wait_s * span.rate + crossing);
        if reanchor {
            self.since = None;
            self.trail.clear();
            self.pending = true;
        }
        Some(Read { by, reanchor })
    }

    /// An input of the rig anchored at this rig's index `latest`, on `anchor`.
    pub(super) fn anchored(&mut self, anchor: &Anchor, latest: u64) {
        if std::mem::take(&mut self.pending) {
            match anchor {
                Anchor::SystemTime => self.agreed_at = Some(latest),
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
