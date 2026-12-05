//! The shadow's journal rows and the small statistics behind them, in fixed storage.

use std::fmt::{self, Write as _};

use super::{Frozen, HourSec, Line, MINUTE_S, Sec};

/// What the shadow fitter is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Fit {
    #[default]
    Gathering,
    Opening,
    Settled,
    Gliding,
}

impl Fit {
    fn name(self) -> &'static str {
        match self {
            Self::Gathering => "Gathering",
            Self::Opening => "Opening",
            Self::Settled => "Settled",
            Self::Gliding => "Gliding",
        }
    }
}

/// ns shown as µs with one decimal; `-` where there is no value.
#[derive(Debug, Clone, Copy)]
pub(super) struct Us(pub(super) f64);

impl fmt::Display for Us {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_finite() {
            write!(f, "{:.1}", self.0 / 1e3)
        } else {
            f.write_str("-")
        }
    }
}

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
    if sxx <= 0.0 {
        return None;
    }
    let b = sxy / sxx;
    Some((my - b * mx, b))
}

/// Least, median and largest of the finite values `of` the seconds.
fn spread(secs: &[Sec], of: impl Fn(&Sec) -> f64) -> (f64, f64, f64) {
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

fn tri(out: &mut String, name: &str, (lo, m, hi): (f64, f64, f64)) {
    let _ = write!(out, " {name} {}/{}/{}", Us(lo), Us(m), Us(hi));
}

/// What a minute row reads.
pub(super) struct MinuteIn<'a> {
    pub(super) secs: &'a [Sec],
    pub(super) line: &'a Line,
    pub(super) frozen: &'a Frozen,
    pub(super) nom_ns: f64,
    pub(super) blocks: u64,
    pub(super) breaks: u32,
}

/// The minute row; `m.secs` is not empty.
pub(super) fn minute(out: &mut String, m: &MinuteIn<'_>) {
    let f = m.frozen;
    let (first, last) = (m.secs[0], m.secs[m.secs.len() - 1]);
    let epoch_ns = m.line.ns as f64 + f.a + f.frame0.saturating_sub(m.line.frame) as f64 * m.nom_ns;
    let _ = write!(
        out,
        "wake shadow, minute: frame {} line {} (epoch frame {} host {:.0} ns, {:+.3} ppm); \
         µs min/med/max:",
        first.frame,
        m.line.id,
        f.frame0,
        epoch_ns,
        f.b / m.nom_ns * 1e6,
    );
    tri(out, "floor", spread(m.secs, |s| s.floor_r(f)));
    tri(out, "wake", spread(m.secs, |s| s.wake_r(f)));
    tri(out, "stamp", spread(m.secs, |s| s.stamp_r(f)));
    tri(out, "srv-cb", spread(m.secs, |s| s.srv_cb));
    let (lag_lo, _, lag_hi) = spread(m.secs, |s| s.lag);
    let (_, _, unc_hi) = spread(m.secs, |s| s.unc);
    let settled = m.secs.iter().filter(|s| s.mode == Fit::Settled).count();
    let slope = fit(m
        .secs
        .iter()
        .map(|s| ((s.frame - first.frame) as f64 + s.floor_x, s.floor_r(f))))
    .map_or(f64::NAN, |(_, b)| b / m.nom_ns * 1e6);
    let _ = write!(
        out,
        "; fit start {} end {} lag {}/{} unc max {}; {} (settled {settled}/{} s); floor slope \
         {slope:+.3} ppm; blocks {} breaks {}",
        Us(first.fit_r(f)),
        Us(last.fit_r(f)),
        Us(lag_lo),
        Us(lag_hi),
        Us(unc_hi),
        last.mode.name(),
        m.secs.len(),
        m.blocks,
        m.breaks,
    );
}

/// A second row, `offset` seconds from its event's trigger.
pub(super) fn second(out: &mut String, offset: i64, s: &Sec, f: &Frozen) {
    let _ = write!(
        out,
        "wake shadow, second: t{offset:+} frame {} floor {} wake {} stamp {} srv-cb {} fit {} \
         lag {} unc {} {} blocks {}",
        s.frame,
        Us(s.floor_r(f)),
        Us(s.wake_r(f)),
        Us(s.stamp_r(f)),
        Us(s.srv_cb),
        Us(s.fit_r(f)),
        Us(s.lag),
        Us(s.unc),
        s.mode.name(),
        s.blocks,
    );
}

/// Robust spread (1.48 · median absolute deviation) and peak-to-peak of one series over
/// the hour, after a straight line through each frozen line's part of it is taken out:
/// within a part a crystal's drift is all but straight, and parts on different lines have
/// different origins.
pub(super) fn hour_spread(
    hour: &[HourSec],
    scratch: &mut [f64],
    of: impl Fn(&HourSec) -> (f64, f64),
) -> (f64, f64) {
    let mut n = 0;
    let mut start = 0;
    while start < hour.len() {
        let id = hour[start].line;
        let end = hour[start..]
            .iter()
            .position(|h| h.line != id)
            .map_or(hour.len(), |k| start + k);
        let part = &hour[start..end];
        let x0 = part[0].frame;
        let point = |h: &HourSec| {
            let (dx, v) = of(h);
            ((h.frame - x0) as f64 + dx, v)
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

/// What an hourly row reads.
pub(super) struct HourIn {
    pub(super) seconds: usize,
    /// Floor, stamp, fitter line: (robust spread, peak-to-peak), ns.
    pub(super) spreads: [(f64, f64); 3],
    pub(super) events: u32,
    pub(super) shown: u32,
    pub(super) settled_share: f64,
    pub(super) cost_mean_ns: u64,
    pub(super) cost_max_ns: u64,
    pub(super) bytes: u64,
}

pub(super) fn hour(out: &mut String, h: &HourIn) {
    let _ = write!(
        out,
        "wake shadow, last hour: {} s; µs 1.48·MAD/peak-to-peak less a line per frozen \
         line:",
        h.seconds
    );
    for (name, (mad, pp)) in ["floor", "stamp", "fit"].iter().zip(h.spreads) {
        let _ = write!(out, " {name} {}/{}", Us(mad), Us(pp));
    }
    let _ = write!(
        out,
        "; events {} ({} shown); settled {:.0}%; cost per block mean {} ns max {} ns; journal \
         {} B",
        h.events,
        h.shown,
        100.0 * h.settled_share,
        h.cost_mean_ns,
        h.cost_max_ns,
        h.bytes,
    );
}
