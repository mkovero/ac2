//! This rig's block stamps with D taken out: each stamp less D at its time, D read between
//! its reads linearly, both against their own lines over the same seconds.
//!
//! When the block stamps run with the steered clock, a move of the time base moves them by
//! as much: the time base ahead by x makes a stamp late by x, and D reads +x more at that
//! moment. Taking D out and the line of what is left leaves what a servo fed stamps on the
//! free-running clock would see; where that is flat through a ramp of the stamps and D
//! together, the move was the time base's and D accounts for it. D's own long line plays no
//! part here: any line taken out of the stamps is taken up again by their own. Nothing here
//! changes what any relation does: it is read for the trace and the hourly row only.

use super::{Entry, Line, Ring, STAMP_LINE_S};
use crate::time_base::{SecondMean, StampMiss};

/// A stamp's time may lie this far past D's first or newest read and still take that read.
const HOLD_NS: u64 = 150_000_000;
/// D is read between two reads no farther apart than this (a refused read or two).
const GAP_NS: u64 = 1_500_000_000;
/// A second's line is fitted only on this much of its [`STAMP_LINE_S`] at least.
pub(super) const LINE_SHARE: f64 = 0.75;

/// D at stamp-clock time `at`, ns, from reads `fine` in time order (stamp clock, ns; D as
/// read, ns); `None` where D was not read near it.
pub(super) fn d_at(fine: &[(u64, f64)], at: u64) -> Option<f64> {
    interpolate(fine, fine.partition_point(|p| p.0 <= at), at)
}

/// `to` less `from`, ns, signed: D's reads are placed on the stamp clock by an offset that
/// moves with the time base, so a move back can place a read before the one ahead of it.
fn ns(from: u64, to: u64) -> i64 {
    to.wrapping_sub(from) as i64
}

/// The reads either side of index `i` as a line: the earlier read and the slope between
/// them, ns per ns; `None` at an end, across a gap or out of order.
fn segment(fine: &[(u64, f64)], i: usize) -> Option<(u64, f64, f64)> {
    let (a, b) = (fine.get(i.checked_sub(1)?)?, fine.get(i)?);
    let span = ns(a.0, b.0);
    (span > 0 && span as u64 <= GAP_NS).then(|| (a.0, a.1, (b.1 - a.1) / span as f64))
}

/// D at `at` from the reads either side of index `i`, the first read after `at`.
fn interpolate(fine: &[(u64, f64)], i: usize, at: u64) -> Option<f64> {
    if let (Some(_), Some(a), Some(b)) =
        (segment(fine, i), fine.get(i.wrapping_sub(1)), fine.get(i))
    {
        return Some(a.1 + (b.1 - a.1) * (ns(a.0, at) as f64 / ns(a.0, b.0) as f64));
    }
    let near = |t: u64| ns(t, at).unsigned_abs() <= HOLD_NS;
    match (i.checked_sub(1).map(|j| fine[j]), fine.get(i)) {
        (Some(a), _) if near(a.0) => Some(a.1),
        (_, Some(b)) if near(b.0) => Some(b.1),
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
    /// D at block `e`'s capture stamp.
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
    /// before it, as they came and with D taken out, and the second's own mean; `None`
    /// without enough unbroken stamped seconds. Called once a second on the fan-out thread:
    /// one walk back from the newest block gathering sums, D read with a cursor walking
    /// back with it, nothing stored.
    pub(super) fn second_miss(&self) -> Option<StampMiss> {
        let cap = self.entries.len();
        if self.len == 0 {
            return None;
        }
        let newest = self.entries[(self.head + cap - 1) % cap];
        if newest.capture_ns == 0 {
            return None;
        }
        let rate = self.rate;
        let second = newest.start.saturating_sub(rate as u64);
        let from = newest
            .start
            .saturating_sub(((STAMP_LINE_S + 1.0) * rate) as u64);
        let per_sample = 1e9 / rate;
        let fine = &self.d.fine[..];
        let mut j = fine.len();
        let mut seg = None;
        let g0 = d_at(fine, newest.capture_ns);
        let (mut before, mut now) = (Sums::default(), Sums::default());
        let mut all_d = g0.is_some();
        let mut oldest = newest;
        let mut i = self.head;
        for _ in 0..self.len {
            i = if i == 0 { cap - 1 } else { i - 1 };
            let e = &self.entries[i];
            if e.start < from {
                break;
            }
            if e.capture_ns == 0 {
                continue;
            }
            oldest = *e;
            // Index and stamp from the newest block's, the stamp less its nominal time so
            // the sums stay of the size of the stamps' wander.
            // Differences of tens of seconds: i64 holds them (and converts in hardware).
            let x = e.start.wrapping_sub(newest.start) as i64 as f64;
            let y = e.capture_ns.wrapping_sub(newest.capture_ns) as i64 as f64 - x * per_sample;
            if j > 0 && fine[j - 1].0 > e.capture_ns {
                while j > 0 && fine[j - 1].0 > e.capture_ns {
                    j -= 1;
                }
                seg = segment(fine, j);
            }
            let at = e.capture_ns;
            let d = match seg {
                Some((t, d, k)) => Some(d + ns(t, at) as f64 * k),
                None => interpolate(fine, j, at),
            };
            let g = match (d, g0) {
                (Some(g), Some(g0)) => g - g0,
                _ => {
                    all_d = false;
                    0.0
                }
            };
            if e.start >= second {
                &mut now
            } else {
                &mut before
            }
            .add(x, y, y - g);
        }
        // A break can move the stamps against the sample count: no line across one.
        if oldest.breaks != newest.breaks
            || (second.saturating_sub(oldest.start) as f64) < LINE_SHARE * STAMP_LINE_S * rate
        {
            return None;
        }
        let raw_ns = before.miss(&now, |s| (s.y, s.xy))?;
        let less_d_ns = all_d.then(|| before.miss(&now, |s| (s.z, s.xz))).flatten();
        let n = now.n;
        let stamp_ns = u64::try_from(
            i128::from(newest.capture_ns) + ((now.y + now.x * per_sample) / n).round() as i128,
        )
        .ok();
        let base = newest.capture_ns as f64 - newest.start as f64 * per_sample;
        let mean = stamp_ns.map(|stamp_ns| SecondMean {
            stamp_ns,
            y_ns: base + now.y / n,
            d_ns: d_at(fine, stamp_ns),
        });
        Some(StampMiss {
            raw_ns,
            less_d_ns,
            mean,
        })
    }
}

/// Running sums over blocks: index `x`, stamp `y` and stamp less D `z`.
#[derive(Debug, Default)]
struct Sums {
    n: f64,
    x: f64,
    y: f64,
    z: f64,
    xx: f64,
    xy: f64,
    xz: f64,
}

impl Sums {
    fn add(&mut self, x: f64, y: f64, z: f64) {
        self.n += 1.0;
        self.x += x;
        self.y += y;
        self.z += z;
        self.xx += x * x;
        self.xy += x * y;
        self.xz += x * z;
    }

    /// The mean over `now` less the least-squares line over `self`, of the value whose sum
    /// and sum with x `pick` names.
    fn miss(&self, now: &Sums, pick: impl Fn(&Sums) -> (f64, f64)) -> Option<f64> {
        if self.n < 2.0 || now.n < 1.0 {
            return None;
        }
        let (sy, sxy) = pick(self);
        let (mx, my) = (self.x / self.n, sy / self.n);
        let sxx = self.xx - self.n * mx * mx;
        if sxx <= 0.0 {
            return None;
        }
        let slope = (sxy - self.n * mx * my) / sxx;
        let (ny, _) = pick(now);
        Some(ny / now.n - my - slope * (now.x / now.n - mx))
    }
}
