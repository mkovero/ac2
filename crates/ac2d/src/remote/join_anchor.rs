//! Where an input's remote index lands on this rig's: by system time, or on arrival. Whether
//! two rigs' system clocks agree is one fact for every input of a rig, so it is decided once
//! per rig and stream (`docs/design/tracked-clocks.md` §4.5).

use std::time::{Duration, Instant};

use ac2_proto::model::{Anchor, ArrivalReason, StreamIncarnation};
use ac2_proto::units::Seconds;

use super::InputState;

/// Without stamp maps yet (a source's map needs a few seconds of pairs), the anchor waits
/// this long for them before it settles for arrival.
const MAP_WAIT: Duration = Duration::from_secs(10);
/// Audio placed further back than the link offset may only have waited in a queue (transit
/// only ever adds age): fresher frames are waited for this long before the two system
/// clocks are taken to disagree.
const ANCHOR_WAIT: Duration = Duration::from_secs(1);

/// What a rig's inputs anchor on, where both system clocks are synced and the source's stamps
/// map to system time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Decided {
    /// The clocks agree within the anchor's span.
    SystemTime,
    /// On arrival: the clocks are at least this far apart (positive: the source's ahead).
    Disagree(Seconds),
}

/// A rig's anchor decision for its current stream, and the wait for fresher frames before
/// one.
#[derive(Debug, Default)]
pub(super) struct Deciding {
    /// The source's stream all of it is of: a capture restarted is decided afresh.
    stream: Option<StreamIncarnation>,
    pub(super) decided: Option<Decided>,
    /// The first frame placed further back than the link offset.
    from: Option<Instant>,
    /// The least age, samples, a frame was placed at by system time since `from`.
    least_age: Option<i64>,
}

impl Deciding {
    /// The rig's inputs re-anchor afresh: what they decide is the clocks' state now.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The frame an unanchored input anchors at.
pub(super) struct Frame {
    pub(super) stream: StreamIncarnation,
    pub(super) capture_stamped: bool,
    /// The frame's capture by system time, this rig's samples: none without a map.
    pub(super) local: Option<f64>,
    /// When the link read the frame, on the same line: none without a map.
    pub(super) received: Option<f64>,
    pub(super) synced: bool,
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) latest: u64,
    pub(super) link: u64,
    /// This rig's period.
    pub(super) period: u64,
    pub(super) rate: f64,
    pub(super) now: Instant,
}

/// How an input anchored.
#[derive(Debug, PartialEq)]
pub(super) struct Anchored {
    pub(super) anchor: Anchor,
    /// `local = remote + k`.
    pub(super) k: i64,
    /// It took the rig's standing decision rather than making one.
    pub(super) standing: bool,
}

/// Input `i`'s anchor at frame `f`; none while it waits for a map or fresher frames. The
/// input that starts its rig's stream decides for the rig; an input restarted by that stream
/// (`rejoin`) takes the decision, so one rig's inputs never anchor some by system time and
/// some on arrival for clocks that disagree.
pub(super) fn anchor(d: &mut Deciding, i: &mut InputState, f: &Frame) -> Option<Anchored> {
    let first = *i.first.get_or_insert(f.now);
    let mut anchor = match (f.capture_stamped, f.local, f.synced) {
        (false, _, _) => Anchor::Arrival {
            reason: ArrivalReason::NoCaptureStamps,
        },
        (true, _, false) => Anchor::Arrival {
            reason: ArrivalReason::SystemClock,
        },
        (true, Some(_), true) => Anchor::SystemTime,
        (true, None, true) if f.now.duration_since(first) >= MAP_WAIT => Anchor::Arrival {
            reason: ArrivalReason::NoStampMap,
        },
        (true, None, true) => return None,
    };
    let mut k = f.latest as i64 - f.end as i64;
    let mut standing = false;
    if anchor == Anchor::SystemTime
        && let Some((l, received)) = f.local.zip(f.received)
    {
        let ks = l.round() as i64 - f.start as i64;
        let rejoining = i.rejoin == Some(f.stream);
        if d.stream != Some(f.stream) || !rejoining && d.decided.is_some() {
            // A new stream of the rig, or of the source: neither the decision of the last
            // one nor a wait begun in it is this one's.
            *d = Deciding {
                stream: Some(f.stream),
                ..Deciding::default()
            };
        }
        let decided = match d.decided {
            Some(decided) => {
                standing = true;
                decided
            }
            None => {
                let decided = decide(d, age(received, l, f.end - f.start), f)?;
                *d = Deciding {
                    stream: d.stream,
                    decided: Some(decided),
                    ..Deciding::default()
                };
                decided
            }
        };
        match decided {
            Decided::SystemTime => k = ks,
            Decided::Disagree(by) => {
                anchor = Anchor::Arrival {
                    reason: ArrivalReason::ClocksDisagree { by },
                };
            }
        }
    }
    Some(Anchored {
        anchor,
        k,
        standing,
    })
}

/// The rig's decision from a frame `age` samples old when the link read it, by system
/// time; none while fresher frames are waited for.
fn decide(d: &mut Deciding, age: i64, f: &Frame) -> Option<Decided> {
    let (link, period) = (f.link as i64, f.period as i64);
    let upper = agreeing_upper(link, period);
    // Read before its end was captured, by system time: the source's clock is ahead. A
    // period of that passes, the same slack as at the top, where a frame up to a period
    // older than `upper` may still be in time.
    let outside = if age < -period {
        Some(-age - period)
    } else if age > upper {
        let from = *d.from.get_or_insert(f.now);
        let least = d.least_age.map_or(age, |a| a.min(age));
        d.least_age = Some(least);
        if f.now.duration_since(from) < ANCHOR_WAIT {
            return None;
        }
        (least > upper).then(|| -(least - upper))
    } else {
        None
    };
    Some(match outside {
        None => Decided::SystemTime,
        Some(by) => Decided::Disagree(Seconds(by as f64 / f.rate)),
    })
}

/// How old a frame captured at `local` (this rig's samples, by system time) and `frames`
/// long was when the link read it at `received`, samples. The anchor and the re-decision
/// read this one age, so they never judge the same clocks apart.
pub(super) fn age(received: f64, local: f64, frames: u64) -> i64 {
    received.round() as i64 - (local.round() as i64 + frames as i64)
}

/// The oldest a frame of clocks that agree is when the link reads it, samples. This rig's
/// next block takes it up to a period later, and a block is released a link offset after
/// its end, so a frame read this old is in time whatever the phase between the two rigs'
/// block edges. The frame is no older than the source's hand-off and the network's way, which
/// the default link offset holds with a period of the source to spare.
pub(super) fn agreeing_upper(link: i64, period: i64) -> i64 {
    link - period
}
