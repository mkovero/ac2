//! A straight line through the last accepted seconds of one clock against another, and each new
//! second's residual against it.

/// Accepted seconds the line is fitted through. Sixteen one-second means pin a line's level to
/// a quarter of one second's scatter at the next second, and span so little that the drift of
/// one crystal against another (a rate that changes over minutes) is a straight line across
/// them.
pub const TRAILING_S: usize = 16;

/// A least-squares line through the last [`TRAILING_S`] accepted seconds of one clock against
/// another: `x`, a second's mean time on the clock that counts (an audio stream's frame count as
/// time, say), and `y`, the mean time on the other at those moments (its capture stamps), both
/// in nanoseconds as `i64` on any origin of each clock's own.
///
/// Integer nanoseconds lose nothing: a stamp on the Unix epoch is 1.7·10¹⁸ ns, where an `f64`
/// resolves 256 ns, and an `f64` of seconds since boot resolves ~0.1 ns only for the first
/// days. The line works on differences from its newest accepted second, taken in `i64` before
/// they become `f64`, so the sums hold seconds' worth of nanoseconds whatever the origin.
///
/// The caller decides which seconds the line goes on: [`TrailingLine::residual`] reads a
/// second against it, [`TrailingLine::accept`] adds one. A second left out keeps the line the
/// one from before it, so a move of either clock reads its full size against the old line for
/// as long as it lasts. Fixed size: nothing allocates.
#[derive(Debug, Clone)]
pub struct TrailingLine {
    pts: [(i64, i64); TRAILING_S],
    /// Slot of the next accepted second.
    head: usize,
    len: usize,
}

impl Default for TrailingLine {
    fn default() -> Self {
        Self::new()
    }
}

impl TrailingLine {
    pub fn new() -> Self {
        Self {
            pts: [(0, 0); TRAILING_S],
            head: 0,
            len: 0,
        }
    }

    /// Forget every second: after a break, or a hole the line should not be carried across.
    pub fn reset(&mut self) {
        self.len = 0;
        self.head = 0;
    }

    /// Accepted seconds held, up to [`TRAILING_S`].
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no second is held.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether [`TRAILING_S`] accepted seconds are held: residuals are read from then on.
    pub fn full(&self) -> bool {
        self.len == TRAILING_S
    }

    /// Adds a second, dropping the oldest once [`TRAILING_S`] are held.
    pub fn accept(&mut self, x_ns: i64, y_ns: i64) {
        self.pts[self.head] = (x_ns, y_ns);
        self.head = (self.head + 1) % TRAILING_S;
        self.len = (self.len + 1).min(TRAILING_S);
    }

    /// The newest accepted second.
    pub fn newest(&self) -> Option<(i64, i64)> {
        (self.len > 0).then(|| self.pts[(self.head + TRAILING_S - 1) % TRAILING_S])
    }

    /// `y_ns` less the line's value at `x_ns`, s; `None` until [`TRAILING_S`] seconds are held.
    pub fn residual(&self, x_ns: i64, y_ns: i64) -> Option<f64> {
        if !self.full() {
            return None;
        }
        self.off(x_ns, y_ns)
    }

    /// `y_ns` less the line through what is held (at least one second), s; a single second is
    /// a level, two or more a line.
    pub fn off(&self, x_ns: i64, y_ns: i64) -> Option<f64> {
        let (x0, y0) = self.newest()?;
        let n = self.len as f64;
        let rel = |(x, y): (i64, i64)| (x.wrapping_sub(x0) as f64, y.wrapping_sub(y0) as f64);
        let held = || self.pts.iter().take(self.len).copied().map(rel);
        let (sx, sy) = held().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
        let (mx, my) = (sx / n, sy / n);
        let (sxx, sxy) = held().fold((0.0, 0.0), |(a, b), (x, y)| {
            (a + (x - mx) * (x - mx), b + (x - mx) * (y - my))
        });
        let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
        let (x, y) = rel((x_ns, y_ns));
        Some((y - (my + slope * (x - mx))) * 1e-9)
    }

    /// `y_ns` less the mean of what is held (at least one second), s: a level, for seconds too
    /// few for their slope to be extrapolated with less error than the drift it would take out.
    pub fn level_off(&self, y_ns: i64) -> Option<f64> {
        let (_, y0) = self.newest()?;
        let held = self.pts.iter().take(self.len);
        let mean = held.map(|p| p.1.wrapping_sub(y0) as f64).sum::<f64>() / self.len as f64;
        Some((y_ns.wrapping_sub(y0) as f64 - mean) * 1e-9)
    }
}

#[cfg(test)]
#[path = "trailing_tests.rs"]
mod tests;
