//! Where an input's remote index lands on this rig's: by system time, or on arrival. Whether
//! two rigs' system clocks agree is one fact for every input of a rig, so it is decided once
//! per rig and stream (`docs/design/tracked-clocks.md` §4.5).

use std::time::{Duration, Instant};

use ac2_proto::model::{Anchor, ArrivalReason};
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
    decided: Option<Decided>,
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
    pub(super) capture_stamped: bool,
    /// The frame's capture by system time, this rig's samples: none without a map.
    pub(super) local: Option<f64>,
    pub(super) synced: bool,
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) latest: u64,
    pub(super) link: u64,
    /// The remote rig's period, this rig's samples.
    pub(super) period: u64,
    pub(super) rate: f64,
    pub(super) now: Instant,
}

/// Input `i`'s anchor and its `k` (`local = remote + k`) at frame `f`; none while it waits for
/// a map or fresher frames. The input that starts its rig's stream decides for the rig; an
/// input restarted by that stream (`rejoin`) takes the decision, so one rig's inputs never
/// anchor some by system time and some on arrival for clocks that disagree.
pub(super) fn anchor(d: &mut Deciding, i: &mut InputState, f: &Frame) -> Option<(Anchor, i64)> {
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
    if anchor == Anchor::SystemTime
        && let Some(l) = f.local
    {
        let ks = l.round() as i64 - f.start as i64;
        if !i.rejoin && d.decided.is_some() {
            // A new stream of the rig: the decision of the last one is not this one's.
            d.clear();
        }
        let decided = match d.decided {
            Some(decided) => decided,
            None => {
                let decided = decide(d, ks, f)?;
                *d = Deciding {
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
    Some((anchor, k))
}

/// The rig's decision from a frame placed by system time at `ks`; none while fresher frames
/// are waited for.
fn decide(d: &mut Deciding, ks: i64, f: &Frame) -> Option<Decided> {
    let (link, period) = (f.link as i64, f.period as i64);
    // How long before now this block's end was captured, by system time: between none (less
    // one hand-off of this rig) and the link offset. How far outside that span: at least this
    // far apart are the clocks.
    let age = f.latest as i64 - (f.end as i64 + ks);
    let outside = if age < -period {
        Some(-age - period)
    } else if age > link {
        let from = *d.from.get_or_insert(f.now);
        let least = d.least_age.map_or(age, |a| a.min(age));
        d.least_age = Some(least);
        if f.now.duration_since(from) < ANCHOR_WAIT {
            return None;
        }
        (least > link).then(|| -(least - link))
    } else {
        None
    };
    Some(match outside {
        None => Decided::SystemTime,
        Some(by) => Decided::Disagree(Seconds(by as f64 / f.rate)),
    })
}
