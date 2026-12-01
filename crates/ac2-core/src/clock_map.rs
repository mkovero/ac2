//! A host's stamp clock mapped onto its system clock: a line fitted over the last stretch
//! of paired reads. A block stamped on the stamp clock (a backend's raw crystal) is put on
//! system time through it, the one clock two hosts disciplined from one source share.
//!
//! A map that is a minute old would not do: a stamp clock runs ppm off its host's
//! disciplined clock (+8 ppm is 0.5 ms a minute), so the line is refitted as pairs arrive
//! and carries its own slope.

use std::collections::VecDeque;

/// System time as a line in stamp-clock time: `system = system_ns + (stamp − epoch) · (1 +
/// ppm·10⁻⁶)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StampLine {
    /// The stamp the line is anchored at, ns.
    pub epoch_stamp_ns: u64,
    /// System time at `epoch_stamp_ns`, ns since the Unix epoch.
    pub system_ns: u64,
    /// The system clock's rate against the stamp clock, ppm (positive: system time runs
    /// fast against the stamps).
    pub ppm: f64,
}

impl StampLine {
    /// System time of `stamp_ns`, ns since the Unix epoch.
    pub fn system_of(&self, stamp_ns: u64) -> f64 {
        let dx = stamp_ns as f64 - self.epoch_stamp_ns as f64;
        self.system_ns as f64 + dx * (1.0 + self.ppm * 1e-6)
    }

    /// Stamp-clock time of `system_ns` (ns since the Unix epoch), ns.
    pub fn stamp_of(&self, system_ns: f64) -> f64 {
        let dy = system_ns - self.system_ns as f64;
        self.epoch_stamp_ns as f64 + dy / (1.0 + self.ppm * 1e-6)
    }
}

/// The last `window` of pairs, a pair kept per `step`, fitted on demand.
#[derive(Clone, Debug)]
pub struct MapWindow {
    window_ns: u64,
    step_ns: u64,
    min_span_ns: u64,
    points: VecDeque<(u64, u64)>,
}

impl MapWindow {
    /// Pairs over `window_s` seconds of stamps, one kept per `step_s`; a line is given once
    /// the pairs span `min_span_s`.
    pub fn new(window_s: f64, step_s: f64, min_span_s: f64) -> Self {
        let ns = |s: f64| (s * 1e9).max(1.0) as u64;
        Self {
            window_ns: ns(window_s),
            step_ns: ns(step_s),
            min_span_ns: ns(min_span_s),
            points: VecDeque::new(),
        }
    }

    /// The stamp clock read `stamp_ns` while the system clock read `system_ns`; whether the
    /// pair was kept (only then can the line move).
    pub fn push(&mut self, stamp_ns: u64, system_ns: u64) -> bool {
        match self.points.back() {
            // Another stream's stamps (the clock went back): nothing before belongs to it.
            Some(&(last, _)) if stamp_ns < last => self.points.clear(),
            Some(&(last, _)) if stamp_ns - last < self.step_ns => return false,
            _ => {}
        }
        self.points.push_back((stamp_ns, system_ns));
        while self
            .points
            .front()
            .is_some_and(|&(s, _)| stamp_ns - s > self.window_ns)
        {
            self.points.pop_front();
        }
        true
    }

    /// Forgets every pair.
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// The fitted line, anchored at the newest pair; `None` until the pairs span the least
    /// span asked for.
    pub fn line(&self) -> Option<StampLine> {
        let (&(s0, y0), &(s1, _)) = (self.points.front()?, self.points.back()?);
        if s1 - s0 < self.min_span_ns || self.points.len() < 3 {
            return None;
        }
        let n = self.points.len() as f64;
        let xy: Vec<(f64, f64)> = self
            .points
            .iter()
            .map(|&(s, y)| ((s - s0) as f64, y as f64 - y0 as f64))
            .collect();
        let mx = xy.iter().map(|p| p.0).sum::<f64>() / n;
        let my = xy.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = xy.iter().map(|p| (p.0 - mx) * (p.0 - mx)).sum();
        let sxy: f64 = xy.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        if sxx <= 0.0 {
            return None;
        }
        let slope = sxy / sxx;
        let x1 = (s1 - s0) as f64;
        let y1 = my + slope * (x1 - mx);
        Some(StampLine {
            epoch_stamp_ns: s1,
            system_ns: (y0 as f64 + y1).round().max(0.0) as u64,
            ppm: (slope - 1.0) * 1e6,
        })
    }

    /// The newest pair's distance from the least-squares line through the pairs before it,
    /// extrapolated to its stamp, s (positive: the system clock read later than that line
    /// says); `None` while the others are too few for a line, or [`Self::line`] gives none.
    ///
    /// A system read the scheduler delayed after its stamp read shows here as itself.
    pub fn residual_of_newest(&self) -> Option<f64> {
        let n = self.points.len();
        let (&(s0, y0), &(s1, y1)) = (self.points.front()?, self.points.back()?);
        if s1 - s0 < self.min_span_ns || n < 4 {
            return None;
        }
        let fit = Fit::of(self.points.iter().take(n - 1).copied(), s0, y0)?;
        let x1 = (s1 - s0) as f64;
        let y = (i128::from(y1) - i128::from(y0)) as f64;
        Some((y - fit.at(x1)) * 1e-9)
    }

    /// The newest pair's leverage on [`Self::line`] at its own stamp, `1/n + (x₁ − x̄)²/Sxx`:
    /// the line is the fit's value there, not the pair's, so a newest pair off the others'
    /// line by `r` ([`Self::residual_of_newest`]) moves the line there by this times `r`
    /// (about 4/n for evenly spaced pairs: 1/60 over a full minute of pairs every 250 ms).
    pub fn leverage_of_newest(&self) -> Option<f64> {
        let (&(s0, y0), &(s1, _)) = (self.points.front()?, self.points.back()?);
        if s1 - s0 < self.min_span_ns || self.points.len() < 3 {
            return None;
        }
        let fit = Fit::of(self.points.iter().copied(), s0, y0)?;
        let d = (s1 - s0) as f64 - fit.mx;
        Some(1.0 / fit.n + d * d / fit.sxx)
    }
}

impl MapWindow {
    /// The newest pair's stamp, ns: the line goes on its slope past it.
    pub fn newest_stamp(&self) -> Option<u64> {
        self.points.back().map(|p| p.0)
    }

    /// The sd of [`Self::line`]'s slope from the scatter of the pairs about it,
    /// `√(SSE/(n − 2)/Sxx)` (dimensionless: ns of system time per ns of stamps): how fast
    /// the line drifts from the pairs' own line, by their noise alone, once it goes on its
    /// slope.
    pub fn slope_sd(&self) -> Option<f64> {
        let (&(s0, y0), &(s1, _)) = (self.points.front()?, self.points.back()?);
        if s1 - s0 < self.min_span_ns || self.points.len() < 3 {
            return None;
        }
        let pts = self.points.iter().copied();
        let fit = Fit::of(pts.clone(), s0, y0)?;
        let sse: f64 = pts
            .map(|(s, y)| {
                let x = (i128::from(s) - i128::from(s0)) as f64;
                let r = (i128::from(y) - i128::from(y0)) as f64 - fit.at(x);
                r * r
            })
            .sum();
        Some((sse / (fit.n - 2.0) / fit.sxx).sqrt())
    }
}

/// A least-squares line through pairs, in ns from the first pair given, without storing
/// them.
struct Fit {
    n: f64,
    mx: f64,
    my: f64,
    sxx: f64,
    slope: f64,
}

impl Fit {
    fn of(points: impl Iterator<Item = (u64, u64)> + Clone, s0: u64, y0: u64) -> Option<Self> {
        let xy = |(s, y): (u64, u64)| {
            (
                (i128::from(s) - i128::from(s0)) as f64,
                (i128::from(y) - i128::from(y0)) as f64,
            )
        };
        let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for (x, y) in points.clone().map(xy) {
            n += 1.0;
            sx += x;
            sy += y;
        }
        if n < 2.0 {
            return None;
        }
        let (mx, my) = (sx / n, sy / n);
        let (mut sxx, mut sxy) = (0.0, 0.0);
        for (x, y) in points.map(xy) {
            sxx += (x - mx) * (x - mx);
            sxy += (x - mx) * (y - my);
        }
        (sxx > 0.0).then(|| Self {
            n,
            mx,
            my,
            sxx,
            slope: sxy / sxx,
        })
    }

    fn at(&self, x: f64) -> f64 {
        self.my + self.slope * (x - self.mx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_follows_a_stamp_clock_off_its_system_clock() {
        let mut w = MapWindow::new(60.0, 0.25, 2.0);
        let origin = 1_700_000_000_000_000_000u64;
        // System time runs 8.2 ppm fast against the stamps, with ±3 µs of read jitter.
        for i in 0..400u64 {
            let s = 5_000_000_000 + i * 250_000_000;
            let j = ((i * 7919) % 7) as f64 - 3.0;
            let y = origin as f64 + (s - 5_000_000_000) as f64 * (1.0 + 8.2e-6) + j * 1000.0;
            w.push(s, y as u64);
        }
        let l = w.line().expect("fitted");
        assert!((l.ppm - 8.2).abs() < 0.05, "{l:?}");
        let s = l.epoch_stamp_ns;
        let truth = origin as f64 + (s - 5_000_000_000) as f64 * (1.0 + 8.2e-6);
        assert!((l.system_of(s) - truth).abs() < 2_000.0, "{l:?}");
        // System time near 1.7·10¹⁸ ns is held in an f64 to 256 ns, far below a sample.
        let back = l.stamp_of(l.system_of(s + 123_456));
        assert!((back - (s + 123_456) as f64).abs() <= 512.0, "{back}");
    }

    /// A window over a minute of pairs every 250 ms on `y = x·(1 + 8.2 ppm)`, the newest
    /// pair off by `d_ns`.
    fn window_with_newest_off(d_ns: i64, jitter: impl Fn(u64) -> f64) -> MapWindow {
        let mut w = MapWindow::new(60.0, 0.25, 2.0);
        let origin = 1_700_000_000_000_000_000u64;
        for i in 0..240u64 {
            let s = 5_000_000_000 + i * 250_000_000;
            let off = if i == 239 { d_ns as f64 } else { 0.0 };
            // Formed in integers past the origin: an f64 near 1.7·10¹⁸ ns rounds to 256 ns.
            let dy = (s - 5_000_000_000) as f64 * (1.0 + 8.2e-6) + jitter(i) + off;
            w.push(s, origin.saturating_add_signed(dy.round() as i64));
        }
        w
    }

    #[test]
    fn the_newest_pair_reads_as_its_distance_from_the_others_line() {
        // On the line: 0 (to the ns the pairs are rounded to).
        let w = window_with_newest_off(0, |_| 0.0);
        assert!(w.residual_of_newest().expect("fitted").abs() < 2e-9);
        // Evenly spaced pairs: the newest's leverage is 1/n + 3(n − 1)/(n(n + 1)), about 4/n.
        let h = w.leverage_of_newest().expect("fitted");
        let n = 240.0;
        assert!(
            (h - (1.0 / n + 3.0 * (n - 1.0) / (n * (n + 1.0)))).abs() < 1e-9,
            "{h}"
        );
        // Read 300 µs late: the residual is the 300 µs, and the line at the newest stamp
        // moves by the leverage times it, not by the 300 µs.
        let off = window_with_newest_off(300_000, |_| 0.0);
        let r = off.residual_of_newest().expect("fitted");
        assert!((r - 300e-6).abs() < 2e-9, "{r}");
        let (a, b) = (w.line().expect("fitted"), off.line().expect("fitted"));
        let moved = (b.system_ns as f64 - a.system_ns as f64) * 1e-9;
        // The line's own anchor is formed in an f64 of system time: good to 256 ns.
        assert!((moved - h * r).abs() < 300e-9, "{moved} against {}", h * r);
        assert!(moved < 6e-6, "{moved}");
        // The slope's sd from pairs on a line (rounded to the ns) is next to nothing; from 2 µs
        // sd of jitter over a minute, 2 µs / √Sxx (Sxx = n·L²/12): 7.5·10⁻⁹, 0.0075 ppm.
        assert!(w.slope_sd().expect("fitted") < 1e-11);
        assert_eq!(w.newest_stamp(), Some(5_000_000_000 + 239 * 250_000_000));
        // ±3 µs of uniform read jitter (sd √3 µs): the residual of a pair on the line is that
        // jitter, the others' line good to a fraction of it.
        let jit = |i: u64| ((i * 7919) % 7) as f64 * 1000.0 - 3000.0;
        let noisy = window_with_newest_off(300_000, jit);
        let r = noisy.residual_of_newest().expect("fitted") - jit(239) * 1e-9;
        assert!((r - 300e-6).abs() < 1e-6, "{r}");
        let jittered = window_with_newest_off(0, jit);
        let sd = jittered.slope_sd().expect("fitted");
        let want = 2e-6 / (240.0f64 * 60.0 * 60.0 / 12.0).sqrt();
        assert!(sd > want / 3.0 && sd < want * 3.0, "{sd} against {want}");
    }

    #[test]
    fn no_line_before_the_least_span_and_a_clock_going_back_starts_anew() {
        let mut w = MapWindow::new(60.0, 0.25, 2.0);
        for i in 0..5u64 {
            w.push(i * 250_000_000, 10 + i * 250_000_000);
        }
        assert!(w.line().is_none());
        for i in 5..20u64 {
            w.push(i * 250_000_000, 10 + i * 250_000_000);
        }
        assert!(w.line().is_some());
        w.push(1, 1);
        assert!(w.line().is_none());
    }
}
