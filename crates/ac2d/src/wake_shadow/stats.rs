//! The small statistics behind the rows, in fixed storage.

use super::{HourSec, MINUTE_S, PIECE_S, Sec};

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

/// Robust spread (1.48 · median absolute deviation) and peak-to-peak of one series over
/// the hour, after a straight line through each piece of it is taken out. A piece is one
/// frozen line's part of one 10-minute wall span: parts on different lines have different
/// origins, and across 10 minutes a crystal's change of rate leaves under a µs of
/// curvature, where across an hour it can leave tens.
pub(super) fn hour_spread(
    hour: &[HourSec],
    scratch: &mut [f64],
    of: impl Fn(&HourSec) -> (f64, f64),
) -> (f64, f64) {
    let piece = |h: &HourSec| (h.line, h.wall_s / PIECE_S);
    let mut n = 0;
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
                if v.is_finite() && n < scratch.len() {
                    scratch[n] = v;
                    n += 1;
                }
            }
        }
        start = end;
    }
    let v = &mut scratch[..n];
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let Some(m) = median(v) else {
        return (f64::NAN, f64::NAN);
    };
    for x in v.iter_mut() {
        *x = (*x - m).abs();
    }
    let mad = median(v).unwrap_or(f64::NAN);
    (1.4826 * mad, hi - lo)
}
