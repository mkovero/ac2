//! The stream's continuity breaks as the fan-out counts them: those the backend flags, and a
//! move of the capture stamps against the frame count that no flag reported.
//!
//! An audio server can lose whole periods of capture with no xrun and no gap in the frame
//! count; from then on every stamp sits the lost time later against the count, and nothing on
//! this rig sees it unless the stream watches its own stamps ([`LocalLine`]). A step of the
//! host's time moves them the same way; stamps against count cannot tell which. Either breaks
//! the stream's time line, so a declared move goes the way of a backend's break: the next
//! block is flagged before anything downstream sees it, and everything that restarts on a
//! break (the capture clock, the stamp trace, the joiner's phase, the gap sent to other rigs)
//! restarts on it. A replay's stamps are its index: it is not watched.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ac2_audio::BlockFlags;
use ac2_core::stamp_spread::{BLOCK_S, Break, KEPT_BLOCKS, LocalLine, SPREAD_CEILING_S, Second};

use super::Block;

/// Discontinuity warnings at most this often; the rest are counted into a summary.
const DISCONTINUITY_WARN_EVERY: Duration = Duration::from_secs(10);

/// Seconds passed over at once are given to the spread's blocks at most this many: past the
/// spread's memory every block is forgotten anyway.
const SKIP_CAP_S: u64 = (KEPT_BLOCKS * BLOCK_S) as u64;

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
        }
    }

    /// A popped block, before anything else sees it: flagged if the second it closes
    /// declares a break.
    pub(crate) fn block(&mut self, b: &mut Block) {
        let second = b.start_sample / self.rate;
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
            // The backend's own break: the stamps on either side are not on one line.
            self.open = None;
            self.local.cut();
        }
        if let Some(t) = told {
            b.flags |= BlockFlags::DISCONTINUITY | BlockFlags::STAMPS_MOVED;
            self.tell(&t, b.start_sample);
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
        let (s0, h0) = *self.origin.get_or_insert((b.start_sample, b.host_ns));
        let frames = i128::from(b.start_sample) - i128::from(s0);
        let x = (frames * 1_000_000_000 / i128::from(self.rate)) as i64;
        let y = (b.host_ns.wrapping_sub(h0) as i64).wrapping_sub(x);
        let (fx, fy) = *open.first.get_or_insert((x, y));
        open.n += 1;
        open.sx += x.wrapping_sub(fx) as f64;
        open.sy += y.wrapping_sub(fy) as f64;
    }

    /// A second ended: its mean into the line, or a second without a stamp.
    fn close(&mut self, o: Open) -> Option<Break> {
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
        let scatter = self.local.scatter_s();
        if scatter > SPREAD_CEILING_S {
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
        let cause = if t.size_s > 0.0 {
            format!(
                "frames lost, or this host's time stepped; as frames: about {:.0} at {} Hz",
                t.size_s * self.rate as f64,
                self.rate
            )
        } else {
            "this host's time stepped back".to_owned()
        };
        tracing::warn!(
            "capture stamps moved {ms:+.2} ms against the frame count at sample {} and stayed ({cause}); {}, told beyond ±{:.0} µs; the stream's time line restarts here: the {:.0} s since the move were stamped on the old line",
            t.from,
            self.spread_text(),
            t.bound_s * 1e6,
            at.saturating_sub(t.from) as f64 / self.rate as f64,
        );
    }

    /// The hourly row's words for the stream's own stamps; the hour's count starts over.
    pub(crate) fn hour_text(&mut self) -> String {
        let bound = self.local.bound_s();
        let mut out = format!(
            "; capture stamps against the frame count: {}, breaks told beyond ±{:.0} µs, {} break(s) this hour",
            self.spread_text(),
            bound * 1e6,
            std::mem::take(&mut self.told_hour)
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
    own: Option<OwnStamps>,
    count: u64,
}

impl Breaks {
    /// `watched`: a live capture, whose stamps are watched (a replay's are its index).
    pub(crate) fn new(rate: f64, period_frames: u32, watched: bool) -> Self {
        Self {
            gaps: Discontinuities::default(),
            own: (watched && rate > 0.0).then(|| OwnStamps::new(rate, period_frames)),
            count: 0,
        }
    }

    /// A popped block, before anything else sees it: flagged if the stamps moved, counted
    /// if it breaks continuity, and warned of if the backend flagged it (a move of the stamps
    /// has its own line, which says more).
    pub(crate) fn block(&mut self, now: Instant, b: &mut Block) {
        let flagged = b.flags.breaks_continuity();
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
    }

    /// Continuity breaks so far.
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// The hourly row's words for the stream's own stamps (none for a replay).
    pub(crate) fn hour_text(&mut self) -> String {
        self.own
            .as_mut()
            .map_or_else(String::new, OwnStamps::hour_text)
    }
}

#[cfg(test)]
#[path = "fanout_breaks_tests.rs"]
mod tests;
