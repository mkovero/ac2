//! This rig's block stamps with the time base's moves taken out: each stamp less D less
//! L(D) at its time, D read between its reads linearly.
//!
//! When the block stamps run with the steered clock, a move of the time base moves them by
//! as much: the time base ahead by x makes a stamp late by x, and D less L(D) reads +x at
//! that moment. Taking it out leaves what a servo fed such stamps would see; where that is
//! flat through a ramp of the stamps and D together, the move was the time base's and D
//! accounts for it. Nothing here changes what any relation does: it is read for the trace
//! and the hourly row only.

use super::{Entry, Line, Ring, STAMP_LINE_S};
use crate::time_base::StampMiss;

/// A stamp's time may lie this far past D's first or newest read and still take that read.
const HOLD_NS: u64 = 150_000_000;
/// D is read between two reads no farther apart than this (a refused read or two).
const GAP_NS: u64 = 1_500_000_000;
/// A second's line is fitted only on this much of its [`STAMP_LINE_S`] at least.
const LINE_SHARE: f64 = 0.75;

/// D less L(D) at stamp-clock time `at`, ns, from reads `fine` in time order (stamp clock,
/// ns; D less L(D), ns); `None` where D was not read near it.
pub(super) fn d_at(fine: &[(u64, f64)], at: u64) -> Option<f64> {
    let i = fine.partition_point(|p| p.0 <= at);
    let (a, b) = (i.checked_sub(1).map(|j| fine[j]), fine.get(i));
    match (a, b) {
        (Some(a), Some(b)) if b.0 - a.0 <= GAP_NS => {
            let u = (at - a.0) as f64 / (b.0 - a.0) as f64;
            Some(a.1 + (b.1 - a.1) * u)
        }
        (Some(a), _) if at - a.0 <= HOLD_NS => Some(a.1),
        (_, Some(b)) if b.0 - at <= HOLD_NS => Some(b.1),
        _ => None,
    }
}

/// A least-squares line through `(x, y)`: (mean x, value there, slope); `None` under two
/// points or with no spread in x.
fn fit(pts: impl Iterator<Item = (f64, f64)> + Clone) -> Option<(f64, f64, f64)> {
    let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
    for (x, y) in pts.clone() {
        (n, sx, sy) = (n + 1.0, sx + x, sy + y);
    }
    if n < 2.0 {
        return None;
    }
    let (mx, my) = (sx / n, sy / n);
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for (x, y) in pts {
        (sxx, sxy) = (sxx + (x - mx) * (x - mx), sxy + (x - mx) * (y - my));
    }
    (sxx > 0.0).then(|| (mx, my, sxy / sxx))
}

/// The line of the stamps less D over the step's fitted seconds, against the step's own
/// line: the stamps less D carry D's level and drift over those seconds, which their own
/// line takes up as the stamps' line takes up theirs.
#[derive(Debug, Clone, Copy)]
pub(super) struct LessLine {
    x0: u64,
    mx: f64,
    my: f64,
    slope: f64,
}

impl LessLine {
    fn at(&self, start: u64) -> f64 {
        self.my + self.slope * ((i128::from(start) - i128::from(self.x0)) as f64 - self.mx)
    }
}

impl Ring {
    /// D less L(D) at block `e`'s capture stamp.
    fn d_of(&self, e: &Entry) -> Option<f64> {
        (e.capture_ns != 0)
            .then(|| d_at(&self.d.fine, e.capture_ns))
            .flatten()
    }

    /// `e`'s stamp less D, against the step's line and the line of the stamps less D, ns
    /// (positive: late); `None` where D was not read near it.
    pub(super) fn less_d(&self, line: &Line, less: &LessLine, e: &Entry) -> Option<f64> {
        self.d_of(e).map(|g| line.stamp(e) - g - less.at(e.start))
    }

    /// The line of the stamps less D over the step's fitted seconds (blocks from `line`'s
    /// first to `fit_end`); `None` where D covered too little of them.
    pub(super) fn less_line(&self, line: &Line, fit_end: u64) -> Option<LessLine> {
        let x0 = line.x0;
        let pts = self
            .iter()
            .filter(|e| (x0..fit_end).contains(&e.start))
            .filter_map(|e| {
                self.d_of(e)
                    .map(|g| ((e.start - x0) as f64, line.stamp(e) - g))
            })
            .collect::<Vec<_>>();
        if (pts.len() as f64) < LINE_SHARE * line.blocks as f64 {
            return None;
        }
        fit(pts.iter().copied()).map(|(mx, my, slope)| LessLine { x0, mx, my, slope })
    }

    /// The newest second's mean of the block stamps less the line of the [`STAMP_LINE_S`]
    /// before it, as they came and with D taken out; `None` without enough unbroken stamped
    /// seconds.
    pub(super) fn second_miss(&self) -> Option<StampMiss> {
        let newest = self.newest()?.start;
        let rate = self.rate;
        let second = newest.saturating_sub(rate as u64);
        let from = newest.saturating_sub(((STAMP_LINE_S + 1.0) * rate) as u64);
        let held = || {
            self.iter()
                .filter(move |e| e.start >= from && e.capture_ns != 0)
        };
        let first = held().next()?;
        // A break can move the stamps against the sample count: no line across one.
        if self.newest()?.breaks != first.breaks
            || ((second.saturating_sub(first.start)) as f64) < LINE_SHARE * STAMP_LINE_S * rate
        {
            return None;
        }
        let (x0, y0) = (first.start, first.capture_ns);
        let xy = move |e: &Entry| {
            (
                (e.start - x0) as f64,
                (i128::from(e.capture_ns) - i128::from(y0)) as f64,
            )
        };
        let miss = |pts: &[(f64, f64, bool)]| {
            let (mx, my, slope) = fit(pts.iter().filter(|p| !p.2).map(|p| (p.0, p.1)))?;
            let now: Vec<f64> = pts
                .iter()
                .filter(|p| p.2)
                .map(|p| p.1 - my - slope * (p.0 - mx))
                .collect();
            (!now.is_empty()).then(|| now.iter().sum::<f64>() / now.len() as f64)
        };
        let raw: Vec<(f64, f64, bool)> = held()
            .map(|e| {
                let (x, y) = xy(e);
                (x, y, e.start >= second)
            })
            .collect();
        let less: Option<Vec<(f64, f64, bool)>> = held()
            .map(|e| {
                let (x, y) = xy(e);
                self.d_of(e).map(|g| (x, y - g, e.start >= second))
            })
            .collect();
        Some(StampMiss {
            raw_ns: miss(&raw)?,
            less_d_ns: less.as_deref().and_then(miss),
        })
    }
}
