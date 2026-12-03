//! One-minute lines through this rig's one-second block stamp means, as a relation's 60 s
//! stamp map line would see them: as they came, and with D less L(D) taken out, L(D) as it
//! stood when the minute began and held through it. A line fitted to the means takes up a
//! line taken out of them exactly, so the residuals are those of the means less D; what
//! L(D) sets is the rate each minute's line reads, the means' less D plus L(D)'s rate then.
//! The rates' spread over the hour is where the long line shows.

use super::detect::Line;
use super::hour::SecondMean;

/// A minute's line is fitted on at least this many of its seconds.
const MIN_SECONDS: usize = 40;
const MINUTE_NS: u64 = 60_000_000_000;
/// A normal sd from a median absolute value.
const MAD_SD: f64 = 1.4826;
/// Minutes an hour holds at most, with room for a sampler running a little fast.
const MINUTES: usize = 64;

/// One minute's line: the robust sd of its residuals and their largest, ns, and its rate,
/// ppm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Minute {
    pub(crate) sd_ns: f64,
    pub(crate) worst_ns: f64,
    pub(crate) rate_ppm: f64,
}

/// The hour's minutes: the median of their sds, the worst residual, and the robust spread
/// of their rates, ppm; and how many minutes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MinuteFigures {
    pub(crate) sd_ns: f64,
    pub(crate) worst_ns: f64,
    pub(crate) rate_spread_ppm: f64,
    pub(crate) minutes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Minutes {
    pub(crate) raw: Option<MinuteFigures>,
    pub(crate) less_d: Option<MinuteFigures>,
}

/// A gathered second: raw time, the stamp mean, and D less L(D) at it, ns.
type Second = (u64, f64, Option<f64>);

/// The minute being gathered and the hour's minutes, in storage taken once.
#[derive(Debug)]
pub(crate) struct Gather {
    seconds: Vec<Second>,
    from: Option<u64>,
    /// L(D) as the minute began, held through it.
    long: Option<Line>,
    /// The newest second's place on the stamp clock, ns.
    last_stamp: Option<u64>,
    raw: Vec<Minute>,
    less: Vec<Minute>,
    scratch: Vec<f64>,
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

impl Gather {
    pub(crate) fn new() -> Self {
        Self {
            seconds: Vec::with_capacity(2 * 60),
            from: None,
            long: None,
            last_stamp: None,
            raw: Vec::with_capacity(MINUTES),
            less: Vec::with_capacity(MINUTES),
            scratch: Vec::with_capacity(2 * 60),
        }
    }

    /// A second's stamp mean at raw time `at` (`None`: not placed on raw time yet); `long`
    /// gives L(D) as it stands when a minute begins. A second a minute or more after the
    /// minute's first closes it and starts the next. A second no later on the stamp clock
    /// than the one before (the same second again after a stall) is not a second more.
    pub(crate) fn push(
        &mut self,
        at: Option<u64>,
        m: SecondMean,
        long: impl FnOnce() -> Option<Line>,
    ) {
        let Some(at) = at else { return };
        if self.last_stamp.is_some_and(|s| m.stamp_ns <= s) {
            return;
        }
        self.last_stamp = Some(m.stamp_ns);
        if self
            .from
            .is_some_and(|from| at.saturating_sub(from) >= MINUTE_NS)
        {
            self.close();
        }
        if self.from.is_none() {
            self.from = Some(at);
            self.long = long();
        }
        let less = m.d_ns.zip(self.long).map(|(d, l)| d - l.at(at));
        self.seconds.push((at, m.y_ns, less));
    }

    /// The minute gathered so far: its lines, if it holds enough seconds.
    fn close(&mut self) {
        if self.seconds.len() >= MIN_SECONDS {
            let pts = |f: fn(&Second) -> Option<f64>| {
                self.seconds
                    .iter()
                    .filter_map(move |p| f(p).map(|y| (p.0, y)))
            };
            if let Some(m) = minute(pts(|p| Some(p.1)), &mut self.scratch)
                && self.raw.len() < MINUTES
            {
                self.raw.push(m);
            }
            if self.seconds.iter().all(|p| p.2.is_some())
                && let Some(m) = minute(pts(|p| p.2.map(|l| p.1 - l)), &mut self.scratch)
                && self.less.len() < MINUTES
            {
                self.less.push(m);
            }
        }
        self.seconds.clear();
        self.from = None;
    }

    /// The hour's figures; the next hour starts empty.
    pub(crate) fn take(&mut self) -> Minutes {
        let scratch = &mut self.scratch;
        let mut figs = |v: &mut Vec<Minute>| {
            let n = v.len();
            let out = (n > 0).then(|| {
                scratch.clear();
                scratch.extend(v.iter().map(|m| m.sd_ns));
                let sd_ns = median(scratch);
                scratch.clear();
                scratch.extend(v.iter().map(|m| m.rate_ppm));
                let mid = median(scratch);
                scratch.iter_mut().for_each(|r| *r = (*r - mid).abs());
                MinuteFigures {
                    sd_ns,
                    worst_ns: v.iter().map(|m| m.worst_ns).fold(0.0, f64::max),
                    rate_spread_ppm: MAD_SD * median(scratch),
                    minutes: n,
                }
            });
            v.clear();
            out
        };
        Minutes {
            raw: figs(&mut self.raw),
            less_d: figs(&mut self.less),
        }
    }
}

/// The line through `pts` (raw time, ns; value, ns): its residuals' robust sd and largest,
/// and its rate.
fn minute(pts: impl Iterator<Item = (u64, f64)> + Clone, scratch: &mut Vec<f64>) -> Option<Minute> {
    let t0 = pts.clone().next()?.0;
    // Raw time of a second placed by the newest offset can fall before the minute's first.
    let xy = pts.map(move |(t, y)| (t.wrapping_sub(t0) as i64 as f64 * 1e-9, y));
    let n = xy.clone().count() as f64;
    let (mx, my) = xy
        .clone()
        .fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
    let (sxx, sxy) = xy.clone().fold((0.0, 0.0), |a, p| {
        (a.0 + (p.0 - mx) * (p.0 - mx), a.1 + (p.0 - mx) * (p.1 - my))
    });
    if sxx <= 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    scratch.clear();
    scratch.extend(xy.map(|p| (p.1 - my - slope * (p.0 - mx)).abs()));
    let worst_ns = scratch.iter().copied().fold(0.0, f64::max);
    Some(Minute {
        sd_ns: MAD_SD * median(scratch),
        worst_ns,
        // ns per s is ppm × 1000.
        rate_ppm: slope * 1e-3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    /// Stamps carrying a time base that wanders in rate minute by minute, and D carrying
    /// the same: the minute lines' rates spread as they came, and not with D less L(D)
    /// taken out; the residuals are the stamps' own either way.
    #[test]
    fn the_time_bases_rate_wander_leaves_the_minutes_with_d_taken_out() {
        let mut g = Gather::new();
        let long = super::super::detect::fit([(0, 0.0), (600 * S, 5_040_000.0)].into_iter());
        let mut d = 0.0;
        for k in 0..3_601u64 {
            // 8.4 ppm and ±0.3 ppm a minute on top, alternating.
            d += 8_400.0 + if (k / 60) % 2 == 0 { 300.0 } else { -300.0 };
            let white = 2_000.0 * (((k * 7_919) % 13) as f64 / 6.0 - 1.0);
            let m = SecondMean {
                stamp_ns: k * S,
                y_ns: d + white,
                d_ns: Some(d),
            };
            g.push(Some(k * S), m, || long);
        }
        let m = g.take();
        let (raw, less) = (m.raw.expect("minutes"), m.less_d.expect("minutes"));
        assert_eq!((raw.minutes, less.minutes), (60, 60));
        assert!(raw.rate_spread_ppm > 0.25, "{raw:?}");
        assert!(less.rate_spread_ppm < 0.05, "{less:?}");
        assert!(less.worst_ns <= 2_500.0, "{less:?}");
        assert_eq!(g.take(), Minutes::default());
    }

    /// The same second again after a stall, and one placed before the minute's first: the
    /// first is not counted, the second neither wraps nor stops the minute.
    #[test]
    fn a_repeated_or_earlier_second_neither_counts_nor_wraps() {
        let mut g = Gather::new();
        let mean = |k: u64| SecondMean {
            stamp_ns: k * S,
            y_ns: 1_000.0 * ((k * 7_919) % 13) as f64,
            d_ns: Some(0.0),
        };
        g.push(Some(10 * S), mean(10), || None);
        g.push(Some(10 * S - 500_000_000), mean(11), || None);
        for k in 11..=70u64 {
            g.push(Some(k * S), mean(k), || None);
            g.push(Some(k * S), mean(k), || None);
        }
        let m = g.take();
        let raw = m.raw.expect("a minute");
        assert_eq!(raw.minutes, 1);
        assert!(raw.worst_ns < 13_000.0, "{raw:?}");
        assert_eq!(m.less_d, None);
    }
}
