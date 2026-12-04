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
//! only ever late, so the earliest is the best evidence of the capture instant). An opening
//! least-squares line goes through the first bucket floors; it is refused, and gathering
//! slides on, while those floors show a step much larger than their scatter, and it gathers
//! longer while the slope is not resolved well enough for the line to absorb its error.
//!
//! From then on two things are tracked apart. The crystal rate is read, at any lag, from
//! the least-squares slope of the newest floors with the line's own steering taken off,
//! over a span set by their scatter (a few seconds for dense wakes, half a minute for ten
//! wakes a second). A sustained difference is rate; a new floor far off the line through
//! the few before it is a latency step, which moves nothing and restarts the span. Each
//! bucket may move the estimate by no more than a crystal can change in that time. The
//! line's phase follows the floor by steering its rate about that estimate: linearly for a
//! small lag, along a braking curve for a large one, its own rate changing no faster than
//! a crystal's does. The line never steps; a lasting shift of the floor is followed as a
//! slow glide.
//!
//! What wakes cannot tell apart: a latency level that drifts slowly (no faster than a
//! crystal's rate could move it, so no single floor stands off the ones before it) looks
//! exactly like a crystal rate, and is absorbed into the rate estimate without any figure
//! showing it; 100 µs over 300 s reads as 0.33 ppm of rate. See
//! [`LineFigures`] for what each figure does and does not cover.
//!
//! The line is the capture time plus the least latency the host showed, a constant the
//! wakes cannot reveal. Discontinuities of the sample count (an overrun, a count jump, a
//! reopened device) are known to the backend, not to timing, so the caller says so with
//! [`CaptureLine::reset`]; a frame further than [`max_gap_s`](CaptureLine::max_gap_s) from the
//! bucket being filled is taken as one too. Pure, fixed-size: no allocation, lock or
//! syscall, and no panic for any input, after construction.

mod gather;
mod track;

use gather::Gather;

/// Most buckets the opening fit may span.
pub const MAX_OPEN_BUCKETS: usize = 64;
/// Most buckets the window of figures may span: two minutes of the default one-second
/// buckets.
pub const MAX_WINDOW_BUCKETS: usize = 120;
/// Sub-buckets per bucket while gathering: short enough that a device 300 ppm off nominal
/// tilts the nominal reference by under 20 µs across one, so the first fit through their
/// floors lands within a ppm or so.
const OPEN_SUBS: usize = 16;
/// Standard errors of a fitted slope taken as its cover. For a normally distributed error
/// that leaves about 1 in 16 000 outside; the slopes here are fitted on n points with
/// n − 2 degrees of freedom of residual, and a Student t with 6 (the eight-floor opening)
/// exceeds 4 about 1 time in 140, with 58 (a full window) 1 in 5 500. Bucket floors are
/// minima, skewed rather than normal, so these are the order of the coverage, not a
/// guarantee.
pub const RATE_COVER: f64 = 4.0;
/// Opening floors whose residuals span more than this many times their bucket-to-bucket
/// scatter hold a step: least-late floors of an unchanged level span about 3.6 scatters
/// over eight buckets (the range of eight exponential minima over their robust spread),
/// and more than eight leaves a few percent of openings sliding on by a bucket.
const STEP_SPREADS: f64 = 8.0;
/// Consecutive buckets out of the quiet region that turn [`LineMode::Settled`] into
/// [`LineMode::Gliding`]: a single slow bucket from a scheduling hiccup does not.
const LEAVE_SETTLED: u32 = 3;

/// How the line is fitted. [`CaptureLineConfig::new`] gives the defaults for a sample rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureLineConfig {
    /// The device's nominal sample rate, Hz: the rate the line's own rate is a deviation
    /// from.
    pub sample_rate_hz: f64,
    /// Frames per bucket as seconds of nominal audio. One second: at common block sizes a
    /// few dozen to a few hundred wakes compete for each floor (the least-late of n
    /// exponentially late wakes is late by about mean / n), while a crystal at the slew
    /// limit bends the line by only 0.5 · 0.05 ppm/s · (1 s)² = 0.025 ns across one bucket.
    pub bucket_s: f64,
    /// Least seconds of bucket floors the opening least-squares line goes through. Eight:
    /// with floors scattered by under a microsecond, the slope of eight points one second
    /// apart is good to about σ / √Σx² ≈ 0.1 ppm. With sparser wakes the opening gathers on,
    /// up to [`MAX_OPEN_BUCKETS`], until its slope cover is inside what the line absorbs.
    pub open_s: f64,
    /// Fastest the line's rate may change, ppm per second. An uncompensated crystal moves
    /// on the order of 0.1–1 ppm per kelvin near room temperature, and a board warms well
    /// under 0.1 K/s, so its rate changes by order 0.01–0.05 ppm/s; anything faster is
    /// treated as latency. The line follows a crystal ramp of ρ up to half this limit with a
    /// lag of a few µs (2 µs at 0.025 ppm/s and 375 wakes a second). A ramp at the limit
    /// itself leaves the line no rate change to spare for catching up: the rate is
    /// followed, but the lag keeps the shortfall it built while the estimate responded and
    /// grows while the ramp lasts, and closes once the ramp eases. For a minute at
    /// 0.05 ppm/s the lag peaks at 11–15 µs with dense wakes, 29 µs at 47 wakes a second
    /// and 54 µs at ten.
    pub max_rate_slew_ppm_per_s: f64,
    /// Time constant over which the line closes a small lag, s. Eight seconds averages the
    /// floor's bucket-to-bucket scatter over several buckets while keeping the lag of a
    /// crystal ramp small.
    pub steer_tau_s: f64,
    /// Time constant of the crystal-rate estimate, s: each bucket moves the estimate by
    /// bucket / this of the difference between it and the newest slope reading. Eight
    /// seconds smooths the reading's scatter (0.1 ppm for dense wakes, half a ppm for ten
    /// a second) while a crystal ramp of ρ is followed about ρ · 8 s behind.
    pub rate_tau_s: f64,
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
            rate_tau_s: 8.0,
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
    /// A bucket is less than one frame, not finite, or so long that the opening span
    /// does not fit 32-bit frame offsets.
    Bucket,
    /// The opening fit spans fewer than 2 or more than [`MAX_OPEN_BUCKETS`] buckets.
    Open,
    /// The window spans fewer than 2 or more than [`MAX_WINDOW_BUCKETS`] buckets.
    Window,
    /// The rate slew limit is not finite and positive.
    Slew,
    /// The steering time constant is not finite and positive.
    Steer,
    /// The rate time constant is not finite or is shorter than a bucket.
    RateTau,
    /// The rate limit is not in (0, 10 000] ppm.
    MaxRate,
}

impl std::fmt::Display for CaptureLineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SampleRate => write!(f, "the sample rate must be finite and positive"),
            Self::Bucket => write!(
                f,
                "a bucket must hold at least one frame and the opening span fit 32-bit offsets"
            ),
            Self::Open => write!(
                f,
                "the opening fit must span 2 … {MAX_OPEN_BUCKETS} buckets"
            ),
            Self::Window => write!(f, "the window must span 2 … {MAX_WINDOW_BUCKETS} buckets"),
            Self::Slew => write!(f, "the rate slew limit must be finite and positive"),
            Self::Steer => write!(f, "the steering time constant must be finite and positive"),
            Self::RateTau => write!(f, "the rate time constant must be at least one bucket"),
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
        /// Least floors the opening fit needs; it gathers on while they hold a step or do
        /// not yet resolve the rate.
        needed: usize,
        /// Observations ignored since the last reset (see [`LineFigures::dropped`]).
        dropped: u32,
    },
    /// A line exists; [`CaptureLine::capture_ns`] answers.
    Tracking(LineFigures),
}

/// What the line is doing, judged on the newest closed bucket.
///
/// The *quiet region* is the linear steering region (where the steer is proportional to the
/// lag), widened to [`RATE_COVER`] standard errors of the mean of the last opening-span of
/// floors when their scatter is larger. A bucket is *quiet* when the mean lag of that span
/// is inside it and the line's net steering over the window is too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMode {
    /// Since the opening fit the line has not yet been quiet for an opening span of
    /// consecutive buckets: the figures rest on the opening fit's few points.
    Opening,
    /// Quiet for at least an opening span of consecutive buckets: the line sits on its
    /// evidence and has not steered across the window.
    Settled,
    /// Was settled, then out of the quiet region for several consecutive buckets: the line
    /// is following a floor that moved, or moved within the window. Settles again after an
    /// opening span of quiet buckets, which needs the glide to have left the window.
    Gliding,
}

/// The line's figures, read at the newest closed bucket. All times in ns.
///
/// A bucket's *floor residual* is its least-late wake minus the line as it was then,
/// carried to now: the line's own steering since that bucket (its movement against its
/// crystal-rate estimate) is taken off, so a residual says how far the line now sits from
/// what that bucket's evidence, propagated at the estimated crystal rate, puts it at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineFigures {
    /// What the line is doing.
    pub mode: LineMode,
    /// The crystal-rate estimate against nominal, ppm (positive: the device's frames take
    /// longer than nominal in host time, i.e. its clock runs slow against the host). The
    /// line's momentary rate adds its steering towards the floor. A latency level that
    /// drifts slowly shows here as rate.
    pub rate_ppm: f64,
    /// How far the crystal-rate estimate may be off, ppm: the slope of the floor residuals
    /// over the window (the estimate's mean error there), plus [`RATE_COVER`] standard
    /// errors of that slope, plus how far the estimate now is from its mean over the
    /// window, plus how far the newest floors' own slope reads from it (a rate that has
    /// just changed shows there long before it moves the window's slope).
    pub rate_uncertainty_ppm: f64,
    /// Newest bucket floor minus the line: how far the evidence sits from the line now.
    pub lag_ns: f64,
    /// Robust spread of the floor residuals over the window: 1.4826 · median |Δ| / √2 of
    /// consecutive residuals, the bucket-to-bucket scatter of the floor, blind to a slow
    /// movement or a single level shift.
    pub floor_spread_ns: f64,
    /// Largest minus smallest floor residual over the window.
    pub floor_moved_ns: f64,
    /// Newest bucket's mean wake lateness above its floor; `None` for the bucket the line
    /// opened on, whose wakes were taken against the nominal rate.
    pub mean_lateness_ns: Option<f64>,
    /// How far the line may be from the capture-plus-least-latency line, by the evidence of
    /// the window, at the newest closed bucket: the largest of
    /// - |any floor residual in the window| (which includes |lag|),
    /// - the floor movement over the window,
    /// - the uncertainty at the line's *anchor*, plus how far the line has moved since
    ///   against the anchor's rate (its steering and its estimate's change alike), plus
    ///   the anchor's rate uncertainty times the time since. The anchor is the newest bucket
    ///   at which the line was settled over a whole window (the opening fit until there is
    ///   one).
    ///
    /// This is a short-term figure, and it forgets in two ways. Wakes alone cannot tell a
    /// slow latency ramp from a crystal rate: a floor that drifts by 100 µs over minutes is
    /// absorbed into the rate estimate, the line follows it, and this figure never shows
    /// it. And after a level shift the line glides onto, once the line has been settled
    /// for a whole window the evidence no longer holds the old level, so the new level is
    /// taken as the line and the shift is no longer covered here; the line's accepted
    /// moves are kept in [`accepted_glide_ns`](Self::accepted_glide_ns) instead. For a
    /// frame after the newest closed bucket use [`CaptureLine::uncertainty_at`].
    pub uncertainty_ns: f64,
    /// Summed size of the floor movements the line followed outside the quiet region
    /// since the opening fit: for each run of unquiet buckets, the largest displacement of
    /// the line by its steering (not by its rate estimate) from where it was at the last
    /// quiet bucket. Never shrinks; cleared only by [`CaptureLine::reset`] (or a
    /// discontinuity taken as one). Slow drifts absorbed as rate are not in it.
    pub accepted_glide_ns: f64,
    /// Observations ignored since the opening: frames before the bucket being filled (within
    /// [`max_gap_s`](CaptureLine::max_gap_s); further back is a discontinuity). Saturates.
    pub dropped: u32,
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
        // A float-to-int cast saturates, so a far frame clamps rather than wraps.
        self.ns = self.ns.saturating_add(whole as i64);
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

/// One closed bucket in the window.
#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    /// Floor minus the line as it was then, ns (a float resolves 0.1 ns up to a ms).
    res: f32,
    /// The line's cumulative steering when it closed.
    steer: f64,
    /// Crystal-rate estimate after it closed, a fraction (a float resolves 10⁻¹¹ of it).
    rate: f32,
    /// Seconds since the line opened, at its close.
    t: f64,
}

/// Where the line last was settled over a whole window.
#[derive(Debug, Clone, Copy, Default)]
struct Anchor {
    steer: f64,
    /// [`CaptureLine::est_ns`] there.
    est: f64,
    /// The crystal-rate estimate there, a fraction.
    rate: f64,
    t: f64,
    /// The evidence's uncertainty there, ns.
    base: f64,
    /// The rate uncertainty there, a fraction.
    rate_cover: f64,
}

/// Capture time as a slow line fitted on least-late wakes; see the module docs.
///
/// About 12 KB, fixed: the opening's sub-bucket floors (a 32-bit frame offset and a 32-bit
/// residual each) and a window ring of [`MAX_WINDOW_BUCKETS`] entries.
#[derive(Debug, Clone)]
pub struct CaptureLine {
    nominal_ns: f64,
    bucket_frames: u64,
    bucket_s: f64,
    open_n: usize,
    window_n: usize,
    /// Buckets a frame may be ahead of, or frames behind, the bucket being filled before
    /// it is a discontinuity.
    max_gap_buckets: u64,
    /// Rate slew limit, fraction per second.
    slew: f64,
    /// Rate slew the braking curve plans with, fraction per second.
    brake: f64,
    steer_tau: f64,
    /// Fraction of a bucket's rate innovation the crystal estimate takes.
    rate_gain: f64,
    /// Lag below which the steer is linear, ns.
    linear_ns: f64,
    /// Largest opening rate cover the line absorbs inside its linear region, a fraction.
    absorb_rate: f64,
    max_rate: f64,
    /// First observation since the last reset: bucket numbering and the nominal reference
    /// while gathering.
    base: Option<(u64, i64)>,
    bucket: Option<Bucket>,
    gather: Gather,
    line: Option<Line>,
    /// Crystal-rate estimate, a fraction: the line's rate without its steering.
    rate_est: f64,
    /// How far the newest floors' own slope reads from the estimate, a fraction.
    reading_gap: f64,
    /// Time from the middle of those floors to the newest, s.
    reading_age: f64,
    /// Ring entries since the newest detected latency step, the rate estimate's baseline.
    since_step: u32,
    /// Cumulative ∫(rate − rate_est) dt: how far the line has steered, ns.
    steer_ns: f64,
    /// Cumulative ∫ rate_est dt, ns: with `steer_ns`, how far the line has moved from
    /// nominal.
    est_ns: f64,
    /// Seconds since the line opened (from the opening fit's centroid).
    elapsed_s: f64,
    anchor: Anchor,
    /// The opening anchor still takes its evidence from the first refresh.
    anchor_pending: bool,
    quiet_run: u32,
    loud_run: u32,
    mode: LineMode,
    /// Steering at the newest quiet bucket, where a run of unquiet ones is measured from.
    quiet_steer: f64,
    /// Largest |steering − quiet_steer| of the current unquiet run.
    episode: f64,
    /// Summed episodes that ended.
    glided: f64,
    dropped: u32,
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
        // Sub-bucket floors keep their frame as a 32-bit offset into their bucket.
        if !(bucket_frames.is_finite() && bucket_frames >= 1.0 && bucket_frames < u32::MAX as f64) {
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
        if !(c.rate_tau_s.is_finite() && c.rate_tau_s >= c.bucket_s) {
            return Err(CaptureLineError::RateTau);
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
        // Where the linear steer e/τ meets the braking curve √(2·brake·e).
        let linear_ns = 2.0 * brake * tau * tau * 1e9;
        let nominal_ns = 1e9 / c.sample_rate_hz;
        let bucket_s = bucket_frames * nominal_ns * 1e-9;
        Ok(Self {
            nominal_ns,
            bucket_frames: bucket_frames as u64,
            bucket_s,
            open_n: open_n as usize,
            window_n: window_n as usize,
            // Two windows: by then nothing of the window's evidence is left to carry over.
            max_gap_buckets: 2 * window_n as u64,
            slew,
            brake,
            steer_tau: tau,
            rate_gain: bucket_s / c.rate_tau_s,
            linear_ns,
            // A rate error δ costs the slew-limited line a lag of about δ² / (2 · slew)
            // to take out; it stays inside the linear region while δ ≤ √(2 · slew · linear).
            absorb_rate: (2.0 * slew * linear_ns * 1e-9).sqrt(),
            max_rate: c.max_rate_ppm * 1e-6,
            base: None,
            bucket: None,
            gather: Gather::new(),
            line: None,
            rate_est: 0.0,
            reading_gap: 0.0,
            reading_age: 0.0,
            since_step: 0,
            steer_ns: 0.0,
            est_ns: 0.0,
            elapsed_s: 0.0,
            anchor: Anchor::default(),
            anchor_pending: false,
            quiet_run: 0,
            loud_run: 0,
            mode: LineMode::Opening,
            quiet_steer: 0.0,
            episode: 0.0,
            glided: 0.0,
            dropped: 0,
            ring: [Entry::default(); MAX_WINDOW_BUCKETS],
            ring_head: 0,
            ring_len: 0,
            figures: None,
        })
    }

    /// Forgets everything: the sample count is no longer continuous with what was seen
    /// (an overrun, a count jump, a reopened device). Gathering starts again. The caller
    /// calls this on every discontinuity it knows of; the line cannot tell a count jump
    /// within [`max_gap_s`](Self::max_gap_s) from a stalled callback.
    pub fn reset(&mut self) {
        self.base = None;
        self.bucket = None;
        self.gather.clear();
        self.line = None;
        self.rate_est = 0.0;
        self.reading_gap = 0.0;
        self.reading_age = 0.0;
        self.since_step = 0;
        self.anchor_pending = false;
        self.steer_ns = 0.0;
        self.est_ns = 0.0;
        self.quiet_run = 0;
        self.loud_run = 0;
        self.mode = LineMode::Opening;
        self.quiet_steer = 0.0;
        self.episode = 0.0;
        self.glided = 0.0;
        self.dropped = 0;
        self.ring_head = 0;
        self.ring_len = 0;
        self.figures = None;
    }

    /// Seconds of nominal audio a frame may be ahead of, or behind, the bucket being
    /// filled; beyond that it is taken as a discontinuity, as [`reset`](Self::reset), and
    /// gathering starts again from it. Two windows: a callback stalled longer has left no
    /// evidence in the window to carry the line over the gap.
    pub fn max_gap_s(&self) -> f64 {
        self.max_gap_buckets as f64 * self.bucket_s
    }

    /// One block: its first frame's running sample index and the host time at callback
    /// entry on a monotonic clock, ns. Called once per block in frame order. A frame before
    /// the bucket being filled is ignored and counted in [`LineFigures::dropped`]; one more
    /// than [`max_gap_s`](Self::max_gap_s) away from it either way restarts gathering.
    pub fn observe(&mut self, frame: u64, wake_ns: i64) {
        let bf = self.bucket_frames;
        if let (Some(b), Some((base_frame, _))) = (self.bucket, self.base) {
            // The bucket's first frame: base plus whole buckets up to a frame once seen.
            let start = base_frame + b.index * bf;
            let gap = self.max_gap_buckets * bf;
            let far = match frame.checked_sub(start) {
                Some(ahead) => ahead / bf > self.max_gap_buckets,
                None => start - frame > gap,
            };
            if far {
                self.reset();
            } else if frame < start {
                self.dropped = self.dropped.saturating_add(1);
                return;
            }
        }
        let (base_frame, base_ns) = *self.base.get_or_insert((frame, wake_ns));
        let Some(since) = frame.checked_sub(base_frame) else {
            self.dropped = self.dropped.saturating_add(1);
            return;
        };
        let index = since / bf;
        if let Some(b) = self.bucket
            && index > b.index
        {
            self.close(b, frame);
            self.bucket = None;
        }
        let res = match &self.line {
            Some(line) => line.residual(frame, wake_ns, self.nominal_ns),
            None => wake_ns.wrapping_sub(base_ns) as f64 - since as f64 * self.nominal_ns,
        };
        if self.line.is_none() {
            if self.bucket.is_none() {
                self.gather.begin(base_frame + index * bf, res);
            }
            let within = since % bf;
            // `within` < bf < 2³², so the product fits.
            let sub = (within * OPEN_SUBS as u64 / bf) as usize;
            self.gather.offer(sub, within as u32, res);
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
        b.count = b.count.saturating_add(1);
        b.sum_res += res;
    }

    /// Host time at which frame `frame` was captured (plus the host's least latency), ns.
    /// `None` until the opening fit exists, and for a frame before the bucket being filled:
    /// the line's rate changes at each bucket boundary, and the line as it is now, carried
    /// back over earlier buckets, is not what stamped them.
    pub fn capture_ns(&self, frame: u64) -> Option<i64> {
        let line = self.line.as_ref()?;
        if frame < line.frame {
            return None;
        }
        let off = line.offset(frame, self.nominal_ns).round();
        Some(line.ns.saturating_add(off as i64))
    }

    /// [`LineFigures::uncertainty_ns`] carried to frame `frame`, ns. The newest floor may
    /// lie anywhere in the newest closed bucket, so the time Δt is counted from that
    /// bucket's start. Over it the error grows by the line's own steering rate, by the rate
    /// uncertainty, by what a crystal at the slew limit can have changed since the middle
    /// of the floors the newest rate reading rests on, and by what it can change from
    /// here, ½ · slew · Δt². A stalled callback closes no buckets, so this is the figure
    /// that shows the line going stale. `None` where [`capture_ns`](Self::capture_ns) is.
    pub fn uncertainty_at(&self, frame: u64) -> Option<f64> {
        let line = self.line.as_ref()?;
        let f = self.figures?;
        let since = frame.checked_sub(line.frame)?;
        let dt = since as f64 * self.nominal_ns * 1e-9 + self.bucket_s;
        let rate = f.rate_uncertainty_ppm * 1e-6
            + self.slew * self.reading_age
            + (line.rate - self.rate_est).abs();
        Some(f.uncertainty_ns + (rate * dt + 0.5 * self.slew * dt * dt) * 1e9)
    }

    /// Where the line stands, as of the newest closed bucket.
    pub fn state(&self) -> CaptureLineState {
        match self.figures {
            // Drops are counted as they come, between the figures' bucket closes.
            Some(f) => CaptureLineState::Tracking(LineFigures {
                dropped: self.dropped,
                ..f
            }),
            None => CaptureLineState::Gathering {
                buckets: self.gather.len(),
                needed: self.open_n,
                dropped: self.dropped,
            },
        }
    }

    /// Closes bucket `b`; `pivot` is the first frame of the next one, where a changed rate
    /// takes effect (blocks before it were stamped on the old rate, so the line stays
    /// continuous there).
    fn close(&mut self, b: Bucket, pivot: u64) {
        match self.line {
            None => {
                self.gather.commit();
                if self.gather.len() < self.open_n {
                    return;
                }
                let o = self.gather.opening(self.nominal_ns, self.max_rate);
                if o.moved > (STEP_SPREADS * o.spread).max(self.linear_ns) {
                    // A step among the floors: an opening through them would take it as
                    // rate. Drop the oldest and gather on.
                    self.gather.slide();
                    return;
                }
                let cover = RATE_COVER * o.fit.slope_se / self.nominal_ns;
                if (cover.is_nan() || cover > self.absorb_rate)
                    && self.gather.len() < MAX_OPEN_BUCKETS
                {
                    return;
                }
                self.open_line(pivot, o.fit);
            }
            Some(line) => {
                let mean_lateness = b.sum_res / f64::from(b.count) - b.floor_res;
                self.track(line, &b, pivot, mean_lateness);
            }
        }
    }
}

/// Robust scatter of a sequence from its consecutive differences: 1.4826 · median |Δ| / √2,
/// the standard deviation for normal scatter, blind to a single step or a slow trend.
/// `scratch` holds at least `z.len()` values.
fn robust_spread(z: &[f64], scratch: &mut [f64]) -> f64 {
    let nd = z.len().saturating_sub(1);
    if nd == 0 {
        return 0.0;
    }
    let d = &mut scratch[..nd];
    for (i, w) in z.windows(2).enumerate() {
        d[i] = (w[1] - w[0]).abs();
    }
    let (_, m, _) = d.select_nth_unstable_by(nd / 2, f64::total_cmp);
    1.4826 * *m / std::f64::consts::SQRT_2
}

#[cfg(test)]
mod tests;
