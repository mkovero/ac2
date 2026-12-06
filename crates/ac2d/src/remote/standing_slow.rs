//! How the standing feed's slow window enters what is shown.
//!
//! The minutes judge a rate by bounds widened as far as the marks' swings reach, which on a
//! relation whose swings reach 100 µs leaves several ppm untold. The slow window's fit spans
//! ten minutes and is judged by the rule as it stands (see `peer_clock::SLOW_S`): one figure
//! beyond it is ten minutes of marks on one sign, the evidence the minutes' hold counts
//! minute by minute. So a slow figure beyond the rule shows *not locked* at once, in place of
//! whatever the minutes show, and takes agreement away with it. It shows until the figure has
//! stayed under the margin that ends a count of minutes for a whole minute, or the window no
//! longer counts (a hole, a new run, a spell the judge could not tell from), and the minutes'
//! hold, which kept running beneath, shows again. Each time it begins counts as a count
//! begun for the minutes' flap rule; and the slow window has its own, over a span its own
//! cycle fits in: going beyond and coming back takes ten-minute fits each way, so three
//! entries cannot fall within the minutes' half hour, and [`FLAP_COUNTS`] within
//! [`SLOW_FLAP_WINDOW`] read as a pair wandering across the rule: *not steady* in place of
//! *not locked* and of agreement, until that span passes with no entry.
//!
//! The cost of excusing swings: a rate that appears on a locked pair whose marks swing is
//! told by the widened minutes only once it is past their bound; below that by the slow
//! window, whose fit of a rate R that began a share `a` of its span ago reads
//! R·(3a² − 2a³), so it reaches the rule a time after the onset that falls with R. On a
//! locked pair whose marks swing 100 µs, with neither rig's own line moving
//! (`standing_slow_tests`): agreement stays shown for about 330 s after a 3.5 ppm onset and
//! 260 s after 5 ppm, as the slow fit takes to reach the rule; 12 ppm passes the widened
//! minutes' bound and agreement goes at the minute's close about 30 s after the onset, *not
//! locked* following at about 155 s. An onset on one rig only moves its own line, which
//! takes agreement away at the next minute's close.

use std::collections::VecDeque;
use std::time::Duration;

use ac2_proto::model::{CantTellReason, NotLockedReason, PeerRelation};
use ac2_proto::units::Seconds;

use super::peer_clock::{BOUND_PPM, SLOW_S};
use super::standing_verdict::{ENTER_SHARE, FIGURE_STEP, FLAP_COUNTS, FLAP_WINDOW};

/// The figure under the margin this long before the slow window lets go: one report under
/// it says no more than one report over the rule.
const LEAVE_AFTER: Duration = Duration::from_secs(60);
/// The span the slow window's own entries are counted over: four of the minutes'.
pub(crate) const SLOW_FLAP_WINDOW: Duration = Duration::from_secs(4 * FLAP_WINDOW.as_secs());

/// Whether the slow window's figure holds the shown relation *not locked*, and the figure
/// shown with it.
#[derive(Debug, Default)]
pub(crate) struct SlowHold {
    /// The figure shown, ppm, moved only by more than [`FIGURE_STEP`]; `None`: not held.
    held: Option<f64>,
    under_since: Option<Duration>,
    /// When it began holding, within [`SLOW_FLAP_WINDOW`], and the least and greatest
    /// figure since the first of them.
    entries: VecDeque<Duration>,
    range: Option<(f64, f64)>,
    /// It let go because the window stopped counting: holding again when it counts again is
    /// the same entry, not a new one.
    lapsed: bool,
}

/// The slow window began or ended holding the relation, for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SlowTurn {
    /// Beyond the rule at this figure, ppm.
    Began(f64),
    /// Let go at this figure (`None`: the window no longer counts).
    Ended(Option<f64>),
}

impl SlowTurn {
    pub(crate) fn text(self) -> String {
        let over = format!("over {SLOW_S:.0} s (bound ±{BOUND_PPM:.2} ppm)");
        match self {
            Self::Began(p) => format!("slow window {p:+.2} ppm {over}: not locked"),
            Self::Ended(Some(p)) => format!(
                "slow window {p:+.2} ppm {over}, under ±{:.2} ppm for {} s: the minutes show",
                ENTER_SHARE * BOUND_PPM,
                LEAVE_AFTER.as_secs()
            ),
            Self::Ended(None) => format!("slow window {over} no longer counts: the minutes show"),
        }
    }
}

impl SlowHold {
    /// The slow window's figure (ppm, span s) at `now` (time since the daemon's start), given
    /// only when it counts and the judge can tell: whether it began or ended holding.
    pub(crate) fn step(&mut self, slow: Option<(f64, f64)>, now: Duration) -> Option<SlowTurn> {
        let slow = slow.map(|(p, _)| hundredths(p));
        let old = |t: &Duration| now.saturating_sub(*t) > SLOW_FLAP_WINDOW;
        while self.entries.front().is_some_and(old) {
            self.entries.pop_front();
        }
        if self.entries.is_empty() {
            self.range = None;
        }
        let turn = self.turn(slow, now);
        match turn {
            Some(SlowTurn::Began(_)) if !self.lapsed => self.entries.push_back(now),
            Some(SlowTurn::Ended(Some(_))) => self.lapsed = false,
            Some(SlowTurn::Ended(None)) => self.lapsed = true,
            _ => {}
        }
        if let Some(p) = slow.filter(|_| !self.entries.is_empty()) {
            let (low, high) = self.range.unwrap_or((p, p));
            self.range = Some((low.min(p), high.max(p)));
        }
        turn
    }

    /// Whether the slow window keeps crossing the rule, with the figures it read meanwhile.
    fn wandering(&self) -> Option<(f64, f64)> {
        self.range.filter(|_| self.entries.len() >= FLAP_COUNTS)
    }

    /// Whether what is shown is the slow window's, not the minutes' hold's.
    pub(crate) fn shows(&self, minutes: &PeerRelation) -> bool {
        match self.wandering() {
            Some(_) => {
                self.held.is_some()
                    || matches!(minutes, PeerRelation::Agree | PeerRelation::Measuring)
            }
            None => self.held.is_some(),
        }
    }

    /// The relation to show in place of `minutes`, the minutes' hold's: *not locked* while
    /// held; while wandering *not steady* in place of that and of agreement or measuring,
    /// what the minutes found otherwise.
    pub(crate) fn over(&self, minutes: PeerRelation) -> PeerRelation {
        if !self.shows(&minutes) {
            return minutes;
        }
        match (self.wandering(), self.held) {
            (Some((low, high)), _) => PeerRelation::CantTell {
                reason: CantTellReason::NotSteady {
                    low,
                    high,
                    line: None,
                },
            },
            (None, Some(p)) => not_locked(p),
            (None, None) => minutes,
        }
    }

    /// The figure held, ppm.
    pub(crate) fn figure(&self) -> Option<f64> {
        self.held
    }

    fn turn(&mut self, slow: Option<f64>, now: Duration) -> Option<SlowTurn> {
        match (self.held, slow) {
            (None, Some(p)) if p.abs() > BOUND_PPM => {
                self.held = Some(p);
                self.under_since = None;
                Some(SlowTurn::Began(p))
            }
            (None, _) => None,
            (Some(_), None) => {
                self.held = None;
                Some(SlowTurn::Ended(None))
            }
            (Some(was), Some(p)) => {
                if p.abs() >= ENTER_SHARE * BOUND_PPM {
                    self.under_since = None;
                } else if now.saturating_sub(*self.under_since.get_or_insert(now)) >= LEAVE_AFTER {
                    self.held = None;
                    return Some(SlowTurn::Ended(Some(p)));
                }
                if (p - was).abs() > FIGURE_STEP {
                    self.held = Some(p);
                }
                None
            }
        }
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
