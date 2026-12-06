//! The cross-rate rule a standing relation is judged by, as the entry shows it: each window's
//! span and bound, the marks' spread, why the unwidened rule is in force when it is, and since
//! when the slow window holds the relation *not locked*.
//!
//! Every figure is the judge's own at the report, quantised so that a steady pair's entry
//! holds still: the entry is republished whenever any of it changes.

use ac2_proto::model::{CrossRule, MinuteCount, StampSpread, StrictReason, WindowBound};
use ac2_proto::units::{Seconds, WallNs};

use super::peer_clock::{BOUND_PPM, Feed, LONG_S, SHORT_BOUND_PPM, SHORT_S, SLOW_S};
use super::standing_verdict::{ENTER_SHARE, HOLD_MINUTES};

/// A bound to a tenth of a ppm. A 60 s figure scatters about 0.4 ppm (sd) on stamps alone, so
/// no figure judged against the bound tells a tenth; and a microsecond the marks' spread moves
/// moves a widened bound by 0.06 to 0.09 ppm, which hundredths would republish.
fn tenths(ppm: f64) -> f64 {
    // `+ 0.0` keeps −0.0 from reading apart from 0.0.
    (ppm * 10.0).round() / 10.0 + 0.0
}

/// A spread to a microsecond: the marks' stamps are wake times of an audio callback, whose
/// latency is told in microseconds, and the journal states the spread so; the figure moves
/// by fractions of one with every block's residuals.
fn micros(s: Seconds) -> Seconds {
    Seconds((s.0 * 1e6).round() / 1e6 + 0.0)
}

fn spread_micros(s: StampSpread) -> StampSpread {
    match s {
        StampSpread::NotMeasured { taken } => StampSpread::NotMeasured {
            taken: micros(taken),
        },
        StampSpread::Measured { spread } => StampSpread::Measured {
            spread: micros(spread),
        },
        StampSpread::AtCeiling { held, scatter } => StampSpread::AtCeiling {
            held: micros(held),
            scatter: micros(scatter),
        },
    }
}

fn window(span_s: f64, bound_ppm: f64) -> WindowBound {
    WindowBound {
        span: Seconds(span_s),
        bound_ppm: tenths(bound_ppm),
    }
}

/// The rule the standing `feed` judges by (as the judge read it); `withheld`: its slow window
/// spans its length but is withheld after a spell the judge could not tell from
/// (`Feed::after`); `slow_held`: since when the slow window holds the relation. `None` for the
/// joined feed, whose rule is fixed.
///
/// Until the slow window counts, agreement takes the 40 s and 60 s windows within the rule
/// unwidened and the minutes are closed on it (`peer_clock::judge`, `Feed::minute_ppm`): that
/// is the rule in force, though a window must pass the widened bound to read *not locked*.
pub(crate) fn rule(feed: Feed, withheld: bool, slow_held: Option<WallNs>) -> Option<CrossRule> {
    let Feed::Standing { spread, .. } = feed else {
        return None;
    };
    let strict = feed.strict().then_some(if withheld {
        StrictReason::AfterCantTell
    } else {
        StrictReason::SlowFilling
    });
    let (short, long) = if strict.is_some() {
        (SHORT_BOUND_PPM, BOUND_PPM)
    } else {
        let b = feed.bounds();
        (b.short_ppm, b.long_ppm)
    };
    Some(CrossRule {
        short: window(SHORT_S, short),
        long: window(LONG_S, long),
        slow: feed.slow_counts().then(|| window(SLOW_S, BOUND_PPM)),
        spread: spread_micros(spread.marks),
        strict,
        slow_held,
    })
}

/// A count of `counted` minutes, `beyond` of them beyond, judged by `bound` (ppm): to tenths
/// as the rule is, the margin the same share of it as the hold's.
pub(crate) fn count(beyond: u32, counted: u32, bound: f64) -> MinuteCount {
    MinuteCount {
        beyond,
        counted,
        needed: HOLD_MINUTES as u32,
        bound_ppm: tenths(bound),
        enter_ppm: tenths(ENTER_SHARE * bound),
    }
}

#[cfg(test)]
#[path = "standing_rule_tests.rs"]
mod tests;
