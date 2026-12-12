//! The cross-rate windows a tracked relation's rate steps are told by: a short and a long one
//! (40 s, 60 s) that tell a large step within seconds, and a slow one (600 s) that tells a
//! small one.
//!
//! A latency swing the step rule takes as phase tilts a window's least-squares fit by up to
//! 1.5 times its level over the window's span. Over 40 s that is ppm, so the short and long
//! windows' bounds must widen by it ([`super::spread::Spread::rate_bound_ppm`]), and a rate
//! step under the widening goes unseen by them. Over 600 s the same swing tilts the fit by
//! a fraction of a ppm, so the slow window's bound stays near its base and tells such a step,
//! minutes later. The short and long windows widen only once the slow one spans its whole
//! window: in a relation's first ten minutes nothing else would tell a step of a few ppm.
//!
//! A slow window that spans the servo's last full reset reads a rate step it may already
//! have been told for, so it does not tell until it has slid past the reset, ten minutes on:
//! one step cannot trip twice. The other two stay widened meanwhile. Held to their base
//! bounds after every reset they would re-acquire at each swing of a loaded host's stamps
//! (120 µs within 40 s reads 3 ppm), every re-acquire being such a reset: for as long as the
//! load lasts, the inputs handed to the count path and back each time. A step under the
//! widening in those ten minutes is followed by the servo's own loop, the stamps' mean about
//! the tracked phase stated meanwhile as how far the placement lies off them.

use std::cell::Cell;

use ac2_core::clock_rate::{ClockRate, RateWindow};

use super::spread::{RelationSpread, Spread};
use crate::remote::join::{CROSS_LONG_S, CROSS_SHORT_S, CROSS_STEP_S};
use crate::remote::peer_clock::{BOUND_PPM, SHORT_BOUND_PPM};

/// The slow window's span, s: ten minutes, over which the tilt a latency swing within the
/// spread puts on a fit is a fraction of a ppm.
pub(crate) const CROSS_SLOW_S: f64 = 600.0;

/// A point per half second: the slope's error falls with the span, and 1200 points keep the
/// fit cheap once a second.
const SLOW_STEP_S: f64 = 0.5;

/// The slow window is full once its fit spans this much: its whole span but for a point's
/// spacing and the frames' own.
const SLOW_FULL_S: f64 = CROSS_SLOW_S - 1.0;

/// …and stays full while its fit spans this much. A remote gap takes the stretch between the
/// points either side of it out of the pooled span, a point's spacing (half a second) or
/// more; without the margin, gaps every few minutes would keep the window under
/// [`SLOW_FULL_S`] for good. Gaps that take four seconds in all from its span leave it full.
const SLOW_KEEP_S: f64 = CROSS_SLOW_S - 5.0;

/// The relation's cross-rate windows, fed the same points and started over together.
#[derive(Debug, Clone)]
pub(crate) struct CrossWindows {
    pub(crate) short: RateWindow,
    pub(crate) long: RateWindow,
    pub(crate) slow: RateWindow,
    /// The slow window was full when last read ([`SLOW_FULL_S`], [`SLOW_KEEP_S`]).
    slow_full: Cell<bool>,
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
            slow_full: Cell::new(false),
        }
    }

    /// The frame at index `sample` was placed at `ns`; `breaks` as [`RateWindow::push`].
    pub(crate) fn push(&mut self, sample: u64, ns: u64, breaks: bool) {
        self.short.push(sample, ns, breaks);
        self.long.push(sample, ns, breaks);
        self.slow.push(sample, ns, breaks);
    }

    /// The slow window's rate once it is full ([`SLOW_FULL_S`], then [`SLOW_KEEP_S`]).
    fn slow_rate(&self) -> Option<ClockRate> {
        let slow = self.slow_peek();
        self.slow_full.set(slow.is_some());
        slow
    }

    /// The slow window's rate if it is full as last read, without marking it so.
    fn slow_peek(&self) -> Option<ClockRate> {
        let keep = if self.slow_full.get() {
            SLOW_KEEP_S
        } else {
            SLOW_FULL_S
        };
        self.slow.rate().filter(|r| r.span_s >= keep)
    }

    /// How far the servo's placement can be off the stamps' line now, s: the largest, over
    /// the windows that `counts` (as [`Self::told`] reads them, the slow one once full), of
    /// the window's rate less the servo's `rate_ppm`, times its span. A rate step the servo
    /// has not yet followed puts its phase behind the stamps by up to that over the window;
    /// `None` while no window counts.
    pub(super) fn lag_s(&self, rate_ppm: f64, counts: impl Fn(u64) -> bool) -> Option<f64> {
        let lag = |w: &RateWindow, r: Option<ClockRate>| {
            let (r, (_, first_ns)) = r.zip(w.first())?;
            counts(first_ns).then(|| (rate_ppm - r.ppm).abs() * 1e-6 * r.span_s)
        };
        [
            lag(&self.short, self.short.rate()),
            lag(&self.long, self.long.rate()),
            lag(&self.slow, self.slow_peek()),
        ]
        .into_iter()
        .flatten()
        .reduce(f64::max)
    }

    /// The first window whose rate the servo's `rate_ppm` lies beyond its bound from, among
    /// those `counts` (by its oldest point's stamp, ns) and on `spread`'s figure from before
    /// the window: the short, the long, then the slow one once full. The short and long
    /// windows' bounds widen by the spread while the slow one is full, counting or not.
    pub(super) fn told(
        &self,
        rate_ppm: f64,
        spread: &RelationSpread,
        counts: impl Fn(u64) -> bool,
    ) -> Option<Told> {
        let slow = self.slow_rate();
        let wide = slow.is_some();
        let beyond = |w: &RateWindow, r: ClockRate, bound: f64, s| {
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

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    /// Points every half second from `t` s to `end` s, a sample clock exactly on time, but
    /// for half a second of frames lost every `gap_every` s from `t` on, which the next point
    /// says; `each` runs after each point. Where it ended.
    fn feed(
        w: &mut CrossWindows,
        mut t: f64,
        end: f64,
        gap_every: f64,
        each: impl Fn(&CrossWindows, f64),
    ) -> f64 {
        let mut next_gap = t + gap_every;
        while t < end {
            let breaks = gap_every > 0.0 && t >= next_gap;
            if breaks {
                t += 0.5;
                next_gap += gap_every;
            }
            w.push((t * RATE) as u64, (t * 1e9) as u64, breaks);
            each(w, t);
            t += 0.5;
        }
        t
    }

    /// Remote gaps of half a second every three minutes take one to two seconds each from
    /// the slow window's pooled span, some 597 s with three or four in it: once full, it
    /// stays full through them; a window that never spanned its whole does not become full.
    #[test]
    fn gaps_every_few_minutes_keep_a_full_slow_window_full() {
        let mut w = CrossWindows::new(RATE);
        let t = feed(&mut w, 0.0, 601.0, 0.0, |_, _| {});
        assert!(w.slow_rate().is_some());
        feed(&mut w, t, t + 1800.0, 180.0, |w, t| {
            let span = w.slow.rate().map(|r| r.span_s);
            assert!(w.slow_rate().is_some(), "{t}: {span:?}");
        });
        let span = w.slow.rate().expect("a rate").span_s;
        assert!((SLOW_KEEP_S..SLOW_FULL_S).contains(&span), "{span}");

        let mut fresh = CrossWindows::new(RATE);
        feed(&mut fresh, 0.0, 1800.0, 180.0, |w, t| {
            assert!(w.slow_rate().is_none(), "{t}");
        });
    }

    /// The lag bound is the largest of the counting windows' rate differences over their
    /// spans: a servo 2 ppm off stamps exactly on time over a minute lags up to 120 µs. A
    /// window begun before the servo's last full reset does not count; none counting, none.
    #[test]
    fn the_lag_is_the_largest_rate_difference_over_a_counting_windows_span() {
        let mut w = CrossWindows::new(RATE);
        assert_eq!(w.lag_s(2.0, |_| true), None);
        feed(&mut w, 0.0, 120.0, 0.0, |_, _| {});
        let span = w.long.rate().expect("long").span_s;
        let lag = w.lag_s(2.0, |_| true).expect("counts");
        assert!((lag - 2e-6 * span).abs() < 1e-9, "{lag} over {span} s");
        assert!(w.lag_s(0.0, |_| true).expect("counts") < 1e-9);
        assert_eq!(w.lag_s(2.0, |_| false), None);
    }
}
