//! The cross-rate windows a tracked relation's rate steps are told by: a short and a long one
//! (40 s, 60 s) that tell a large step within seconds, and a slow one (600 s) that tells a
//! small one.
//!
//! A latency swing the step rule takes as phase tilts a window's least-squares fit by up to
//! 1.5 times its level over the window's span. Over 40 s that is ppm, so the short and long
//! windows' bounds must widen by it ([`super::spread::Spread::rate_bound_ppm`]), and a rate
//! step under the widening goes unseen by them. Over 600 s the same swing tilts the fit by
//! a fraction of a ppm, so the slow window's bound stays near its base and tells such a step,
//! minutes later. The short and long windows widen only while the slow one spans its whole
//! window: before that, nothing else would tell a step of a few ppm, and a swing costs at
//! most a re-acquire, cheap against a rate step followed blind.

use ac2_core::clock_rate::RateWindow;

use super::spread::{RelationSpread, Spread};
use crate::remote::join::{CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S};
use crate::remote::peer_clock::{BOUND_PPM, SHORT_BOUND_PPM};

/// The slow window's span, s: ten minutes, over which the tilt a latency swing within the
/// spread puts on a fit is a fraction of a ppm.
pub(crate) const CROSS_SLOW_S: f64 = 600.0;

/// A point per half second: the slope's error falls with the span, and 1200 points keep the
/// fit cheap once a second.
const SLOW_STEP_S: f64 = 0.5;

/// The slow window counts once its fit spans this much: its whole span but for a point's
/// spacing and the frames' own.
const SLOW_FULL_S: f64 = CROSS_SLOW_S - 1.0;

/// The relation's cross-rate windows, fed the same points and started over together.
#[derive(Debug, Clone)]
pub(crate) struct CrossWindows {
    pub(crate) short: RateWindow,
    pub(crate) long: RateWindow,
    pub(crate) slow: RateWindow,
}

/// A window that told a rate step.
#[derive(Debug, Clone, Copy)]
pub(super) struct Told {
    /// The window's rate and span.
    pub(super) ppm: f64,
    pub(super) span_s: f64,
    /// The bound the servo's rate was beyond, ppm, and the spread it was figured by.
    pub(super) bound: f64,
    pub(super) spread: Spread,
    /// The window's oldest point's stamp, ns.
    pub(super) first_ns: u64,
}

impl CrossWindows {
    /// Empty windows at `rate` Hz.
    pub(crate) fn new(rate: f64) -> Self {
        Self {
            short: RateWindow::new(rate, CROSS_SHORT_S, CROSS_STEP_S),
            long: RateWindow::new(rate, CROSS_LONG_S, CROSS_STEP_S),
            slow: RateWindow::new(rate, CROSS_SLOW_S, SLOW_STEP_S),
        }
    }

    /// The frame at index `sample` was placed at `ns`; `breaks` as [`RateWindow::push`].
    pub(crate) fn push(&mut self, sample: u64, ns: u64, breaks: bool) {
        self.short.push(sample, ns, breaks);
        self.long.push(sample, ns, breaks);
        self.slow.push(sample, ns, breaks);
    }

    /// The first window whose rate the servo's `rate_ppm` lies beyond its bound from, among
    /// those `counts` (by its oldest point's stamp, ns) and on `spread`'s figure from before
    /// the window: the short, the long, then the slow one once full. The short and long
    /// windows' bounds widen by the spread only while the slow one is full.
    pub(super) fn told(
        &self,
        rate_ppm: f64,
        spread: &RelationSpread,
        counts: impl Fn(u64) -> bool,
    ) -> Option<Told> {
        let slow = self.slow.rate().filter(|r| r.span_s >= SLOW_FULL_S);
        let wide = slow.is_some();
        let beyond = |w: &RateWindow, r: ac2_core::clock_rate::ClockRate, bound: f64, s| {
            let (_, first_ns) = w.first()?;
            (counts(first_ns) && (rate_ppm - r.ppm).abs() > bound).then_some(Told {
                ppm: r.ppm,
                span_s: r.span_s,
                bound,
                spread: s,
                first_ns,
            })
        };
        for (w, base) in [(&self.short, SHORT_BOUND_PPM), (&self.long, BOUND_PPM)] {
            let Some(r) = w.rate() else {
                continue;
            };
            let s = spread.before(r.span_s);
            let bound = if wide {
                s.rate_bound_ppm(base, r.span_s)
            } else {
                base
            };
            if let Some(t) = beyond(w, r, bound, s) {
                return Some(t);
            }
        }
        let r = slow?;
        let s = spread.before(r.span_s);
        beyond(&self.slow, r, s.slow_rate_bound_ppm(BOUND_PPM, r.span_s), s)
    }
}
