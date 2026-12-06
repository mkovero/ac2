//! How the standing feed's slow window enters what is shown.
//!
//! The minutes judge a rate by bounds widened as far as the marks' swings reach, which on a
//! relation whose swings reach 100 µs leaves several ppm untold. The slow window's fit spans
//! ten minutes, its bound widened by a tenth as much: one figure beyond it is ten minutes of
//! marks on one sign, the evidence the minutes' hold counts minute by minute. So a slow
//! figure beyond its bound shows *not locked* at once, in place of whatever the minutes
//! show, and takes agreement away with it. It shows until the figure falls below the same
//! margin under the bound that ends a count of minutes, or the window no longer spans its
//! whole length (a hole, a new run), and the minutes' hold, which kept running beneath,
//! shows again. The ten-minute rule keeps telling what it told before: rates beyond the
//! minute's bound, and own lines.
//!
//! The slow window is read only while the judge can tell, and only once its whole span lies
//! after the last report it could not: a system clock that may have moved then moves the
//! marks across the span, which the fit would read as a rate.

use std::time::Duration;

use ac2_proto::model::{NotLockedReason, PeerRelation};
use ac2_proto::units::Seconds;

use super::peer_clock::SLOW_S;
use super::standing_verdict::ENTER_SHARE;

/// Whether the slow window's figure holds the shown relation *not locked*.
#[derive(Debug, Default)]
pub(crate) struct SlowHold {
    held: bool,
}

impl SlowHold {
    /// The slow window's figure and its bound, ppm, at `now` (time since the daemon's start),
    /// with the last report the judge could not tell from (`stopped`) and whether it can tell
    /// now (`tells`): the relation to show in place of the minutes' hold, if any.
    pub(crate) fn step(
        &mut self,
        slow: Option<(f64, f64)>,
        bound: f64,
        tells: bool,
        stopped: Option<Duration>,
        now: Duration,
    ) -> Option<PeerRelation> {
        let whole =
            stopped.is_none_or(|t| now.saturating_sub(t) >= Duration::from_secs_f64(SLOW_S));
        let slow = slow.filter(|_| tells && whole).map(|(ppm, _)| ppm);
        self.held = match slow {
            Some(p) if p.abs() > bound => true,
            Some(p) => self.held && p.abs() >= ENTER_SHARE * bound,
            None => false,
        };
        let ppm = slow.filter(|_| self.held)?;
        Some(PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(SLOW_S),
            },
        })
    }
}
