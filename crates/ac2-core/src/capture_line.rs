//! Capture time of audio blocks as a slow line of host time against sample count, fitted
//! on callback entry times.
//!
//! A device delivers blocks of frames on its own sample clock; the host notes the time it
//! woke to take each one. That wake is the capture time plus a latency that is never
//! negative and moves: scheduling, interrupt coalescing and the audio server's own cycle
//! all add to it, and its level can shift by a hundred microseconds for seconds at a time.
//! A sample clock cannot do that against a host crystal (100 µs in 2 s is 50 ppm held for
//! 2 s, where a crystal drifts by fractions of a ppm per second), so a fast move of wake
//! time against sample count is latency, not clock.
//!
//! [`CaptureLine`] therefore fits host time against sample count on the least-late wakes:
//! each bucket of about a second keeps its earliest wake relative to the line (a wake is
//! only ever late, so the earliest is the best evidence of the capture instant), an
//! opening least-squares line goes through the first bucket floors, and from then on a
//! second-order tracker follows the floors with the line's phase changing only by
//! integrating its rate and the rate changing no faster than a crystal's does. The line
//! itself never steps; a lasting shift of the floor is followed as a slow glide, and the
//! [`LineFigures::uncertainty_ns`] figure says how far the evidence allows the line to be
//! off while it does.
//!
//! The line is the capture time plus the least latency the host showed, a constant the
//! wakes cannot reveal. Discontinuities of the sample count (an overrun, a count jump, a
//! reopened device) are known to the backend, not to timing, so the caller says so with
//! [`CaptureLine::reset`]. Pure, fixed-size: no allocation after construction.

/// Most buckets the opening fit may span.
pub const MAX_OPEN_BUCKETS: usize = 64;
/// Most buckets the uncertainty window may span.
pub const MAX_WINDOW_BUCKETS: usize = 600;
/// Sub-buckets per bucket while gathering: short enough that a device 300 ppm off nominal
/// tilts the nominal reference by under 20 µs across one, so the first fit through their
/// floors lands within a ppm or so.
const OPEN_SUBS: usize = 16;
/// Standard deviations of rate-estimate scatter the uncertainty carries across a glide.
/// The estimate's error is unobservable while the floor itself moves, so it is bounded
/// from its scatter while it was observable; four standard deviations of a roughly normal
/// error leave about one glide in 16 000 under-covered.
pub const RATE_COVER: f64 = 4.0;

/// How the line is fitted. [`CaptureLineConfig::new`] gives the defaults for a sample rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureLineConfig {
    /// The device's nominal sample rate, Hz: the rate the line's own rate is a deviation
    /// from.
    pub sample_rate_hz: f64,
    /// Frames per bucket as seconds of nominal audio. One second: at common block sizes a
    /// few hundred wakes compete for each floor (the least-late of n exponentially late
    /// wakes is late by about mean / n), while a crystal at the slew limit bends the line by
    /// only 0.5 · 0.05 ppm/s · (1 s)² = 0.025 ns across one bucket.
    pub bucket_s: f64,
    /// Seconds of bucket floors the opening least-squares line goes through. Eight: with
    /// floors scattered by under a microsecond, the slope of eight points one second apart
    /// is good to about σ / √Σx² ≈ 0.1 ppm, inside what the tracker absorbs without a
    /// visible glide.
    pub open_s: f64,
    /// Fastest the line's rate may change, ppm per second. An uncompensated crystal moves
    /// on the order of 0.1–1 ppm per kelvin near room temperature, and a board warms well
    /// under 0.1 K/s, so its rate changes by order 0.01–0.05 ppm/s; 0.05 is the top of that
    /// range, so a real clock is always followed and any faster move is treated as latency.
    pub max_rate_slew_ppm_per_s: f64,
    /// Time constant over which the line closes a small lag, s. A crystal ramping its rate
    /// by ρ leaves a steady lag of ρ · 4ζ²τ²; eight seconds keeps that to 2.6 µs for a board
    /// warming at 0.01 ppm/s while still averaging the floor's bucket-to-bucket scatter
    /// over several buckets.
    pub steer_tau_s: f64,
    /// Damping ratio of the tracker, at least 1: critically damped (1) or over-damped, so a
    /// lasting shift of the floor is followed without ringing.
    pub damping: f64,
    /// Largest deviation of the line's rate from nominal, ppm. Three hundred: wider than
    /// any crystal's tolerance plus ageing and temperature; a fit beyond it means the
    /// nominal rate is wrong, and the line refuses to follow it (the lag then shows it).
    pub max_rate_ppm: f64,
    /// Seconds of bucket floors the spread, movement and uncertainty figures are read over.
    pub window_s: f64,
}

impl CaptureLineConfig {
    /// The documented defaults at nominal sample rate `sample_rate_hz`.
    pub fn new(sample_rate_hz: f64) -> Self {
        Self {
            sample_rate_hz,
            bucket_s: 1.0,
            open_s: 8.0,
            max_rate_slew_ppm_per_s: 0.05,
            steer_tau_s: 8.0,
            damping: 1.0,
            max_rate_ppm: 300.0,
            window_s: 60.0,
        }
    }
}

/// Why a [`CaptureLine`] cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureLineError {
    /// The sample rate is not finite and positive.
    SampleRate,
    /// A bucket is less than one frame or not finite.
    Bucket,
    /// The opening fit spans fewer than 2 or more than [`MAX_OPEN_BUCKETS`] buckets.
    Open,
    /// The window spans fewer than 2 or more than [`MAX_WINDOW_BUCKETS`] buckets.
    Window,
    /// The rate slew limit is not finite and positive.
    Slew,
    /// The steering time constant is not finite and positive.
    Steer,
    /// The damping ratio is below 1 or not finite.
    Damping,
    /// The rate limit is not in (0, 10 000] ppm.
    MaxRate,
}

impl std::fmt::Display for CaptureLineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SampleRate => write!(f, "the sample rate must be finite and positive"),
            Self::Bucket => write!(f, "a bucket must hold at least one frame"),
            Self::Open => write!(
                f,
                "the opening fit must span 2 … {MAX_OPEN_BUCKETS} buckets"
            ),
            Self::Window => write!(f, "the window must span 2 … {MAX_WINDOW_BUCKETS} buckets"),
            Self::Slew => write!(f, "the rate slew limit must be finite and positive"),
            Self::Steer => write!(f, "the steering time constant must be finite and positive"),
            Self::Damping => write!(f, "the damping ratio must be at least 1"),
            Self::MaxRate => write!(f, "the rate limit must be above 0 and at most 10 000 ppm"),
        }
    }
}

impl std::error::Error for CaptureLineError {}

/// Where the line stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaptureLineState {
    /// No line yet: bucket floors are being gathered for the opening fit.
    Gathering {
        /// Floors gathered.
        buckets: usize,
        /// Floors the opening fit needs.
        needed: usize,
    },
    /// A line exists; [`CaptureLine::capture_ns`] answers.
    Tracking(LineFigures),
}

/// The line's figures, read at the newest closed bucket. All times in ns.
///
/// A bucket's *floor residual* is its least-late wake minus the line as it was then,
/// carried to now: the line's own steering since that bucket (its movement against its
/// crystal-rate estimate) is taken off, so a residual says how far the line now sits from
/// what that bucket's evidence, propagated at the estimated crystal rate, puts it at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineFigures {
    /// The line has sat on its evidence for the opening span of consecutive buckets since
    /// the opening fit; stays set until [`CaptureLine::reset`]. Until then the figures rest
    /// on the opening fit's few points. A later glide shows in the uncertainty, not here.
    pub converged: bool,
    /// The crystal-rate estimate against nominal, ppm (positive: the device's frames take
    /// longer than nominal in host time, i.e. its clock runs slow against the host). The
    /// line's momentary rate adds its steering towards the floor.
    pub rate_ppm: f64,
    /// Newest bucket floor minus the line: how far the evidence sits from the line now.
    pub lag_ns: f64,
    /// Robust spread of the floor residuals over the window: 1.4826 · median |Δ| / √2 of
    /// consecutive residuals, the bucket-to-bucket scatter of the floor, blind to a slow
    /// movement or a single level shift.
    pub floor_spread_ns: f64,
    /// Largest minus smallest floor residual over the window.
    pub floor_moved_ns: f64,
    /// Newest bucket's mean wake lateness above its floor.
    pub mean_lateness_ns: f64,
    /// How far the line may be from the capture-plus-least-latency line, by the evidence:
    /// the largest of
    /// - |any floor residual in the window| (which includes |lag|),
    /// - the floor movement over the window,
    /// - the uncertainty at the line's *anchor*, plus the line's own steering since, plus
    ///   the anchor's rate uncertainty times the time since. The anchor is the newest bucket
    ///   that closed a whole window in which the line sat on its evidence (the opening fit's
    ///   centroid until there is one); its rate uncertainty is [`RATE_COVER`] times the
    ///   scatter of the crystal-rate estimate over that window (the opening fit's slope
    ///   error until then).
    ///
    /// While the line glides after a lasting floor shift, the last term holds the glide's
    /// size until the line has been quiet for a window; after that the evidence no longer
    /// distinguishes the old level from the new one, and the new one is taken as the line.
    pub uncertainty_ns: f64,
}

/// Host time against sample count, `ns + frac + (frame − frame₀) · nominal · (1 + rate)`.
#[derive(Debug, Clone, Copy)]
struct Line {
    frame: u64,
    ns: i64,
    /// Sub-ns part of the line at `frame`, so moving the origin loses no resolution.
    frac: f64,
    /// Deviation from nominal, a fraction.
    rate: f64,
}

impl Line {
    /// The line at `frame`, ns after `self.ns`.
    fn offset(&self, frame: u64, nominal_ns: f64) -> f64 {
        let d = frame.wrapping_sub(self.frame) as i64 as f64;
        self.frac + d * (nominal_ns + nominal_ns * self.rate)
    }

    /// Moves the origin to `frame` along the line: the line itself does not change.
    fn pivot(&mut self, frame: u64, nominal_ns: f64) {
        let off = self.offset(frame, nominal_ns);
        let whole = off.floor();
        self.ns += whole as i64;
        self.frac = off - whole;
        self.frame = frame;
    }

    fn residual(&self, frame: u64, wake_ns: i64, nominal_ns: f64) -> f64 {
        wake_ns.wrapping_sub(self.ns) as f64 - self.offset(frame, nominal_ns)
    }
}

/// The bucket being filled.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    index: u64,
    floor_res: f64,
    count: u32,
    sum_res: f64,
}

/// Least-squares line of wake against frame through some points, about their centroid.
#[derive(Debug, Clone, Copy)]
struct Fit {
    f0: u64,
    t0: i64,
    /// Centroid, frames and ns after (`f0`, `t0`).
    mx: f64,
    my: f64,
    /// Fitted ns per frame, at the clamped rate.
    per: f64,
    /// Deviation from nominal, a fraction, clamped to the rate limit.
    rate: f64,
    /// Standard error of the slope, ns per frame.
    slope_se: f64,
}

impl Fit {
    fn new(pts: impl Iterator<Item = (u64, i64)> + Clone, nominal_ns: f64, max_rate: f64) -> Self {
        let (f0, t0) = pts.clone().next().unwrap_or((0, 0));
        let xy =
            move |(f, t): (u64, i64)| (f.wrapping_sub(f0) as i64 as f64, t.wrapping_sub(t0) as f64);
        let n = pts.clone().count() as f64;
        let (mx, my) = pts
            .clone()
            .map(xy)
            .fold((0.0, 0.0), |(a, b), (x, y)| (a + x / n, b + y / n));
        let (sxx, sxy) = pts.clone().map(xy).fold((0.0, 0.0), |(a, b), (x, y)| {
            (a + (x - mx) * (x - mx), b + (x - mx) * (y - my))
        });
        let slope = if sxx > 0.0 { sxy / sxx } else { nominal_ns };
        let rate = (slope / nominal_ns - 1.0).clamp(-max_rate, max_rate);
        let per = nominal_ns + nominal_ns * rate;
        let ss = pts.map(xy).fold(0.0, |a, (x, y)| {
            let r = y - my - (x - mx) * per;
            a + r * r
        });
        // Residual scatter over the spread of the points.
        let slope_se = if sxx > 0.0 && n > 2.0 {
            (ss / (n - 2.0) / sxx).sqrt()
        } else {
            f64::INFINITY
        };
        Self {
            f0,
            t0,
            mx: if n > 0.0 { mx } else { 0.0 },
            my: if n > 0.0 { my } else { 0.0 },
            per,
            rate,
            slope_se,
        }
    }

    fn residual(&self, (f, t): (u64, i64)) -> f64 {
        let x = f.wrapping_sub(self.f0) as i64 as f64;
        t.wrapping_sub(self.t0) as f64 - self.my - (x - self.mx) * self.per
    }
}

/// One closed bucket in the window.
#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    /// Floor minus the line as it was then.
    res: f64,
    /// The line's cumulative steering when it closed.
    steer: f64,
    /// Crystal-rate estimate after it closed, a fraction.
    rate: f64,
    /// Seconds since the line opened, at its close.
    t: f64,
}

/// Where the line last sat on its evidence for a whole window.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    steer: f64,
    t: f64,
    /// The evidence's uncertainty there, ns.
    base: f64,
    /// [`RATE_COVER`] standard deviations of the rate estimate there, a fraction.
    rate_sd: f64,
}

/// Capture time as a slow line fitted on least-late wakes; see the module docs.
#[derive(Debug, Clone)]
pub struct CaptureLine {
    nominal_ns: f64,
    bucket_frames: u64,
    open_n: usize,
    window_n: usize,
    /// Rate slew limit, fraction per second.
    slew: f64,
    /// Rate slew the braking curve plans with, fraction per second.
    brake: f64,
    steer_tau: f64,
    /// Integral gain, fraction per second per second of lag.
    ki: f64,
    /// Lag below which the tracker is linear (and its rate estimate integrates), ns.
    linear_ns: f64,
    max_rate: f64,
    /// First observation since the last reset: bucket numbering and the nominal reference
    /// while gathering.
    base: Option<(u64, i64)>,
    bucket: Option<Bucket>,
    /// Least-late wake of each sub-bucket while gathering, against the nominal rate.
    subs: [Option<(u64, i64)>; MAX_OPEN_BUCKETS * OPEN_SUBS],
    /// Each gathered bucket's chosen floor.
    open: [(u64, i64); MAX_OPEN_BUCKETS],
    /// Buckets gathered.
    open_len: usize,
    line: Option<Line>,
    /// Crystal-rate estimate, a fraction: the line's rate without its steering.
    rate_est: f64,
    /// Cumulative ∫(rate − rate_est) dt: how far the line has steered, ns.
    steer_ns: f64,
    /// Seconds since the line opened (from the opening fit's centroid).
    elapsed_s: f64,
    anchor: Anchor,
    quiet_run: usize,
    converged: bool,
    ring: [Entry; MAX_WINDOW_BUCKETS],
    ring_head: usize,
    ring_len: usize,
    figures: Option<LineFigures>,
}

impl CaptureLine {
    /// A line for `config`, gathering from the first observation.
    pub fn new(config: &CaptureLineConfig) -> Result<Self, CaptureLineError> {
        let c = config;
        if !(c.sample_rate_hz.is_finite() && c.sample_rate_hz > 0.0) {
            return Err(CaptureLineError::SampleRate);
        }
        let bucket_frames = (c.bucket_s * c.sample_rate_hz).round();
        if !(bucket_frames.is_finite() && bucket_frames >= 1.0) {
            return Err(CaptureLineError::Bucket);
        }
        let buckets = |s: f64| (s / c.bucket_s).round();
        let open_n = buckets(c.open_s);
        if !(open_n >= 2.0 && open_n <= MAX_OPEN_BUCKETS as f64) {
            return Err(CaptureLineError::Open);
        }
        let window_n = buckets(c.window_s);
        if !(window_n >= 2.0 && window_n <= MAX_WINDOW_BUCKETS as f64) {
            return Err(CaptureLineError::Window);
        }
        if !(c.max_rate_slew_ppm_per_s.is_finite() && c.max_rate_slew_ppm_per_s > 0.0) {
            return Err(CaptureLineError::Slew);
        }
        if !(c.steer_tau_s.is_finite() && c.steer_tau_s > 0.0) {
            return Err(CaptureLineError::Steer);
        }
        if !(c.damping.is_finite() && c.damping >= 1.0) {
            return Err(CaptureLineError::Damping);
        }
        if !(c.max_rate_ppm > 0.0 && c.max_rate_ppm <= 10_000.0) {
            return Err(CaptureLineError::MaxRate);
        }
        let slew = c.max_rate_slew_ppm_per_s * 1e-6;
        // The braking curve plans with half the slew limit so the limiter keeps headroom
        // to follow the curve as the lag shrinks and the floor scatters; planning with the
        // whole limit would brake late and overshoot.
        let brake = slew / 2.0;
        let tau = c.steer_tau_s;
        Ok(Self {
            nominal_ns: 1e9 / c.sample_rate_hz,
            bucket_frames: bucket_frames as u64,
            open_n: open_n as usize,
            window_n: window_n as usize,
            slew,
            brake,
            steer_tau: tau,
            // e'' + e'/τ + kᵢ·e = 0 has damping ratio ζ when kᵢ = 1 / (4ζ²τ²).
            ki: 1.0 / (4.0 * c.damping * c.damping * tau * tau),
            // Where the linear steer e/τ meets the braking curve √(2·brake·e).
            linear_ns: 2.0 * brake * tau * tau * 1e9,
            max_rate: c.max_rate_ppm * 1e-6,
            base: None,
            bucket: None,
            subs: [None; MAX_OPEN_BUCKETS * OPEN_SUBS],
            open: [(0, 0); MAX_OPEN_BUCKETS],
            open_len: 0,
            line: None,
            rate_est: 0.0,
            steer_ns: 0.0,
            elapsed_s: 0.0,
            anchor: Anchor {
                steer: 0.0,
                t: 0.0,
                base: 0.0,
                rate_sd: 0.0,
            },
            quiet_run: 0,
            converged: false,
            ring: [Entry::default(); MAX_WINDOW_BUCKETS],
            ring_head: 0,
            ring_len: 0,
            figures: None,
        })
    }

    /// Forgets everything: the sample count is no longer continuous with what was seen
    /// (an overrun, a count jump, a reopened device). Gathering starts again.
    pub fn reset(&mut self) {
        self.base = None;
        self.bucket = None;
        self.open_len = 0;
        self.line = None;
        self.rate_est = 0.0;
        self.steer_ns = 0.0;
        self.quiet_run = 0;
        self.converged = false;
        self.ring_head = 0;
        self.ring_len = 0;
        self.figures = None;
    }

    /// One block: its first frame's running sample index and the host time at callback
    /// entry on a monotonic clock, ns. Called once per block in frame order; a frame before
    /// the current bucket is ignored (going back in count is a discontinuity, which is the
    /// caller's to report with [`reset`](Self::reset)).
    pub fn observe(&mut self, frame: u64, wake_ns: i64) {
        let (base_frame, base_ns) = *self.base.get_or_insert((frame, wake_ns));
        let Some(since) = frame.checked_sub(base_frame) else {
            return;
        };
        let index = since / self.bucket_frames;
        if let Some(b) = self.bucket {
            if index < b.index {
                return;
            }
            if index > b.index {
                self.close(b, frame);
                self.bucket = None;
            }
        }
        let res = match &self.line {
            Some(line) => line.residual(frame, wake_ns, self.nominal_ns),
            None => {
                wake_ns.wrapping_sub(base_ns) as f64 - (frame - base_frame) as f64 * self.nominal_ns
            }
        };
        if self.line.is_none() {
            if self.bucket.is_none() {
                self.subs[self.open_len * OPEN_SUBS..(self.open_len + 1) * OPEN_SUBS].fill(None);
            }
            let sub =
                ((since % self.bucket_frames) * OPEN_SUBS as u64 / self.bucket_frames) as usize;
            let nominal_ns = self.nominal_ns;
            let nominal = |(f, t): (u64, i64)| {
                t.wrapping_sub(base_ns) as f64 - (f - base_frame) as f64 * nominal_ns
            };
            let slot = &mut self.subs[self.open_len * OPEN_SUBS + sub];
            if slot.is_none_or(|p| res < nominal(p)) {
                *slot = Some((frame, wake_ns));
            }
        }
        let b = self.bucket.get_or_insert(Bucket {
            index,
            floor_res: res,
            count: 0,
            sum_res: 0.0,
        });
        if res < b.floor_res {
            b.floor_res = res;
        }
        b.count += 1;
        b.sum_res += res;
    }

    /// Host time at which frame `frame` was captured (plus the host's least latency), ns;
    /// `None` until the opening fit exists.
    pub fn capture_ns(&self, frame: u64) -> Option<i64> {
        let line = self.line.as_ref()?;
        Some(line.ns + line.offset(frame, self.nominal_ns).round() as i64)
    }

    /// Where the line stands, as of the newest closed bucket.
    pub fn state(&self) -> CaptureLineState {
        match self.figures {
            Some(f) => CaptureLineState::Tracking(f),
            None => CaptureLineState::Gathering {
                buckets: self.open_len,
                needed: self.open_n,
            },
        }
    }

    /// Closes bucket `b`; `pivot` is the first frame of the next one, where a changed rate
    /// takes effect (blocks before it were stamped on the old rate, so the line stays
    /// continuous there).
    fn close(&mut self, b: Bucket, pivot: u64) {
        let mean_lateness = b.sum_res / f64::from(b.count) - b.floor_res;
        match self.line {
            None => {
                self.open_len += 1;
                if self.open_len == self.open_n {
                    self.open_line(pivot, mean_lateness);
                }
            }
            Some(line) => self.track(line, b.floor_res, pivot, mean_lateness),
        }
    }

    /// Opens the line on the gathered sub-bucket floors. Before a line exists the floors
    /// were taken against the nominal rate, and a device hundreds of ppm off tilts that
    /// reference by hundreds of µs across a bucket, so a whole bucket's minimum would be
    /// chosen by the tilt rather than by lateness. A first fit through every sub-bucket
    /// floor gets the rate close; then each bucket's least-late sub-floor against that line
    /// is chosen and refitted, twice, which leaves the selection tilt far below the floor's
    /// own scatter.
    fn open_line(&mut self, pivot: u64, mean_lateness: f64) {
        let subs = &self.subs[..self.open_len * OPEN_SUBS];
        let mut fit = Fit::new(
            subs.iter().flatten().copied(),
            self.nominal_ns,
            self.max_rate,
        );
        for _ in 0..2 {
            for b in 0..self.open_len {
                let slots = &self.subs[b * OPEN_SUBS..(b + 1) * OPEN_SUBS];
                if let Some(p) = slots
                    .iter()
                    .flatten()
                    .min_by(|x, y| fit.residual(**x).total_cmp(&fit.residual(**y)))
                {
                    self.open[b] = *p;
                }
            }
            fit = Fit::new(
                self.open[..self.open_len].iter().copied(),
                self.nominal_ns,
                self.max_rate,
            );
        }
        // Through the centroid at the clamped rate, then moved to the pivot.
        let mut line = Line {
            frame: fit.f0,
            ns: fit.t0,
            frac: fit.my - fit.mx * fit.per,
            rate: fit.rate,
        };
        line.pivot(pivot, self.nominal_ns);
        self.rate_est = fit.rate;
        self.steer_ns = 0.0;
        // Time is counted from the centroid, where the fit's offset is best known; its
        // slope error grows the uncertainty from there.
        self.elapsed_s = ((pivot - fit.f0) as f64 - fit.mx) * self.nominal_ns * 1e-9;
        self.anchor = Anchor {
            steer: 0.0,
            t: 0.0,
            base: 0.0,
            rate_sd: RATE_COVER * fit.slope_se / self.nominal_ns,
        };
        self.quiet_run = 0;
        self.converged = false;
        self.ring_len = 0;
        self.ring_head = 0;
        let mut lag = 0.0;
        for i in 0..self.open_len {
            let (f, t) = self.open[i];
            lag = line.residual(f, t, self.nominal_ns);
            self.push(Entry {
                res: lag,
                steer: 0.0,
                rate: fit.rate,
                t: 0.0,
            });
        }
        self.line = Some(line);
        self.refresh(lag, mean_lateness);
        // The opening anchor carries the fit's own residuals once its points leave the
        // window.
        if let Some(f) = self.figures {
            self.anchor.base = f.uncertainty_ns;
        }
    }

    /// One tracker step on bucket floor residual `e` (ns, against `line`).
    fn track(&mut self, mut line: Line, e: f64, pivot: u64, mean_lateness: f64) {
        let dt = pivot.wrapping_sub(line.frame) as f64 * self.nominal_ns * 1e-9;
        self.steer_ns += (line.rate - self.rate_est) * dt * 1e9;
        self.elapsed_s += dt;
        line.pivot(pivot, self.nominal_ns);

        let step = self.slew * dt;
        // The crystal-rate estimate integrates only while the lag is in the linear region:
        // during a braking-curve glide the lag is latency being followed, not rate error,
        // and integrating it would wind the estimate up and overshoot afterwards.
        if e.abs() <= self.linear_ns {
            self.rate_est += (self.ki * e * 1e-9 * dt).clamp(-step, step);
        }
        let e_s = e * 1e-9;
        // Linear steer for a small lag; for a large one the fastest rate from which the
        // line can still brake to zero lag at the planning slew, so it never overshoots.
        let steer = (e_s.abs() / self.steer_tau).min((2.0 * self.brake * e_s.abs()).sqrt());
        let target = self.rate_est + steer.copysign(e_s);
        line.rate = (line.rate + (target - line.rate).clamp(-step, step))
            .clamp(-self.max_rate, self.max_rate);
        self.rate_est = self.rate_est.clamp(-self.max_rate, self.max_rate);
        self.line = Some(line);

        self.push(Entry {
            res: e,
            steer: self.steer_ns,
            rate: self.rate_est,
            t: self.elapsed_s,
        });
        self.refresh(e, mean_lateness);
    }

    /// RMS of the rate estimate about its straight trend over the window, a fraction: its
    /// scatter, blind to a steady crystal ramp it follows.
    fn rate_scatter(&self) -> f64 {
        let n = self.ring_len as f64;
        let (mt, mr) = (0..self.ring_len)
            .map(|i| self.entry(i))
            .fold((0.0, 0.0), |(a, b), e| (a + e.t / n, b + e.rate / n));
        let (stt, str_) = (0..self.ring_len)
            .map(|i| self.entry(i))
            .fold((0.0, 0.0), |(a, b), e| {
                (a + (e.t - mt) * (e.t - mt), b + (e.t - mt) * (e.rate - mr))
            });
        let slope = if stt > 0.0 { str_ / stt } else { 0.0 };
        let ss = (0..self.ring_len).map(|i| self.entry(i)).fold(0.0, |a, e| {
            let r = e.rate - mr - (e.t - mt) * slope;
            a + r * r
        });
        (ss / n).sqrt()
    }

    fn push(&mut self, entry: Entry) {
        let at = (self.ring_head + self.ring_len) % MAX_WINDOW_BUCKETS;
        if self.ring_len == self.window_n {
            self.ring_head = (self.ring_head + 1) % MAX_WINDOW_BUCKETS;
        } else {
            self.ring_len += 1;
        }
        self.ring[at] = entry;
    }

    fn entry(&self, i: usize) -> Entry {
        self.ring[(self.ring_head + i) % MAX_WINDOW_BUCKETS]
    }

    /// Recomputes the figures after a bucket closed with residual `lag`.
    fn refresh(&mut self, lag: f64, mean_lateness: f64) {
        if self.line.is_none() {
            return;
        }
        let now = self.steer_ns;
        let carried = |e: Entry| e.res - (now - e.steer);
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut diffs = [0.0f64; MAX_WINDOW_BUCKETS];
        let mut prev: Option<f64> = None;
        for i in 0..self.ring_len {
            let z = carried(self.entry(i));
            lo = lo.min(z);
            hi = hi.max(z);
            if let Some(p) = prev {
                diffs[i - 1] = (z - p).abs();
            }
            prev = Some(z);
        }
        let nd = self.ring_len.saturating_sub(1);
        let spread = if nd > 0 {
            let d = &mut diffs[..nd];
            let mid = nd / 2;
            let (_, m, _) = d.select_nth_unstable_by(mid, f64::total_cmp);
            1.4826 * *m / std::f64::consts::SQRT_2
        } else {
            0.0
        };
        let moved = hi - lo;

        // Quiet: the lag is within what the linear steer handles and within the floor's own
        // scatter, so the line is not gliding.
        let quiet = lag.abs() <= self.linear_ns.max(4.0 * spread);
        self.quiet_run = if quiet { self.quiet_run + 1 } else { 0 };
        let evidence = lo.abs().max(hi.abs()).max(moved);
        if self.quiet_run >= self.window_n {
            self.anchor = Anchor {
                steer: now,
                t: self.elapsed_s,
                base: evidence,
                rate_sd: RATE_COVER * self.rate_scatter(),
            };
        }
        self.converged |= self.quiet_run >= self.open_n;
        let a = self.anchor;
        let glide = a.base + (now - a.steer).abs() + a.rate_sd * (self.elapsed_s - a.t) * 1e9;
        let uncertainty = evidence.max(glide);
        self.figures = Some(LineFigures {
            converged: self.converged,
            rate_ppm: self.rate_est * 1e6,
            lag_ns: lag,
            floor_spread_ns: spread,
            floor_moved_ns: moved,
            mean_lateness_ns: mean_lateness,
            uncertainty_ns: uncertainty,
        });
    }
}

#[cfg(test)]
mod tests;
