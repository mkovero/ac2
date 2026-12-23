//! Times read from a gain-reduction curve: first crossings and last excursions. A curve is NaN
//! where the input is silent, and nothing is timed across that.

use crate::dynamics::Time;

/// The gain-reduction curve over a burst, reduced to what the attack and settle times need
/// once the level's settled GR is known: its first value, the running maximum's records
/// (first crossings upward), and the running maximum and minimum from the end (the last
/// excursion outside a band). Records are rare once the curve settles, so a long burst
/// costs little.
#[derive(Debug, Clone, Default)]
pub(super) struct GrTrace {
    /// Absolute sample of the first searched point.
    a: u64,
    /// Samples searched.
    n: u64,
    first: f32,
    /// `(offset, value before, value)` where the running maximum grows.
    rise: Vec<(u64, f32, f32)>,
    /// `(offset, value, value after)` where the maximum from the end grows.
    hi: Vec<(u64, f32, f32)>,
    /// The same for the minimum from the end.
    lo: Vec<(u64, f32, f32)>,
    /// The input fell silent on the way: nothing is known of what the gain did after.
    broken: bool,
}

impl GrTrace {
    pub(super) fn new(gr: &[f32], a: u64) -> Self {
        let mut t = Self {
            a,
            n: gr.len() as u64,
            broken: gr.iter().any(|g| g.is_nan()),
            ..Self::default()
        };
        let Some(&first) = gr.first() else {
            return t;
        };
        t.first = first;
        let mut best = first;
        for j in 1..gr.len() {
            if gr[j - 1].is_nan() || gr[j].is_nan() {
                break;
            }
            if gr[j] > best {
                best = gr[j];
                t.rise.push((j as u64, gr[j - 1], gr[j]));
            }
        }
        if t.broken {
            return t;
        }
        let last = gr.len() - 1;
        let (mut mx, mut mn) = (gr[last], gr[last]);
        t.hi.push((last as u64, gr[last], gr[last]));
        t.lo.push((last as u64, gr[last], gr[last]));
        for j in (0..last).rev() {
            if gr[j] > mx {
                mx = gr[j];
                t.hi.push((j as u64, gr[j], gr[j + 1]));
            }
            if gr[j] < mn {
                mn = gr[j];
                t.lo.push((j as u64, gr[j], gr[j + 1]));
            }
        }
        t
    }

    /// First time from `from` the curve reaches `x`.
    pub(super) fn first_at_least(&self, x: f64, from: u64, fs: f64) -> Time {
        if self.n == 0 {
            return Time::CantTell;
        }
        if f64::from(self.first) >= x {
            return Time::WithinPeriod;
        }
        match self.rise.iter().find(|r| f64::from(r.2) >= x) {
            None => Time::CantTell,
            Some(&(j, before, at)) => {
                let frac = crossing(f64::from(before), f64::from(at), x);
                Time::Seconds(((self.a + j - 1) as f64 + frac - from as f64) / fs)
            }
        }
    }

    /// First time from `from` after which the curve stays within `band` of `centre`.
    pub(super) fn settles(&self, centre: f64, band: f64, from: u64, fs: f64) -> Time {
        if self.n == 0 || self.broken {
            return Time::CantTell;
        }
        let (top, bottom) = (centre + band, centre - band);
        let above = self.hi.iter().find(|r| f64::from(r.1) > top);
        let below = self.lo.iter().find(|r| f64::from(r.1) < bottom);
        let last = match (above, below) {
            (None, None) => return Time::WithinPeriod,
            (Some(a), None) => (a, top),
            (None, Some(b)) => (b, bottom),
            (Some(a), Some(b)) => {
                if a.0 >= b.0 {
                    (a, top)
                } else {
                    (b, bottom)
                }
            }
        };
        let (&(j, at, after), edge) = last;
        if j + 1 >= self.n {
            return Time::CantTell;
        }
        let frac = crossing(f64::from(at), f64::from(after), edge);
        Time::Seconds(((self.a + j) as f64 + frac - from as f64) / fs)
    }
}

/// Where between two samples a line through them crosses `x` (0 … 1).
fn crossing(a: f64, b: f64, x: f64) -> f64 {
    if (b - a).abs() < f64::MIN_POSITIVE {
        0.0
    } else {
        ((x - a) / (b - a)).clamp(0.0, 1.0)
    }
}

/// First time the curve falls to `x`, from `origin`.
pub(super) fn first_at_most(gr: &[f32], x: f64, a: u64, origin: u64, fs: f64) -> Time {
    let Some(&first) = gr.first() else {
        return Time::CantTell;
    };
    if f64::from(first) <= x {
        return Time::WithinPeriod;
    }
    // Where the input falls silent before that, nothing is known of when it did.
    match gr.iter().position(|&v| v.is_nan() || f64::from(v) <= x) {
        None => Time::CantTell,
        Some(j) if gr[j].is_nan() => Time::CantTell,
        Some(j) => {
            let frac = crossing(f64::from(gr[j - 1]), f64::from(gr[j]), x);
            Time::Seconds(((a + j as u64 - 1) as f64 + frac - origin as f64) / fs)
        }
    }
}

/// First time after which the curve stays under `x`, from `origin`.
pub(super) fn last_at_least(gr: &[f32], x: f64, a: u64, origin: u64, fs: f64) -> Time {
    if gr.is_empty() || gr.iter().any(|g| g.is_nan()) {
        return Time::CantTell;
    }
    match gr.iter().rposition(|&v| f64::from(v) >= x) {
        None => Time::WithinPeriod,
        Some(j) if j + 1 >= gr.len() => Time::CantTell,
        Some(j) => {
            let frac = crossing(f64::from(gr[j]), f64::from(gr[j + 1]), x);
            Time::Seconds(((a + j as u64) as f64 + frac - origin as f64) / fs)
        }
    }
}
