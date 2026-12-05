//! The small statistics behind the rows, in fixed storage.

use super::{EVENT_NS, HourSec, MINUTE_S, PIECE_S, Sec};

/// The median of `v` (reordered); `None` for none.
pub(super) fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let m = v.len() / 2;
    let (_, &mut hi, _) = v.select_nth_unstable_by(m, f64::total_cmp);
    if v.len() % 2 == 1 {
        return Some(hi);
    }
    let lo = v[..m].iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some(0.5 * (lo + hi))
}

/// Least squares `y = a + b · x` through the finite points; `None` under two distinct `x`.
pub(super) fn fit(points: impl Iterator<Item = (f64, f64)> + Clone) -> Option<(f64, f64)> {
    let ok = points.filter(|(x, y)| x.is_finite() && y.is_finite());
    let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
    for (x, y) in ok.clone() {
        n += 1.0;
        sx += x;
        sy += y;
    }
    if n < 2.0 {
        return None;
    }
    let (mx, my) = (sx / n, sy / n);
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for (x, y) in ok {
        sxx += (x - mx) * (x - mx);
        sxy += (x - mx) * (y - my);
    }
    if sxx.is_nan() || sxx <= 0.0 {
        return None;
    }
    let b = sxy / sxx;
    let a = my - b * mx;
    (a.is_finite() && b.is_finite()).then_some((a, b))
}

/// Least, median and largest of the finite values `of` the seconds.
pub(super) fn spread(secs: &[Sec], of: impl Fn(&Sec) -> f64) -> (f64, f64, f64) {
    let mut buf = [0.0; MINUTE_S];
    let mut n = 0;
    for s in secs {
        let v = of(s);
        if v.is_finite() && n < MINUTE_S {
            buf[n] = v;
            n += 1;
        }
    }
    let v = &mut buf[..n];
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    match median(v) {
        Some(m) => (lo, m, hi),
        None => (f64::NAN, f64::NAN, f64::NAN),
    }
}

/// One series' hour after the 10-minute detrend, ns: robust spread (1.48 · median
/// absolute deviation), peak-to-peak, signed least and most, and the longest run of
/// consecutive wall seconds beyond ±[`EVENT_NS`].
#[derive(Debug, Clone, Copy)]
pub(super) struct HourFigures {
    pub(super) mad: f64,
    pub(super) pp: f64,
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) run: u32,
}

impl HourFigures {
    pub(super) const NONE: Self = Self {
        mad: f64::NAN,
        pp: f64::NAN,
        lo: f64::NAN,
        hi: f64::NAN,
        run: 0,
    };

    /// Each figure the worse of the two.
    fn larger(self, o: Self) -> Self {
        Self {
            mad: self.mad.max(o.mad),
            pp: self.pp.max(o.pp),
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
            run: self.run.max(o.run),
        }
    }
}

/// [`HourFigures`] of one series, each the larger of two detrends: pieces on the wall's
/// 10 minutes and pieces 5 minutes off them. A level step on a piece's edge is taken up by
/// the lines either side of it and leaves almost no residual; the other placement has it
/// mid-piece, where one line cannot follow it. `hour` starts with `carry` seconds of the
/// hour before, which only the placement 5 minutes off reads: on the wall's 10 minutes
/// the hour's edge is a piece's edge, and those pieces were whole in the hour before.
pub(super) fn hour_figures(
    hour: &[HourSec],
    carry: usize,
    scratch: &mut [f64],
    of: impl Fn(&HourSec) -> (f64, f64),
) -> HourFigures {
    let on = detrended(hour.get(carry..).unwrap_or_default(), scratch, &of, 0);
    on.larger(detrended(hour, scratch, &of, PIECE_S / 2))
}

/// One series after a straight line through each piece of it is taken out. A piece is one
/// frozen line's part of one 10-minute wall span, `shift_s` seconds off the wall's: parts
/// on different lines have different origins, and across 10 minutes a crystal's change of
/// rate leaves under a µs of curvature, where across an hour it can leave tens. The least,
/// most and runs are read while the residuals are in time order, before the medians
/// reorder them.
pub(super) fn detrended(
    hour: &[HourSec],
    scratch: &mut [f64],
    of: &impl Fn(&HourSec) -> (f64, f64),
    shift_s: u64,
) -> HourFigures {
    let piece = |h: &HourSec| (h.line, h.wall_s.wrapping_add(shift_s) / PIECE_S);
    let mut n = 0;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut run, mut longest) = (0u32, 0u32);
    let mut prev_s: Option<u64> = None;
    let mut start = 0;
    while start < hour.len() {
        let key = piece(&hour[start]);
        let end = hour[start..]
            .iter()
            .position(|h| piece(h) != key)
            .map_or(hour.len(), |k| start + k);
        let part = &hour[start..end];
        let x0 = part[0].frame;
        let point = |h: &HourSec| {
            let (dx, v) = of(h);
            (h.frame.wrapping_sub(x0) as i64 as f64 + dx, v)
        };
        if let Some((a, b)) = fit(part.iter().map(point)) {
            for h in part {
                let (x, y) = point(h);
                let v = y - a - b * x;
                if !v.is_finite() || n >= scratch.len() {
                    run = 0;
                    continue;
                }
                scratch[n] = v;
                n += 1;
                lo = lo.min(v);
                hi = hi.max(v);
                let next = prev_s.is_some_and(|p| h.wall_s.wrapping_sub(p) == 1);
                run = match (v.abs() > EVENT_NS, next) {
                    (false, _) => 0,
                    (true, true) => run.saturating_add(1),
                    (true, false) => 1,
                };
                longest = longest.max(run);
                prev_s = Some(h.wall_s);
            }
        }
        start = end;
    }
    let v = &mut scratch[..n];
    let Some(m) = median(v) else {
        return HourFigures::NONE;
    };
    for x in v.iter_mut() {
        *x = (*x - m).abs();
    }
    let mad = median(v).unwrap_or(f64::NAN);
    HourFigures {
        mad: 1.4826 * mad,
        pp: hi - lo,
        lo,
        hi,
        run: longest,
    }
}
