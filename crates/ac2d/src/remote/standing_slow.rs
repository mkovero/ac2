//! How the standing feed's slow window enters what is shown.
//!
//! The minutes judge a rate by bounds widened as far as the marks' swings reach, which on a
//! relation whose swings reach 100 µs leaves several ppm untold. The slow window's fit spans
//! ten minutes and is judged by the rule as it stands (see `peer_clock::SLOW_S`): one figure
//! beyond it is ten minutes of marks on one sign, the evidence the minutes' hold counts
//! minute by minute. So a slow figure beyond the rule shows *not locked* at once, in place of
//! whatever the minutes show, and takes agreement away with it.
//!
//! It lets go only once the figure has read within the rule for over a whole window (see
//! [`LEAVE_AFTER`]): the marks behind it are then all new since it last read beyond. Any shorter
//! time would be the same marks read again, since a level change Δ pulls the fit by 6a(1 − a)·Δ/600
//! for the whole time it crosses the window (`a`: the share of the window after it). A step of
//! system time against a rate the window holds can take the figure under the rule for minutes;
//! letting go then would show agreement on a pair still apart. Evidence that stops (a hole, marks
//! or link gone, a spell the judge cannot tell from) says nothing either way: what is missing or
//! untold shows as it is, the hold standing beneath it, which shows again as the judge can tell
//! again and judges once the window counts again, still needing over a whole window within to let
//! go. A second or two unread while the window still counts (marks or the link gone for less than a
//! hole that cuts it) does not start that time again. Only a new run on either side lets go at
//! once: its sample indices mean something new.
//!
//! While held, the figure shown is the slow window's, moved in steps of [`FIGURE_STEP`] and
//! standing still while the window does not count; it may read within the rule until the
//! window has been within it for longer than its whole length.
//!
//! With a window's wait to let go, the slow verdict cannot change faster than once a window,
//! so it needs no flap rule of its own, and it does not feed the minutes' one. A pair whose
//! rate wanders across the rule shows *not locked* while the slow window reads beyond and for
//! over a window after: the intended reading, since every window of it held a rate past the rule.
//!
//! The costs, as `standing_slow_tests` and `standing_hold_tests` measure them:
//! - A rate that appears on a locked pair whose marks swing (with neither rig's own line
//!   moving) is told by the widened minutes only once past their bound; below that by the
//!   slow window, whose fit of a rate R that began a share `a` of its span ago reads
//!   R·(3a² − 2a³). Agreement stays shown about 520 s after a 2.1 ppm onset, 465 s after
//!   2.3, 330 s after 3.5 and 260 s after 5. Rates past the widened minutes' bound (12 ppm on
//!   100 µs swings) lose agreement at the close of the minute the onset fell in.
//! - A rate on one rig only, against its own system clock, moves that rig's own line, which
//!   takes agreement away at the next minute's close whatever the cross bounds.
//! - A step of system time over about 800 µs on a locked pair reads beyond the rule on the
//!   slow fit while it crosses the window and shows *not locked* until over a window after
//!   (a 1 ms step: beyond from 167 s to 434 s after it, let go at 1045 s): it costs a servo
//!   the time, not a wrong agreement.
//! - A system clock that moves against a held rate for long enough pulls the slow fit within
//!   the rule for over a window and lets the hold go on a pair still apart: on 3 ppm, a slew
//!   of 1.5 ppm for 20 minutes lets go about 980 s into it and agreement shows for about
//!   455 s, until the slew has left the window; two 1 ms steps of one sign five minutes apart
//!   let go about 633 s after the first and agreement shows for about 200 s. Left so: system
//!   clocks that slew by ppm for tens of minutes are themselves beyond what the cross rate
//!   can be read through, and what speaks then is the own-line rule and the judge's reasons
//!   about the system clocks.
//! - A rate wandering about zero under the widened minutes' bound with a period under ten
//!   minutes averages out of the slow fit and is not told by the cross rate.
//! - Until the slow window counts, for ten minutes after a (re)start or after a hole long
//!   enough to stop it counting, the minutes and windows are judged by the rule as it stands.

use std::time::Duration;

use ac2_proto::model::{CantTellReason, NotLockedReason, PeerRelation};
use ac2_proto::units::Seconds;

use super::peer_clock::{BOUND_PPM, SLOW_S};
use super::standing_verdict::FIGURE_STEP;

/// Over a whole slow window of reports within the rule: the marks behind the last of them were
/// all taken after it last read beyond. Over, not equal: a single step of system time crossing
/// the window pulls the fit toward zero for just under a window (2.1 ppm with a 1.6 ms step
/// reads within for about 593 s), so a leave of exactly a window could end on that one step.
const LEAVE_AFTER: Duration = Duration::from_secs(SLOW_S as u64 + 10);

/// Whether the slow window's figure holds the shown relation *not locked*, and the figure
/// shown with it.
#[derive(Debug, Default)]
pub(crate) struct SlowHold {
    /// The figure shown, ppm, moved only by more than [`FIGURE_STEP`]; `None`: not held.
    held: Option<f64>,
    /// Since when every report the window counted read within the rule.
    within_since: Option<Duration>,
    /// Since when it is held.
    held_from: Option<Duration>,
}

/// The slow window began or ended holding the relation, for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SlowTurn {
    /// Beyond the rule at this figure, ppm.
    Began(f64),
    /// Within the rule a whole window, at this figure, ppm.
    Ended(f64),
    /// A new run: what it held was another run's.
    NewRun,
}

impl SlowTurn {
    pub(crate) fn text(self) -> String {
        let over = format!("over {SLOW_S:.0} s (bound ±{BOUND_PPM:.2} ppm)");
        match self {
            Self::Began(p) => format!("slow window {p:+.2} ppm {over}: not locked"),
            Self::Ended(p) => format!(
                "slow window {p:+.2} ppm {over}, within for {} s: the minutes show",
                LEAVE_AFTER.as_secs()
            ),
            Self::NewRun => "a new run: the slow window's not locked lets go".into(),
        }
    }
}

impl SlowHold {
    /// The slow window's figure (ppm, span s) at `now` (time since the daemon's start), given
    /// when marks feed the window, it counts and the judge can tell; `counts`: the window
    /// counts, fed this second or not. Whether it began or ended holding.
    ///
    /// The time within runs from the last report that read beyond or in which the window did
    /// not count (a hole that cut it, a new run, a spell the judge could not tell from). A
    /// report that only carries no figure while the window still counts (marks or the link
    /// gone for a second or two, less than a hole that cuts it) leaves it running: the fit
    /// moves by thousandths of a ppm a second, so a second unread hides no excursion.
    pub(crate) fn step(
        &mut self,
        slow: Option<(f64, f64)>,
        counts: bool,
        now: Duration,
    ) -> Option<SlowTurn> {
        // The raw figure, as the judge compares it; the shown one in hundredths.
        let Some(p) = slow.map(|(p, _)| p) else {
            if !counts {
                self.within_since = None;
            }
            return None;
        };
        let Some(was) = self.held else {
            if p.abs() <= BOUND_PPM {
                return None;
            }
            self.held = Some(hundredths(p));
            self.within_since = None;
            self.held_from = Some(now);
            return Some(SlowTurn::Began(hundredths(p)));
        };
        if p.abs() > BOUND_PPM {
            self.within_since = None;
        } else if now.saturating_sub(*self.within_since.get_or_insert(now)) >= LEAVE_AFTER {
            *self = Self::default();
            return Some(SlowTurn::Ended(hundredths(p)));
        }
        if (p - was).abs() > FIGURE_STEP {
            self.held = Some(hundredths(p));
        }
        None
    }

    /// A new run on either side: nothing held stays.
    pub(crate) fn restart(&mut self) -> Option<SlowTurn> {
        let held = self.held.is_some();
        *self = Self::default();
        held.then_some(SlowTurn::NewRun)
    }

    /// The relation to show in place of `minutes`, the minutes' hold's: *not locked* while
    /// held, in place of what the minutes made of the cross rate (agreement, measuring, their
    /// cross-rate verdict, not steady). Evidence missing, a spell the judge cannot tell from,
    /// nominal rates apart (no rate) and one rig's own line beyond the rule (not locked too,
    /// and naming the rig) show as they are, the hold standing beneath them.
    pub(crate) fn over(&self, minutes: PeerRelation) -> PeerRelation {
        let as_is = match minutes {
            PeerRelation::CantTell { reason } => {
                !matches!(reason, CantTellReason::NotSteady { .. })
            }
            PeerRelation::NotLocked { reason } => {
                !matches!(reason, NotLockedReason::CrossRate { .. })
            }
            _ => false,
        };
        match self.held {
            Some(p) if !as_is => not_locked(p),
            _ => minutes,
        }
    }

    /// The figure held, ppm.
    pub(crate) fn figure(&self) -> Option<f64> {
        self.held
    }

    /// Since when it is held (time since the daemon's start); `None`: not held.
    pub(crate) fn held_from(&self) -> Option<Duration> {
        self.held_from
    }
}

/// The relation the slow window shows at `ppm`.
pub(crate) fn not_locked(ppm: f64) -> PeerRelation {
    PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm,
            over: Seconds(SLOW_S),
        },
    }
}

fn hundredths(x: f64) -> f64 {
    // `+ 0.0` keeps −0.00 from reading apart from 0.00.
    (x * 100.0).round() / 100.0 + 0.0
}

#[cfg(test)]
#[path = "standing_slow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "standing_strict_tests.rs"]
mod strict_tests;

#[cfg(test)]
#[path = "standing_hold_tests.rs"]
mod hold_tests;
