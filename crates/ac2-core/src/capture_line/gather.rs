//! The opening: sub-bucket floors gathered before a line exists, and the least-squares line
//! through them.
//!
//! Before a line exists a wake is held as its residual against the nominal rate from the
//! first observation (the *base*): `y = wake − base_ns − (frame − base_frame) · nominal`.

use super::{MAX_OPEN_BUCKETS, OPEN_SUBS, robust_spread};

const SUBS: usize = MAX_OPEN_BUCKETS * OPEN_SUBS;
/// Offset marking an empty sub-bucket: a real one is under the bucket's frame count, which
/// is under `u32::MAX`.
const EMPTY: u32 = u32::MAX;

/// Least-late wake of each sub-bucket of the buckets gathered so far. Each is kept as a
/// 32-bit frame offset into its bucket and a 32-bit float residual relative to its
/// bucket's first one: within a bucket residuals differ by latency and by a device's tilt
/// against nominal (300 µs at most across a one-second bucket), where a float resolves
/// better than 0.1 ns, so the store costs 8 bytes a sub-bucket and stays exact to well
/// under the floor's scatter however long gathering slides on.
#[derive(Debug, Clone)]
pub(super) struct Gather {
    /// First frame of each gathered bucket.
    start: [u64; MAX_OPEN_BUCKETS],
    /// Residual of each bucket's first offered wake, the reference for its sub-buckets.
    refy: [f64; MAX_OPEN_BUCKETS],
    off: [u32; SUBS],
    dy: [f32; SUBS],
    /// Each gathered bucket's chosen sub-bucket, by the last fit.
    chosen: [u8; MAX_OPEN_BUCKETS],
    /// Buckets closed.
    len: usize,
}

/// The opening fit and what its floors' residuals show.
pub(super) struct Opening {
    pub fit: Fit,
    /// Robust bucket-to-bucket scatter of the chosen floors about the fit, ns.
    pub spread: f64,
    /// Largest minus smallest residual of the chosen floors, ns.
    pub moved: f64,
}

impl Gather {
    pub fn new() -> Self {
        Self {
            start: [0; MAX_OPEN_BUCKETS],
            refy: [0.0; MAX_OPEN_BUCKETS],
            off: [EMPTY; SUBS],
            dy: [0.0; SUBS],
            chosen: [0; MAX_OPEN_BUCKETS],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// The slot being filled. There is always one: a close that fills the last slot
    /// either opens the line or slides.
    fn slot(&self) -> usize {
        self.len.min(MAX_OPEN_BUCKETS - 1)
    }

    /// Starts the bucket beginning at frame `start`, whose first wake has residual `y`.
    pub fn begin(&mut self, start: u64, y: f64) {
        let s = self.slot();
        self.start[s] = start;
        self.refy[s] = y;
        self.off[s * OPEN_SUBS..(s + 1) * OPEN_SUBS].fill(EMPTY);
    }

    /// Offers a wake of residual `y` at offset `within` into the bucket being filled, in
    /// sub-bucket `sub`.
    pub fn offer(&mut self, sub: usize, within: u32, y: f64) {
        let s = self.slot();
        let i = s * OPEN_SUBS + sub.min(OPEN_SUBS - 1);
        let dy = (y - self.refy[s]) as f32;
        if self.off[i] == EMPTY || dy < self.dy[i] {
            self.off[i] = within;
            self.dy[i] = dy;
        }
    }

    /// The bucket being filled is closed.
    pub fn commit(&mut self) {
        self.len = (self.len + 1).min(MAX_OPEN_BUCKETS);
    }

    /// Drops the oldest bucket.
    pub fn slide(&mut self) {
        if self.len == 0 {
            return;
        }
        self.start.copy_within(1..self.len, 0);
        self.refy.copy_within(1..self.len, 0);
        self.chosen.copy_within(1..self.len, 0);
        self.off.copy_within(OPEN_SUBS..self.len * OPEN_SUBS, 0);
        self.dy.copy_within(OPEN_SUBS..self.len * OPEN_SUBS, 0);
        self.len -= 1;
    }

    /// Sub-bucket `i` as (frame, residual), if it holds a wake.
    fn point(&self, i: usize) -> Option<(u64, f64)> {
        let off = self.off[i];
        let b = i / OPEN_SUBS;
        (off != EMPTY).then(|| {
            (
                self.start[b] + u64::from(off),
                self.refy[b] + f64::from(self.dy[i]),
            )
        })
    }

    fn subs(&self) -> impl Iterator<Item = (u64, f64)> + Clone + '_ {
        (0..self.len * OPEN_SUBS).filter_map(|i| self.point(i))
    }

    /// Bucket `b`'s chosen floor. Every closed bucket holds at least one wake.
    pub fn floor(&self, b: usize) -> (u64, f64) {
        let i = b * OPEN_SUBS + usize::from(self.chosen[b]);
        self.point(i).unwrap_or((self.start[b], self.refy[b]))
    }

    pub fn floors(&self) -> impl Iterator<Item = (u64, f64)> + Clone + '_ {
        (0..self.len).map(|b| self.floor(b))
    }

    /// Fits the gathered floors. A device hundreds of ppm off tilts the nominal reference by
    /// hundreds of µs across a bucket, so a whole bucket's minimum against it would be
    /// chosen by the tilt rather than by lateness. A first fit through every sub-bucket
    /// floor gets the rate close; then each bucket's least-late sub-floor against that line
    /// is chosen and refitted, twice, which leaves the selection tilt far below the floor's
    /// own scatter.
    pub fn opening(&mut self, nominal_ns: f64, max_rate: f64) -> Opening {
        let mut fit = Fit::new(self.subs(), nominal_ns, max_rate);
        for _ in 0..2 {
            for b in 0..self.len {
                let best = (0..OPEN_SUBS)
                    .filter_map(|s| self.point(b * OPEN_SUBS + s).map(|p| (s, fit.residual(p))))
                    .min_by(|x, y| x.1.total_cmp(&y.1));
                if let Some((s, _)) = best {
                    self.chosen[b] = s as u8;
                }
            }
            fit = Fit::new(self.floors(), nominal_ns, max_rate);
        }
        let mut z = [0.0f64; MAX_OPEN_BUCKETS];
        let mut scratch = [0.0f64; MAX_OPEN_BUCKETS];
        for (b, slot) in z[..self.len].iter_mut().enumerate() {
            *slot = fit.residual(self.floor(b));
        }
        let z = &z[..self.len];
        let (lo, hi) = z
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &r| {
                (l.min(r), h.max(r))
            });
        Opening {
            fit,
            spread: robust_spread(z, &mut scratch),
            moved: hi - lo,
        }
    }
}

/// Least-squares line of residual against frame through some points, about their centroid.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fit {
    /// First point's frame; x is counted from it.
    pub f0: u64,
    /// Centroid: frames after `f0`, and residual.
    pub mx: f64,
    pub my: f64,
    /// Deviation from nominal, a fraction, clamped to the rate limit.
    pub rate: f64,
    /// Nominal ns per frame.
    nominal_ns: f64,
    /// Standard error of the slope from the residuals (n − 2 degrees of freedom), ns per
    /// frame; infinite with fewer than three distinct frames.
    pub slope_se: f64,
}

impl Fit {
    pub fn new(
        pts: impl Iterator<Item = (u64, f64)> + Clone,
        nominal_ns: f64,
        max_rate: f64,
    ) -> Self {
        let f0 = pts.clone().next().map_or(0, |p| p.0);
        let xy = move |(f, y): (u64, f64)| (f.wrapping_sub(f0) as i64 as f64, y);
        let n = pts.clone().count() as f64;
        let (mx, my) = if n > 0.0 {
            pts.clone()
                .map(xy)
                .fold((0.0, 0.0), |(a, b), (x, y)| (a + x / n, b + y / n))
        } else {
            (0.0, 0.0)
        };
        let (sxx, sxy) = pts.clone().map(xy).fold((0.0, 0.0), |(a, b), (x, y)| {
            (a + (x - mx) * (x - mx), b + (x - mx) * (y - my))
        });
        let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
        let rate = (slope / nominal_ns).clamp(-max_rate, max_rate);
        let per = nominal_ns * rate;
        let ss = pts.map(xy).fold(0.0, |a, (x, y)| {
            let r = y - my - (x - mx) * per;
            a + r * r
        });
        let slope_se = if sxx > 0.0 && n > 2.0 {
            (ss / (n - 2.0) / sxx).sqrt()
        } else {
            f64::INFINITY
        };
        Self {
            f0,
            mx,
            my,
            rate,
            nominal_ns,
            slope_se,
        }
    }

    /// Residual of a point about the fitted line.
    pub fn residual(&self, (f, y): (u64, f64)) -> f64 {
        let x = f.wrapping_sub(self.f0) as i64 as f64;
        y - self.my - (x - self.mx) * self.nominal_ns * self.rate
    }
}
