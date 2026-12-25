//! The stream's continuity breaks as the fan-out counts them: those the backend flags, and a
//! move of the capture stamps against the frame count that no flag reported.
//!
//! An audio server can lose whole periods of capture with no xrun and no gap in the frame
//! count; from then on every stamp sits the lost time later against the count, and nothing on
//! this rig sees it unless the stream watches its own stamps ([`LocalLine`]). A change of the
//! capture path's delay moves them the same way; stamps against count cannot tell which. The
//! system clock stepping does not: every backend stamps capture on a monotonic clock (the
//! raw crystal, the slewed monotonic clock, the HPET counter, the host's tick count), which
//! no time daemon steps. Either breaks the stream's time line, so a declared move goes the
//! way of a backend's break: the next block is flagged before anything downstream sees it,
//! and everything that restarts on a break (the capture clock, the joiner's
//! phase, the gap sent to other rigs) restarts on it. A replay's stamps are its index: it is
//! not watched.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_audio::BlockFlags;
use ac2_core::stamp_spread::{
    BLOCK_S, Break, KEPT_BLOCKS, LocalLine, RunAway, SPREAD_CEILING_S, Second, Told,
};
use ac2_proto::model::{StampMove, StampMoveKind, StampSpread, StampWatch, StampWatchState};
use ac2_proto::units::{SampleIndex, Seconds};

use super::Block;
use crate::load::FanoutLoad;

/// Discontinuity warnings at most this often; the rest are counted into a summary.
const DISCONTINUITY_WARN_EVERY: Duration = Duration::from_secs(10);

/// A stream's first seconds are not watched, nor those after a break the backend flags: the
/// filter that derives stamps from interrupt times is still settling on the period (or
/// settling again after the interruption), so the stamps move against the frame count with
/// no frame lost, and no line from before exists to tell a move against. Ten seconds is
/// twenty time constants of a filter settling in half a second and five of one four times
/// slower.
const SETTLE_S: u64 = 10;

/// Seconds passed over at once are given to the spread's blocks at most this many: past the
/// spread's memory every block is forgotten anyway.
const SKIP_CAP_S: u64 = (KEPT_BLOCKS * BLOCK_S) as u64;

/// Moves told within [`TOO_OFTEN_S`] that stop the watch flagging them: a stream whose stamps
/// move this often against its count would otherwise break every few seconds (the capture
/// clock restarted, a gap sent to every rig tracking it, the joiner's phase reset, a sweep
/// aborted), where unflagged it still delivers audio a measurement can use. A lost period or
/// a change of the capture path's delay is an event, a few a day on a bad host; four in ten
/// minutes, one every two and a half, is the stamps no longer holding to the count at all.
const TOO_OFTEN: usize = 4;
const TOO_OFTEN_S: u64 = 600;

/// The watch flags moves again once the stamps have gone this long without one: an hour, so
/// a stream whose moves come in bursts is not flagged again at the first quiet minutes.
const QUIET_S: u64 = 3600;

/// Rate-limited capture discontinuity warnings: a misbehaving device can break continuity
/// on every block, and a warning each time would flood the log.
#[derive(Default)]
struct Discontinuities {
    warned: Option<Instant>,
    /// Since the last warning: how many, and the newest.
    suppressed: u64,
    last: Option<(u64, BlockFlags)>,
}

impl Discontinuities {
    fn observe(&mut self, now: Instant, at: u64, flags: BlockFlags) {
        if self
            .warned
            .is_some_and(|t| now.duration_since(t) < DISCONTINUITY_WARN_EVERY)
        {
            self.suppressed += 1;
            self.last = Some((at, flags));
            return;
        }
        self.flush(now);
        tracing::warn!("capture discontinuity at sample {at} ({flags:?})");
        self.warned = Some(now);
    }

    /// Summarises suppressed warnings once the interval has passed.
    fn flush(&mut self, now: Instant) {
        if self.suppressed == 0
            || self
                .warned
                .is_some_and(|t| now.duration_since(t) < DISCONTINUITY_WARN_EVERY)
        {
            return;
        }
        if let Some((at, flags)) = self.last.take() {
            tracing::warn!(
                "{} more capture discontinuities in the last {} s, the newest at sample {at} \
                 ({flags:?})",
                self.suppressed,
                DISCONTINUITY_WARN_EVERY.as_secs()
            );
        }
        self.suppressed = 0;
        self.warned = Some(now);
    }
}

/// Capture discontinuities as the health meter counts them: a break the host reports as an
/// xrun or the capture ring as a dropped block is that count's, so it is not one here.
#[derive(Default)]
struct Uncounted {
    /// A live capture. A replay's host reports no xrun and drops no block, so no other
    /// figure has its recorded breaks, whatever their flags.
    live: bool,
    /// A break waiting for the block after it: the host may report its xrun one block late,
    /// which makes the two one event. The wall time of its block and when it was seen.
    pending: Option<(u64, Instant)>,
}

/// A break waits at most this long for the next block: a stream that stalls after one
/// still counts it. Past any period a device runs at.
const NEXT_BLOCK_WAIT: Duration = Duration::from_millis(500);

impl Uncounted {
    /// The next block, flagged by the backend with `flags`, its breaks counted into `load`.
    fn block(&mut self, now: Instant, wall_ns: u64, flags: BlockFlags, load: &FanoutLoad) {
        let xrun = self.live && flags.contains(BlockFlags::XRUN);
        let dropped = self.live && flags.contains(BlockFlags::OVERFLOW);
        if let Some((at, _)) = self.pending.take()
            && !xrun
        {
            load.discontinuity(at);
        }
        if flags.breaks_continuity() && !xrun && !dropped {
            self.pending = Some((wall_ns, now));
        }
    }

    fn flush(&mut self, now: Instant, load: &FanoutLoad) {
        if let Some((at, _)) = self
            .pending
            .take_if(|(_, seen)| now.duration_since(*seen) >= NEXT_BLOCK_WAIT)
        {
            load.discontinuity(at);
        }
    }
}

/// The second being gathered: its index (frames over the rate) and its stamped blocks' sums,
/// relative to its first stamped block so they stay of a second's size.
#[derive(Debug, Clone, Copy)]
struct Open {
    second: u64,
    first: Option<(i64, i64)>,
    n: u32,
    sx: f64,
    sy: f64,
}

/// The stream's own capture stamps against its frame count, a second at a time on audio time.
#[derive(Debug)]
pub(crate) struct OwnStamps {
    rate: u64,
    period_frames: u32,
    local: LocalLine,
    /// The first stamped block: its index and stamp, the origin of every second's means.
    origin: Option<(u64, u64)>,
    open: Option<Open>,
    told_hour: u32,
    /// A block with a capture stamp came since the last hourly row.
    stamped_hour: bool,
    /// The stream's seconds before which a backend's break keeps the watch settling.
    resettle_until: u64,
    /// The seconds of the last moves told, up to [`TOO_OFTEN`], oldest first.
    moves: [u64; TOO_OFTEN],
    moves_len: usize,
    /// Moves are not flagged: the sample from which, and the second of the newest move since.
    quiet: Option<Quiet>,
    /// The second of the newest block.
    now: u64,
    /// Moves declared since the stream opened, flagged or not, and the newest.
    declared: u32,
    last: Option<StampMove>,
    /// Moves flagged as breaks since the stream opened: those at which its time line
    /// restarts, each told seconds after the stamps moved.
    flagged: u64,
}

/// The watch has stopped flagging: its stamps moved [`TOO_OFTEN`] times in [`TOO_OFTEN_S`].
#[derive(Debug, Clone, Copy)]
struct Quiet {
    from: u64,
    last_move: u64,
    /// Moves not flagged since `from`.
    unflagged: u32,
}

impl OwnStamps {
    /// For a stream at `rate` Hz delivering `period_frames` a block (0: not stated).
    pub(crate) fn new(rate: f64, period_frames: u32) -> Self {
        Self {
            rate: rate.round().max(1.0) as u64,
            period_frames,
            local: LocalLine::new(),
            origin: None,
            open: None,
            told_hour: 0,
            stamped_hour: false,
            resettle_until: 0,
            moves: [0; TOO_OFTEN],
            moves_len: 0,
            quiet: None,
            now: 0,
            declared: 0,
            last: None,
            flagged: 0,
        }
    }

    /// A popped block, before anything else sees it: flagged if the second it closes tells
    /// a break of the stream's time line.
    pub(crate) fn block(&mut self, b: &mut Block) {
        let second = b.start_sample / self.rate;
        self.now = second;
        let mut told = None;
        match self.open {
            Some(o) if second > o.second => {
                told = self.close(o);
                let passed = (second - o.second - 1).min(SKIP_CAP_S);
                (0..passed).for_each(|_| self.local.skip());
                self.open = None;
            }
            Some(o) if second < o.second => self.open = None,
            _ => {}
        }
        if b.flags.breaks_continuity() {
            // The backend's own break: the stamps on either side are not on one line, and
            // the stamp filter may settle again after it.
            self.open = None;
            self.local.cut();
            self.resettle_until = second + SETTLE_S;
        }
        if let Some(t) = told {
            self.declared(t, b.start_sample);
        }
        if let Some(t) = told
            && self.flags_move(second)
        {
            b.flags |= BlockFlags::DISCONTINUITY | BlockFlags::STAMPS_MOVED;
            self.flagged += 1;
            match t {
                Told::Moved(m) => self.tell(&m, b.start_sample),
                Told::RanAway(r) => self.ran_away(&r),
            }
            self.too_often(second, b.start_sample);
        }
        self.quiet_over(second);
        if let Some(f) = self.local.take_set_aside() {
            tracing::info!(
                "capture stamps against the frame count: block set aside: stamps moved ±{:.0} µs, beyond what latency scatter reaches (±{:.0} µs)",
                f * 1e6,
                SPREAD_CEILING_S * 1e6
            );
        }
        let open = self.open.get_or_insert(Open {
            second,
            first: None,
            n: 0,
            sx: 0.0,
            sy: 0.0,
        });
        if !b.capture_stamp {
            return;
        }
        self.stamped_hour = true;
        let (s0, h0) = *self.origin.get_or_insert((b.start_sample, b.host_ns));
        let frames = i128::from(b.start_sample) - i128::from(s0);
        let x = (frames * 1_000_000_000 / i128::from(self.rate)) as i64;
        let y = (b.host_ns.wrapping_sub(h0) as i64).wrapping_sub(x);
        let (fx, fy) = *open.first.get_or_insert((x, y));
        open.n += 1;
        open.sx += x.wrapping_sub(fx) as f64;
        open.sy += y.wrapping_sub(fy) as f64;
    }

    /// Whether `second` lies in the stream's first [`SETTLE_S`] seconds, before any stamp, or
    /// within [`SETTLE_S`] of a break the backend flagged.
    fn settling(&self, second: u64) -> bool {
        second < self.resettle_until
            || self
                .origin
                .is_none_or(|(s0, _)| second < s0 / self.rate + SETTLE_S)
    }

    /// A move told in `second`: whether it is flagged, false while the watch is quiet (the
    /// move counted for the hourly row all the same).
    fn flags_move(&mut self, second: u64) -> bool {
        let Some(q) = &mut self.quiet else {
            return true;
        };
        q.last_move = second;
        q.unflagged = q.unflagged.saturating_add(1);
        self.told_hour += 1;
        false
    }

    /// A move told at sample `at`, flagged or not: counted for the state.
    fn declared(&mut self, t: Told, at: u64) {
        self.declared = self.declared.saturating_add(1);
        let kind = match t {
            Told::Moved(m) => StampMoveKind::Stayed {
                size: Seconds(m.size_s),
                approximate: m.during_fill,
            },
            Told::RanAway(r) => StampMoveKind::RanAway { ppm: r.ppm },
        };
        self.last = Some(StampMove {
            told_at: SampleIndex(at),
            kind,
        });
    }

    /// The watch as the state carries it: settling until its first stamps have been held
    /// [`SETTLE_S`].
    pub(crate) fn watch(&self) -> StampWatch {
        let (s, measured) = self.local.spread();
        let spread = match self.local.beyond_s() {
            Some(scatter) => StampSpread::AtCeiling {
                held: Seconds(s),
                scatter: Seconds(scatter),
            },
            None if measured => StampSpread::Measured { spread: Seconds(s) },
            None => StampSpread::NotMeasured { taken: Seconds(s) },
        };
        let state = match self.quiet {
            Some(q) => StampWatchState::TooOften {
                unflagged: q.unflagged,
            },
            None if self.settling(self.now) => StampWatchState::Settling,
            None => StampWatchState::Watching,
        };
        StampWatch {
            spread,
            break_bound: Seconds(self.local.bound_s()),
            state,
            moves: self.declared,
            last_move: self.last,
        }
    }

    /// A move was flagged in `second`, at sample `at`: the watch goes quiet if it is the
    /// [`TOO_OFTEN`]th within [`TOO_OFTEN_S`].
    fn too_often(&mut self, second: u64, at: u64) {
        if self.moves_len == TOO_OFTEN {
            self.moves.copy_within(1.., 0);
            self.moves_len -= 1;
        }
        self.moves[self.moves_len] = second;
        self.moves_len += 1;
        if self.moves_len < TOO_OFTEN || second.saturating_sub(self.moves[0]) > TOO_OFTEN_S {
            return;
        }
        self.quiet = Some(Quiet {
            from: at,
            last_move: second,
            unflagged: 0,
        });
        self.moves_len = 0;
        tracing::warn!(
            "capture stamps moved against the frame count {TOO_OFTEN} times in {} min, the last at sample {at}: they move too often to be watched, and further moves are not flagged as breaks until an hour passes without one or the stream reopens",
            TOO_OFTEN_S / 60
        );
    }

    /// The watch flags again once an hour has passed in `second` without a move.
    fn quiet_over(&mut self, second: u64) {
        if self
            .quiet
            .is_some_and(|q| second.saturating_sub(q.last_move) >= QUIET_S)
        {
            self.quiet = None;
            tracing::info!(
                "capture stamps against the frame count: an hour without a move; moves are flagged as breaks again from sample {}",
                second * self.rate
            );
        }
    }

    /// A second ended: its mean into the line, or a second without a stamp.
    fn close(&mut self, o: Open) -> Option<Told> {
        if self.settling(o.second) {
            return None;
        }
        let Some((fx, fy)) = o.first else {
            self.local.skip();
            return None;
        };
        let n = f64::from(o.n);
        self.local.push(Second {
            from: o.second * self.rate,
            x_ns: fx + (o.sx / n).round() as i64,
            y_ns: fy + (o.sy / n).round() as i64,
        })
    }

    fn spread_text(&self) -> String {
        let (s, measured) = self.local.spread();
        let us = s * 1e6;
        if let Some(scatter) = self.local.beyond_s() {
            format!(
                "stamps scatter ±{:.0} µs, beyond what breaks can be told through; spread held at ±{us:.0} µs",
                scatter * 1e6
            )
        } else if measured {
            format!("measured spread ±{us:.0} µs")
        } else {
            format!("spread not yet measured, taken as ±{us:.0} µs")
        }
    }

    fn tell(&mut self, t: &Break, at: u64) {
        self.told_hour += 1;
        let ms = t.size_s * 1e3;
        // Stamps earlier against the count cannot be frames lost (they cannot be un-lost), nor
        // a step of the clock they are on, which is monotonic: only a delay of the capture
        // path that had been taken into the line ending. Later: frames lost, or such a delay
        // beginning.
        let cause = if t.size_s > 0.0 {
            format!(
                "frames lost, or the capture path's delay rose; as frames: about {:.0} at {} Hz",
                t.size_s * self.rate as f64,
                self.rate
            )
        } else {
            "the capture path's delay fell: frames cannot be un-lost".to_owned()
        };
        // Told while the line filled, the size is against a few seconds' mean.
        let about = if t.during_fill { "about " } else { "" };
        tracing::warn!(
            "capture stamps moved {about}{ms:+.2} ms against the frame count at sample {} and stayed ({cause}); {}, told beyond ±{:.0} µs; the stream's time line restarts here: the {:.0} s since the move were stamped on the old line",
            t.from,
            self.spread_text(),
            t.bound_s * 1e6,
            at.saturating_sub(t.from) as f64 / self.rate as f64,
        );
    }

    fn ran_away(&mut self, r: &RunAway) {
        self.told_hour += 1;
        tracing::warn!(
            "capture stamps run away from the frame count at sample {} ({:+.0} ppm against the line before); the stream's time line restarts here",
            r.from,
            r.ppm
        );
    }

    /// The hourly line's words for the stream's own stamps; the hour's count starts over.
    pub(crate) fn hour_text(&mut self) -> String {
        if !std::mem::take(&mut self.stamped_hour) {
            self.told_hour = 0;
            return "capture stamps against the frame count: breaks are not told on this stream (no capture stamps)".to_owned();
        }
        let bound = self.local.bound_s();
        let told = std::mem::take(&mut self.told_hour);
        if let Some(q) = self.quiet {
            return format!(
                "capture stamps against the frame count: {}; moves not flagged as breaks since sample {} (they came {TOO_OFTEN} times in {} min), {told} move(s) this hour, flagged again after an hour without one",
                self.spread_text(),
                q.from,
                TOO_OFTEN_S / 60
            );
        }
        let mut out = format!(
            "capture stamps against the frame count: {}, breaks told beyond ±{:.0} µs from {SETTLE_S} s into the stream and after each break the backend flags, {told} break(s) this hour",
            self.spread_text(),
            bound * 1e6,
        );
        let period = f64::from(self.period_frames) / self.rate as f64;
        if self.period_frames > 0 && bound > period {
            _ = write!(
                out,
                ", so a single lost period ({:.2} ms) is below what this stream can tell",
                period * 1e3
            );
        }
        out
    }
}

/// The fan-out's continuity breaks: counted, warned of, and the stream's own stamps watched.
pub(crate) struct Breaks {
    gaps: Discontinuities,
    uncounted: Uncounted,
    load: Arc<FanoutLoad>,
    own: Option<OwnStamps>,
    count: u64,
    /// When the stream's own words were last logged.
    told_at: Option<Instant>,
}

/// The stream's own words are logged this often.
const HOUR: Duration = Duration::from_secs(3600);

/// A watch as it opens, before the fan-out has said anything of its stream: the state has
/// it from the open, so the fan-out's first word changes nothing.
pub(crate) fn opening_watch() -> StampWatch {
    OwnStamps::new(1.0, 0).watch()
}

impl Breaks {
    /// `watched`: a live capture, whose stamps are watched (a replay's are its index).
    /// Discontinuities no other figure has are counted into `load`.
    pub(crate) fn new(rate: f64, period_frames: u32, watched: bool, load: Arc<FanoutLoad>) -> Self {
        Self {
            gaps: Discontinuities::default(),
            uncounted: Uncounted {
                live: watched,
                pending: None,
            },
            load,
            own: (watched && rate > 0.0).then(|| OwnStamps::new(rate, period_frames)),
            count: 0,
            told_at: None,
        }
    }

    /// A popped block, before anything else sees it: flagged if the stamps moved, counted
    /// if it breaks continuity, and warned of if the backend flagged it (a move of the stamps
    /// has its own line, which says more).
    pub(crate) fn block(&mut self, now: Instant, b: &mut Block) {
        let flagged = b.flags.breaks_continuity();
        self.uncounted.block(now, b.wall_ns, b.flags, &self.load);
        if let Some(o) = &mut self.own {
            o.block(b);
        }
        if flagged {
            self.gaps.observe(now, b.start_sample, b.flags);
        }
        if b.flags.breaks_continuity() {
            self.count += 1;
        }
    }

    pub(crate) fn flush(&mut self, now: Instant) {
        self.gaps.flush(now);
        self.uncounted.flush(now, &self.load);
    }

    /// The stream's own stamp watch for the state; `None` for a replay.
    pub(crate) fn watch(&self) -> Option<StampWatch> {
        self.own.as_ref().map(OwnStamps::watch)
    }

    /// Continuity breaks so far.
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// Of those, moves of the stream's own stamps flagged so far: a mark stream whose count
    /// moved carried marks on the line from before the move for the seconds the watch
    /// needed to tell it (none on a replay).
    pub(crate) fn moves(&self) -> u64 {
        self.own.as_ref().map_or(0, |o| o.flagged)
    }

    /// Logs the stream's own words an hour after the last (or the first call), so a stream
    /// without capture stamps still says its breaks are not told; a replay has none.
    pub(crate) fn hourly(&mut self, now: Instant) {
        let at = *self.told_at.get_or_insert(now);
        if now.duration_since(at) < HOUR {
            return;
        }
        self.told_at = Some(now);
        if let Some(own) = &mut self.own {
            tracing::info!("{}", own.hour_text());
        }
    }
}

#[cfg(test)]
#[path = "fanout_breaks_tests.rs"]
mod tests;
