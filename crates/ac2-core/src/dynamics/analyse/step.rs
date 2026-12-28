//! One step of one input, analysed a slice at a time once its rest is over, and a level's
//! rows, finished once its last step is (attack, settle and overshoot refer to the level's
//! settled burst).

use num_complex::Complex64;

use super::dsp::{
    Boxcar, CARRIER_PERIODS, HARMONICS, HannBank, Mixers, Signal, butterworth_lowpass_8,
    carries_carrier, cascade, centred_at, noise_reach,
};
use super::times::{GrTrace, first_at_most, last_at_least};
use crate::dynamics::{
    Edge, EnvelopePoint, Overshoot, Reading, StepRow, Thump, Time, WindowHarmonics,
};
use crate::weighting::Biquad;

/// Envelope points are a quarter period apart for this long after each edge (and before the
/// burst), then log-spaced.
pub const ENVELOPE_LINEAR_SECONDS: f64 = 0.050;

/// Log-spaced envelope points per decade.
pub const ENVELOPE_POINTS_PER_DECADE: f64 = 48.0;

/// The most envelope points one step can hold (both edges) at sample rate `fs` and carrier
/// period `period` samples, for a burst of `burst` and a rest of `rest` seconds: a quarter
/// period apart for the linear stretch on either side of the start and after the end, then
/// log-spaced to the burst's and the rest's end. What a reply of one step's envelopes is
/// sized for.
pub fn max_envelope_points(fs: f64, period: u32, burst: f64, rest: f64) -> usize {
    let q = f64::from(period) / 4.0;
    let linear = (ENVELOPE_LINEAR_SECONDS * fs / q).ceil() + 1.0;
    let log = |span: f64| {
        (ENVELOPE_POINTS_PER_DECADE * (span / ENVELOPE_LINEAR_SECONDS).log10().max(0.0)).ceil()
            + 1.0
    };
    (3.0 * linear + log(burst) + log(rest)) as usize
}

/// The rest is read up to this long before the next burst, s (half a period where that is longer).
/// Converters ring ahead of a step, for tens of samples whatever the carrier, and an input
/// lies up to half a sample off the reference: a period that ends at the burst's first sample
/// holds some of a burst tens of dB louder than the pilot, unequally in the two.
const DRIFT_GUARD_SECONDS: f64 = 0.010;

/// The harmonic window at the start of a burst, s.
pub const ATTACK_WINDOW_SECONDS: f64 = 0.050;

/// The harmonic window after a burst, s.
pub const RELEASE_WINDOW_SECONDS: f64 = 1.0;

/// The harmonic window at the end of a rest, s.
pub const REST_WINDOW_SECONDS: f64 = 1.0;

/// A harmonic or thump reading counts only this far above its floor, dB.
pub const FLOOR_MARGIN_DB: f64 = 6.0;

/// Harmonics below this re the fundamental, dB, are rounding of f32 audio, whatever the
/// leakage floor says: a steady fundamental has no leakage, so its floor alone would let
/// rounding noise read as distortion.
pub const ARITHMETIC_FLOOR_DB: f64 = -120.0;

/// An input whose carrier is this far below what the burst would give at the baseline gain,
/// dB, is silent: what is left there is the rounding of f32 audio (as a harmonic this far
/// under its fundamental is), and a ratio of it is no gain.
const SILENT_DB: f64 = ARITHMETIC_FLOOR_DB;

/// Thump is read over this long after each edge, s.
pub const THUMP_WINDOW_SECONDS: f64 = 0.200;

/// Corner of the thump low-pass, Hz.
pub const THUMP_CORNER_HZ: f64 = 200.0;

/// Lowest carrier thump is read at, Hz. The 8th-order low-pass leaves a 1 kHz carrier
/// 112 dB down; a typed 1 kHz snaps to a period up to two samples off at 44.1 kHz with a
/// peak onset (955 Hz), which the filter still leaves 108 dB down.
pub const THUMP_MIN_CARRIER_HZ: f64 = 950.0;

/// Thump is printed only where the edge's time constant is at least this many carrier
/// periods. The floor is the reference pushed through the gain the one-period envelope
/// reads, and that envelope cannot follow a gain change much shorter than a period: under
/// it the floor under-reads and an ideal, thump-free limiter reads above it. A peak onset is
/// the worst case (the detector sees the whole step at once): at 1 kHz an ideal limiter
/// whose attack measures 3.5 periods still reads 3.1 dB over its floor, at 4.5 periods
/// 2.5 dB, so from 4 periods on every ideal edge stays at least 3 dB inside the 6 dB
/// margin. Pinned by `tests::slow_thump_gate_is_the_smallest_safe_whole_period_count`.
pub const THUMP_MIN_PERIODS: u32 = 4;

/// A burst is settled when its gain moved less than this over its last 10 %, dB.
pub const SETTLED_DB: f64 = 0.05;

/// Attack and release time-constant fractions of the gain reduction (in dB).
const TAU_RISE: f64 = 0.63;
const TAU_FALL: f64 = 0.37;

/// A level's settled gain reduction under this reads "no gain reduction", dB.
pub const MIN_GR_DB: f64 = 1.0;

/// The 2 dB columns need at least this much settled gain reduction, dB.
pub const MIN_GR_2DB_DB: f64 = 3.0;

/// Where a step lies, absolute samples.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bounds {
    /// The burst's first sample.
    pub(super) s: u64,
    /// The rest's first sample.
    pub(super) e: u64,
    /// The sample after the rest.
    pub(super) end: u64,
}

impl Bounds {
    pub(super) fn burst_len(&self) -> u64 {
        self.e - self.s
    }

    /// Samples of the last 10 % of the burst (at least one).
    fn tail(&self) -> u64 {
        self.burst_len().div_ceil(10).max(1)
    }

    /// The sample after the settled harmonics' last centre, at carrier period `p`. The floor's
    /// reconstruction, a one-period average, holds some of the burst's end over its last half
    /// period: a window that reaches it reads a floor the input does not have. Those centres are
    /// left out where the last 10 % holds others (bursts over 25 periods).
    fn settled_end(&self, p: u64) -> u64 {
        let reach = 2 * p + p / 2;
        self.e - if self.tail() > reach { reach } else { 0 }
    }
}

/// What a step's analysis needs to know of the run.
#[derive(Debug)]
pub(super) struct Ctx<'a> {
    pub(super) mx: &'a Mixers,
    pub(super) fs: f64,
    pub(super) carrier_hz: f64,
}

impl Ctx<'_> {
    fn p(&self) -> u64 {
        self.mx.period() as u64
    }

    fn secs(&self, s: f64) -> u64 {
        (s * self.fs).round() as u64
    }

    /// Samples before the burst the analysis starts at: the envelope's 50 ms and the thump
    /// filter's settling (its slowest pole pair rings with τ ≈ Q/(π·200 Hz) ≈ 4 ms).
    pub(super) fn pre(&self) -> u64 {
        self.secs(2.0 * ENVELOPE_LINEAR_SECONDS)
    }

    /// Where the readings of the rest end: [`DRIFT_GUARD_SECONDS`] before the next burst.
    fn rest_end(&self, b: Bounds) -> u64 {
        b.end - self.secs(DRIFT_GUARD_SECONDS).max(self.p() / 2)
    }

    /// The sample after the last centre whose one-period average ends by [`Self::rest_end`].
    fn rest_to(&self, b: Bounds) -> u64 {
        self.rest_end(b).saturating_sub(self.p() / 2)
    }

    /// Samples beyond `[lo, hi)` the per-sample passes read on either side: the Hann's two
    /// periods, the boxcar's half period, and one more for the boxcar under the Hann's edge.
    pub(super) fn margin(&self) -> u64 {
        let p = self.p();
        2 * p + 1 + p / 2 + 1
    }
}

/// A window whose harmonics nothing can be said of.
const NO_HARMONICS: WindowHarmonics = WindowHarmonics {
    h: [Reading::CantTell; HARMONICS],
    thd: Reading::CantTell,
};

const NO_THUMP: Thump = Thump {
    peak: Reading::CantTell,
    rms: Reading::CantTell,
};

/// One sample's powers re the fundamental's.
#[derive(Debug, Clone, Copy)]
struct Powers {
    h: [f64; HARMONICS],
    leak: [f64; HARMONICS],
    noise: [f64; HARMONICS],
}

/// One harmonic window's sums of [`Powers`].
#[derive(Debug, Clone, Copy, Default)]
struct HarmonicSums {
    h: [f64; HARMONICS],
    /// What the moving fundamental leaks into each harmonic.
    leak: [f64; HARMONICS],
    /// The input's noise halfway above each harmonic.
    noise: [f64; HARMONICS],
    n: u64,
}

impl HarmonicSums {
    fn add(&mut self, s: &Powers) {
        for k in 0..HARMONICS {
            self.h[k] += s.h[k];
            self.leak[k] += s.leak[k];
            self.noise[k] += s.noise[k];
        }
        self.n += 1;
    }

    /// The window's reading, of carrier period `p` samples. A harmonic's floor is the leakage
    /// and the noise together, the noise being the mean of what lies on either side of it
    /// (under the second harmonic lies the fundamental, whose sidebands are not noise). The
    /// few samples a short window or an envelope point averages can put noise far over its
    /// own estimate: what noise reaches there ([`noise_reach`]) can't be told from it.
    ///
    /// Harmonics that together outweigh the fundamental are not its distortion (a sine
    /// clipped to a square wave has −8 dB of H2 to H5): the carrier is missing from part of
    /// the window, and the window can't tell.
    fn reading(&self, p: u64) -> WindowHarmonics {
        if self.n == 0 {
            return NO_HARMONICS;
        }
        let n = self.n as f64;
        // Powers under a 4-period Hann are independent about two periods apart.
        let own = 1.0 + (n - 1.0) / (2 * p) as f64;
        let all = HARMONICS as f64;
        let floor: [f64; HARMONICS] = std::array::from_fn(|k| {
            self.leak[k] + (self.noise[k.saturating_sub(1)] + self.noise[k]) / 2.0
        });
        let noise = self.noise.iter().sum::<f64>() / all;
        // `count` harmonics of power `h` together.
        let read = |h: f64, floor: f64, leak: f64, count: f64| {
            if h < floor * 10f64.powf(FLOOR_MARGIN_DB / 10.0) {
                Reading::BelowFloor
            } else if h < leak + count * noise * noise_reach(count * own, all * own) {
                Reading::CantTell
            } else {
                Reading::Db(10.0 * (h / n).log10())
            }
        };
        let thd = read(
            self.h.iter().sum(),
            floor.iter().sum(),
            self.leak.iter().sum(),
            all,
        );
        if matches!(thd, Reading::Db(v) if v >= 0.0) {
            return NO_HARMONICS;
        }
        WindowHarmonics {
            h: std::array::from_fn(|k| read(self.h[k], floor[k], self.leak[k], 1.0)),
            thd,
        }
    }
}

/// An envelope point's harmonics and their total, dB (NaN: no reading): a window of the one
/// sample, read as a row's window is.
fn point_levels(s: &Powers, p: u64) -> ([f32; HARMONICS], f32) {
    // At a single sample harmonics can outweigh the fundamental and still be under their
    // floor together: none is its distortion then either.
    if s.h.iter().sum::<f64>() >= 1.0 {
        return ([f32::NAN; HARMONICS], f32::NAN);
    }
    let mut one = HarmonicSums::default();
    one.add(s);
    let read = one.reading(p);
    let db = |r: Reading| match r {
        Reading::Db(v) => v as f32,
        Reading::BelowFloor | Reading::CantTell => f32::NAN,
    };
    (read.h.map(db), db(read.thd))
}

/// What one step of one input leaves for its level's rows.
#[derive(Debug, Clone)]
pub(super) struct Partial {
    pub(super) bounds: Bounds,
    /// `None`: no signal at the burst's end.
    pub(super) gr_end: Option<f64>,
    pub(super) settled: bool,
    attack: GrTrace,
    /// Largest |y| in the burst and when (s from its first sample); the same over its last
    /// 10 %; and the reference's two.
    y_peak: (f64, f64),
    y_tail_peak: f64,
    r_peak: f64,
    r_tail_peak: f64,
    release_tau: Time,
    recovery_2db: Time,
    recovery_0_5db: Time,
    harmonics: [WindowHarmonics; 4],
    thump: [Thump; 2],
    /// `None`: no signal at the rest's end.
    drift: Option<f64>,
    pub(super) envelope: Vec<EnvelopePoint>,
    /// Thump peak and RMS over their floors per edge, dB, before any gate.
    #[cfg(test)]
    pub(super) thump_excess: [[f64; 2]; 2],
}

impl Partial {
    /// A step of an input that carried nothing at the pilot: there is no gain to read.
    pub(super) fn silent(bounds: Bounds) -> Self {
        Self {
            bounds,
            gr_end: None,
            settled: false,
            attack: GrTrace::default(),
            y_peak: (0.0, 0.0),
            y_tail_peak: 0.0,
            r_peak: 0.0,
            r_tail_peak: 0.0,
            release_tau: Time::CantTell,
            recovery_2db: Time::CantTell,
            recovery_0_5db: Time::CantTell,
            harmonics: [NO_HARMONICS; 4],
            thump: [NO_THUMP; 2],
            drift: None,
            envelope: Vec::new(),
            #[cfg(test)]
            thump_excess: [[f64::NAN; 2]; 2],
        }
    }
}

/// Level of `y` re `r`, dB.
fn re_db(y: f64, r: f64) -> f64 {
    20.0 * (y / r).log10()
}

/// The envelope points of a step: `(sample, edge, seconds from the edge)`.
///
/// The rest's points stop where their one-period average would reach the next burst's guard.
fn envelope_points(b: Bounds, ctx: &Ctx<'_>) -> Vec<(u64, Edge, f64)> {
    let q = ctx.p() as f64 / 4.0;
    let lin = ENVELOPE_LINEAR_SECONDS * ctx.fs;
    let mut out = Vec::new();
    let mut run = |edge: Edge, origin: u64, first_j: i64, end: u64| {
        let mut last: Option<i64> = None;
        let mut push = |off: i64, out: &mut Vec<(u64, Edge, f64)>| -> bool {
            let u = origin as i64 + off;
            if u < 0 || u as u64 >= end {
                return false;
            }
            if last.is_none_or(|l| off > l) {
                out.push((u as u64, edge, off as f64 / ctx.fs));
                last = Some(off);
            }
            true
        };
        let mut j = first_j;
        loop {
            let off = (j as f64 * q).round();
            if off >= lin || !push(off as i64, &mut out) {
                break;
            }
            j += 1;
        }
        let mut m = 0;
        loop {
            let off = (ENVELOPE_LINEAR_SECONDS
                * 10f64.powf(f64::from(m) / ENVELOPE_POINTS_PER_DECADE)
                * ctx.fs)
                .round();
            if !push(off as i64, &mut out) {
                break;
            }
            m += 1;
        }
    };
    run(Edge::Start, b.s, -((lin / q).floor() as i64), b.e);
    run(Edge::End, b.e - 1, 1, ctx.rest_to(b));
    out
}

/// Where a [`StepJob`] is: its passes in order, each at its next sample.
#[derive(Debug, Clone, Copy)]
enum Stage {
    /// The fundamental's envelopes, at offset `i` from `a0`.
    Envelope(usize),
    /// The harmonics, at sample `u`.
    Harmonics(u64),
    /// The thump low-pass, at sample `u`.
    Thump(u64),
    /// The raw waveforms' peaks, at sample `u`.
    Peaks(u64),
}

/// The analysis of one step of one input, run a bounded number of samples at a time
/// ([`StepJob::run`]): every pass is a sliding sum or a filter whose state lives here, so
/// stopping between samples and resuming changes no arithmetic, and the result is the same
/// however the work is cut. `r` and `y` (the input, already shifted by its whole delay) must
/// hold `[s − pre − margin − P/2, end + margin + P/2]` until the job is done.
#[derive(Debug)]
pub(super) struct StepJob {
    b: Bounds,
    g0: f64,
    /// Carrier amplitude under which the input is silent ([`SILENT_DB`]).
    silent: f64,
    /// The last silent sample the harmonic pass has seen, looking its window ahead.
    silent_at: Option<u64>,
    lo: u64,
    hi: u64,
    a0: u64,
    n: usize,
    stage: Stage,
    r_amp: Vec<f32>,
    y_amp: Vec<f32>,
    gr: Vec<f32>,
    rec: Vec<f32>,
    rb: Boxcar,
    yb: Boxcar,
    points: Vec<(u64, Edge, f64)>,
    next_point: usize,
    windows: [(u64, u64); 4],
    /// The output's and the reconstructed fundamental's harmonic banks, once pass 2 starts.
    banks: Option<(HannBank, HannBank)>,
    envelope: Vec<EnvelopePoint>,
    sums: [HarmonicSums; 4],
    lp_y: [Biquad; 4],
    lp_f: [Biquad; 4],
    /// Per edge: peak and sum of squares of the output, then of the floor.
    th: [[f64; 4]; 2],
    thump_len: u64,
    thump_end: u64,
    /// Largest |y| in the burst and its sample offset, over the burst's last stretch, and
    /// the reference's two.
    y_peak: f64,
    y_at: u64,
    y_tail: f64,
    r_peak: f64,
    r_tail: f64,
}

impl StepJob {
    pub(super) fn new(ctx: &Ctx<'_>, r: Signal<'_>, y: Signal<'_>, g0: f64, b: Bounds) -> Self {
        let h = ctx.p() / 2;
        let lo = b.s - ctx.pre();
        let hi = b.end;
        let a0 = lo - ctx.margin() + h;
        let a1 = hi + ctx.margin() - h;
        let n = (a1 - a0) as usize;
        let tail = b.tail();
        let thump_len = ctx.secs(THUMP_WINDOW_SECONDS);
        Self {
            b,
            g0,
            silent: centred_at(r, b.s + b.burst_len() / 2, ctx.mx).norm()
                * 10f64.powf((g0 + SILENT_DB) / 20.0),
            silent_at: None,
            lo,
            hi,
            a0,
            n,
            stage: Stage::Envelope(0),
            r_amp: vec![0f32; n],
            y_amp: vec![0f32; n],
            gr: vec![0f32; n],
            rec: vec![0f32; n],
            rb: Boxcar::new(r, ctx.mx, a0),
            yb: Boxcar::new(y, ctx.mx, a0),
            points: envelope_points(b, ctx),
            next_point: 0,
            windows: [
                (b.s, (b.s + ctx.secs(ATTACK_WINDOW_SECONDS)).min(b.e)),
                (b.e - tail, b.settled_end(ctx.p())),
                (b.e, (b.e + ctx.secs(RELEASE_WINDOW_SECONDS)).min(b.end)),
                (
                    b.end.saturating_sub(ctx.secs(REST_WINDOW_SECONDS)).max(b.e),
                    b.end,
                ),
            ],
            banks: None,
            envelope: Vec::new(),
            sums: [HarmonicSums::default(); 4],
            lp_y: butterworth_lowpass_8(THUMP_CORNER_HZ, ctx.fs),
            lp_f: butterworth_lowpass_8(THUMP_CORNER_HZ, ctx.fs),
            th: [[0f64; 4]; 2],
            thump_len,
            thump_end: (b.e + thump_len).min(hi),
            y_peak: 0.0,
            y_at: 0,
            y_tail: 0.0,
            r_peak: 0.0,
            r_tail: 0.0,
        }
    }

    fn at(&self, u: u64) -> usize {
        (u - self.a0) as usize
    }

    /// Where pass 2 starts: the first envelope point, which lies before the burst.
    fn first(&self) -> u64 {
        self.points.first().map_or(self.b.s, |q| q.0).min(self.b.s)
    }

    /// Runs up to `budget` samples of the passes, taking what it used from `budget`; the
    /// step's partial once the last pass is done.
    pub(super) fn run(
        &mut self,
        ctx: &Ctx<'_>,
        r: Signal<'_>,
        y: Signal<'_>,
        budget: &mut u64,
    ) -> Option<Partial> {
        loop {
            if *budget == 0 {
                return None;
            }
            match self.stage {
                Stage::Envelope(i0) => {
                    let end = self
                        .n
                        .min(i0.saturating_add(usize::try_from(*budget).unwrap_or(usize::MAX)));
                    self.envelope_pass(ctx, r, y, i0, end);
                    *budget -= (end - i0) as u64;
                    self.stage = if end == self.n {
                        let first = self.first();
                        let rec = Signal {
                            x: &self.rec,
                            abs0: self.a0,
                        };
                        self.banks = Some((
                            HannBank::new(y, ctx.mx, first),
                            HannBank::new(rec, ctx.mx, first),
                        ));
                        Stage::Harmonics(first)
                    } else {
                        Stage::Envelope(end)
                    };
                }
                Stage::Harmonics(u0) => {
                    let end = self.hi.min(u0.saturating_add(*budget));
                    self.harmonic_pass(ctx, y, u0, end);
                    *budget -= end - u0;
                    self.stage = if end == self.hi {
                        self.banks = None;
                        Stage::Thump(self.lo)
                    } else {
                        Stage::Harmonics(end)
                    };
                }
                Stage::Thump(u0) => {
                    let end = self.thump_end.max(u0).min(u0.saturating_add(*budget));
                    self.thump_pass(r, y, u0, end);
                    *budget -= end - u0;
                    self.stage = if end >= self.thump_end {
                        Stage::Peaks(self.b.s)
                    } else {
                        Stage::Thump(end)
                    };
                }
                Stage::Peaks(u0) => {
                    let end = self.b.e.min(u0.saturating_add(*budget));
                    self.peak_pass(ctx, r, y, u0, end);
                    *budget -= end - u0;
                    if end == self.b.e {
                        return Some(self.finish(ctx, r, y));
                    }
                    self.stage = Stage::Peaks(end);
                }
            }
        }
    }

    /// Pass 1: the fundamental's envelopes, gain reduction, and the reconstructed
    /// fundamental the harmonic floor is read from.
    fn envelope_pass(&mut self, ctx: &Ctx<'_>, r: Signal<'_>, y: Signal<'_>, i0: usize, i1: usize) {
        let mx = ctx.mx;
        for i in i0..i1 {
            let u = self.a0 + i as u64;
            let (rc, yc) = (self.rb.value(r, mx), self.yb.value(y, mx));
            self.r_amp[i] = rc.norm() as f32;
            self.y_amp[i] = yc.norm() as f32;
            self.gr[i] = if yc.norm() < self.silent {
                f32::NAN
            } else {
                (-(re_db(yc.norm(), rc.norm()) - self.g0)) as f32
            };
            self.rec[i] = (yc * mx.carrier(u).conj()).re as f32;
            if i + 1 < self.n {
                self.rb.advance(r, mx);
                self.yb.advance(y, mx);
            }
        }
    }

    /// Pass 2: harmonics over the windows and at the envelope points, blind wherever the
    /// 4-period window holds an edge and for 4 periods after it; a silent stretch has two
    /// edges of its own, half a period inside where its one-period average is silent.
    fn harmonic_pass(&mut self, ctx: &Ctx<'_>, y: Signal<'_>, u0: u64, u1: u64) {
        let p = ctx.p();
        let b = self.b;
        let edges = [b.s, b.e, b.end];
        let blind = |u: u64| edges.iter().any(|&x| u + 2 * p >= x && u <= x + 4 * p);
        let arith = 10f64.powf(ARITHMETIC_FLOOR_DB / 10.0);
        let rec = Signal {
            x: &self.rec,
            abs0: self.a0,
        };
        let first = self.first();
        let Some((hy, hf)) = self.banks.as_mut() else {
            return;
        };
        let (y_amp, a0, silent) = (&self.y_amp, self.a0, self.silent);
        let ahead = 2 * p + p / 2;
        let is_silent = |u: u64| {
            y_amp
                .get((u - a0) as usize)
                .is_some_and(|&v| f64::from(v) < silent)
        };
        if u0 == first {
            self.silent_at = (u0.saturating_sub(4 * p).max(a0)..u0 + ahead)
                .rev()
                .find(|&u| is_silent(u));
        }
        for u in u0..u1 {
            if is_silent(u + ahead) {
                self.silent_at = Some(u + ahead);
            }
            let point = self
                .points
                .get(self.next_point)
                .filter(|q| q.0 == u)
                .copied();
            if point.is_some() {
                self.next_point += 1;
            }
            let mut in_window = [false; 4];
            for (w, f) in in_window.iter_mut().enumerate() {
                *f = u >= self.windows[w].0 && u < self.windows[w].1;
            }
            let y1 = f64::from(self.y_amp[(u - self.a0) as usize]).powi(2);
            let (mut h_db, mut thd_db) = ([f32::NAN; HARMONICS], f32::NAN);
            if (point.is_some() || in_window.contains(&true))
                && !blind(u)
                && self.silent_at.is_none_or(|x| x + 4 * p < u)
            {
                let (yk, fk) = (hy.value(ctx.mx), hf.value(ctx.mx));
                let (yh, fh) = (hy.between(ctx.mx), hf.between(ctx.mx));
                let powers = Powers {
                    h: yk.map(|v| v * v / y1),
                    leak: fk.map(|v| (v * v / y1).max(arith)),
                    // A moving fundamental's sidebands reach halfway too. The reconstruction
                    // takes them out, but near an edge ahead it holds some of that edge
                    // itself, and adds what the input has not.
                    noise: std::array::from_fn(|k| {
                        yh[k].norm_sqr().min((yh[k] - fh[k]).norm_sqr()) / y1
                    }),
                };
                for w in (0..4).filter(|&w| in_window[w]) {
                    self.sums[w].add(&powers);
                }
                if point.is_some() {
                    (h_db, thd_db) = point_levels(&powers, p);
                }
            }
            if let Some(q) = point {
                self.envelope.push(EnvelopePoint {
                    edge: q.1,
                    t: q.2,
                    gr_db: self.gr[(u - self.a0) as usize],
                    h_db,
                    thd_db,
                });
            }
            if u + 1 < self.hi {
                hy.advance(y, ctx.mx);
                hf.advance(rec, ctx.mx);
            }
        }
    }

    /// Thump: the output and the floor (the reference through the gain the envelope reads)
    /// through the same low-pass, run from before the burst so the filters have settled.
    fn thump_pass(&mut self, r: Signal<'_>, y: Signal<'_>, u0: u64, u1: u64) {
        let starts = [self.b.s, self.b.e];
        for u in u0..u1 {
            let i = self.at(u);
            let ratio = f64::from(self.y_amp[i]) / f64::from(self.r_amp[i]);
            let fy = cascade(&mut self.lp_y, y.get(u));
            let ff = cascade(
                &mut self.lp_f,
                r.get(u) * if ratio.is_finite() { ratio } else { 0.0 },
            );
            for (w, &st) in starts.iter().enumerate() {
                if u >= st && u < st + self.thump_len {
                    let th = &mut self.th[w];
                    th[0] = th[0].max(fy.abs());
                    th[1] += fy * fy;
                    th[2] = th[2].max(ff.abs());
                    th[3] += ff * ff;
                }
            }
        }
    }

    /// Peaks of the raw waveforms (an overshoot shorter than a period is averaged away in
    /// the envelope).
    fn peak_pass(&mut self, ctx: &Ctx<'_>, r: Signal<'_>, y: Signal<'_>, u0: u64, u1: u64) {
        let b = self.b;
        let tail_from = b.e - b.tail().max(ctx.p()).min(b.burst_len());
        for u in u0..u1 {
            let (yv, rv) = (y.get(u).abs(), r.get(u).abs());
            if yv > self.y_peak {
                self.y_peak = yv;
                self.y_at = u - b.s;
            }
            self.r_peak = self.r_peak.max(rv);
            if u >= tail_from {
                self.y_tail = self.y_tail.max(yv);
                self.r_tail = self.r_tail.max(rv);
            }
        }
    }

    /// Gain reduction over the last period of `[from, to)` as one window, dB (the exact
    /// one-period average); `None` where the input holds no carrier there.
    fn end_gr(
        &self,
        ctx: &Ctx<'_>,
        r: Signal<'_>,
        y: Signal<'_>,
        from: u64,
        to: u64,
    ) -> Option<f64> {
        let (p, h, mx) = (ctx.p(), ctx.p() / 2, ctx.mx);
        let first = (to - h).saturating_sub(CARRIER_PERIODS * p).max(from + h);
        if !carries_carrier(y, first, to - h, ctx.fs, mx) {
            return None;
        }
        let level = |x: Signal<'_>| {
            let z: Complex64 = (to - p..to).map(|v| mx.carrier(v) * x.get(v)).sum();
            z.norm() * 2.0 / p as f64
        };
        let y = level(y);
        (y >= self.silent).then(|| -(re_db(y, level(r)) - self.g0))
    }

    /// What the passes leave, read off: each a scan of the stored gain reduction or a
    /// single period.
    fn finish(&mut self, ctx: &Ctx<'_>, r: Signal<'_>, y: Signal<'_>) -> Partial {
        let p = ctx.p();
        let h = p / 2;
        let fs = ctx.fs;
        let b = self.b;
        let tail = b.tail();
        let (y_peak, th, thump_len) = (self.y_peak, self.th, self.thump_len);
        let thump = if ctx.carrier_hz < THUMP_MIN_CARRIER_HZ || y_peak <= 0.0 {
            [NO_THUMP; 2]
        } else {
            th.map(|t| {
                let n = thump_len as f64;
                let read = |v: f64, floor: f64| {
                    if v < floor * 10f64.powf(FLOOR_MARGIN_DB / 20.0) || v <= 0.0 {
                        Reading::BelowFloor
                    } else {
                        Reading::Db(20.0 * (v / y_peak).log10())
                    }
                };
                Thump {
                    peak: read(t[0], t[2]),
                    rms: read((t[1] / n).sqrt(), (t[3] / n).sqrt()),
                }
            })
        };

        let gr = &self.gr;
        let at = |u: u64| (u - self.a0) as usize;
        let gr_end = self.end_gr(ctx, r, y, b.s, b.e);
        // Settled: the gain over the burst's last 10 %, where the centred envelope lies
        // wholly inside the burst. A tail without a signal has no gain to settle at.
        let settle_from = (b.e - tail).max(b.s + p + 1);
        let settle_to = b.e.saturating_sub(h);
        let settled =
            gr_end.is_some() && settle_to > settle_from && settle_to - settle_from >= p && {
                let w = &gr[at(settle_from)..at(settle_to)];
                let q = (w.len() / 4).max(1);
                let mean =
                    |s: &[f32]| s.iter().map(|&v| f64::from(v)).sum::<f64>() / s.len() as f64;
                (mean(&w[..q]) - mean(&w[w.len() - q..])).abs() < SETTLED_DB
            };

        // The searches skip the first period plus one sample after each edge, where the
        // one-period envelope still holds the other side of the step.
        let a_from = b.s + p + 1;
        let attack = if settle_to > a_from {
            GrTrace::new(&gr[at(a_from)..at(settle_to)], a_from)
        } else {
            GrTrace::default()
        };
        let te = b.e - 1;
        let r_from = te + p + 1;
        let r_to = ctx.rest_to(b);
        let rest = if r_to > r_from {
            &gr[at(r_from)..at(r_to)]
        } else {
            &[][..]
        };
        let release_tau = gr_end.map_or(Time::CantTell, |g| {
            first_at_most(rest, TAU_FALL * g, r_from, te, fs)
        });
        let recovery_2db = last_at_least(rest, 2.0, r_from, te, fs);
        let recovery_0_5db = last_at_least(rest, 0.5, r_from, te, fs);
        let drift = self.end_gr(ctx, r, y, b.e, ctx.rest_end(b)).map(|g| -g);
        // Without its carrier a stretch has no harmonics either.
        let mut harmonics = self.sums.map(|s| s.reading(p));
        if gr_end.is_none() {
            harmonics[..3].fill(NO_HARMONICS);
        }
        if drift.is_none() {
            harmonics[3] = NO_HARMONICS;
        }

        Partial {
            bounds: b,
            gr_end,
            settled,
            attack,
            y_peak: (y_peak, self.y_at as f64 / fs),
            y_tail_peak: self.y_tail,
            r_peak: self.r_peak,
            r_tail_peak: self.r_tail,
            release_tau,
            recovery_2db,
            recovery_0_5db,
            harmonics,
            thump,
            drift,
            envelope: std::mem::take(&mut self.envelope),
            #[cfg(test)]
            thump_excess: th.map(|t| [20.0 * (t[0] / t[2]).log10(), 10.0 * (t[1] / t[3]).log10()]),
        }
    }
}

/// Whether thump after an edge whose gain moves with time constant `tau` can be told from
/// its floor.
fn thump_readable(tau: Time, min_seconds: f64) -> bool {
    match tau {
        Time::NoGainReduction => true,
        Time::Seconds(t) => t >= min_seconds,
        Time::WithinPeriod | Time::CantTell => false,
    }
}

/// The rows of one level from its steps' partials (one input), in play order.
pub(super) fn finish_level(
    parts: Vec<Partial>,
    fs: f64,
    period: u64,
) -> Vec<(StepRow, Vec<EnvelopePoint>)> {
    // The longest settled burst (the first of equals) sets the level's settled GR and peak.
    let settled = parts
        .iter()
        .filter(|q| q.settled)
        .fold(None::<&Partial>, |best, q| match best {
            Some(b) if b.bounds.burst_len() >= q.bounds.burst_len() => Some(b),
            _ => Some(q),
        });
    let gr_s = settled.and_then(|q| q.gr_end);
    let settled_peaks = settled.map(|q| (q.y_tail_peak, q.r_tail_peak));
    let min_thump = f64::from(THUMP_MIN_PERIODS) * period as f64 / fs;
    let thump_len = (THUMP_WINDOW_SECONDS * fs).round() as u64;
    let none = Time::NoGainReduction;
    let no_gr = gr_s.is_some_and(|g| g < MIN_GR_DB);
    parts
        .into_iter()
        .map(|q| {
            let b = q.bounds;
            // A burst that lost the signal by its end times nothing: what its envelope
            // crossed may be the signal going.
            let lost = q.gr_end.is_none();
            let (attack_tau, attack_2db, settle_0_5db) = match gr_s {
                _ if lost => (Time::CantTell, Time::CantTell, Time::CantTell),
                None => (Time::CantTell, Time::CantTell, Time::CantTell),
                Some(_) if no_gr => (none, none, none),
                Some(g) => (
                    q.attack.first_at_least(TAU_RISE * g, b.s, fs),
                    if g >= MIN_GR_2DB_DB {
                        q.attack.settles(g, 2.0, b.s, fs)
                    } else {
                        Time::CantTell
                    },
                    q.attack.settles(g, 0.5, b.s, fs),
                ),
            };
            let release_tau = match q.gr_end {
                None => Time::CantTell,
                Some(g) if no_gr || g < MIN_GR_DB => none,
                Some(_) => q.release_tau,
            };
            let recovery_2db = match gr_s {
                _ if lost => Time::CantTell,
                _ if no_gr => none,
                Some(g) if g >= MIN_GR_2DB_DB => q.recovery_2db,
                _ => Time::CantTell,
            };
            let recovery_0_5db = if lost {
                Time::CantTell
            } else if no_gr {
                none
            } else {
                q.recovery_0_5db
            };
            let overshoot = settled_peaks
                .filter(|_| !lost)
                .map(|(y_tail, r_tail)| Overshoot {
                    db: re_db(q.y_peak.0, y_tail),
                    at: q.y_peak.1,
                    reference_db: re_db(q.r_peak, r_tail),
                });
            // The floor follows a gain change only as fast as the one-period envelope: an
            // edge whose gain moves faster cannot be told from its floor. A burst shorter
            // than the thump window holds its end edge in the start edge's window too.
            let end_ok = thump_readable(release_tau, min_thump);
            let start_ok =
                thump_readable(attack_tau, min_thump) && (b.burst_len() >= thump_len || end_ok);
            let gate = |t: Thump, ok: bool| {
                if ok { t } else { NO_THUMP }
            };
            let row = StepRow {
                gr_end: q.gr_end,
                gr_settled: gr_s,
                settled: q.settled,
                attack_tau,
                attack_2db,
                settle_0_5db,
                overshoot,
                release_tau,
                recovery_2db,
                recovery_0_5db,
                harmonics: q.harmonics,
                thump: [gate(q.thump[0], start_ok), gate(q.thump[1], end_ok)],
                drift: q.drift,
            };
            (row, q.envelope)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four equal harmonics, three of them under their own floor but the four together above
    /// theirs: the point reads the total the row's window reads, not the one that is left.
    #[test]
    fn a_points_thd_is_its_windows() {
        let h = [1e-6; HARMONICS];
        let powers = |h, leak| Powers {
            h,
            leak,
            noise: [0.0; HARMONICS],
        };
        let floor = [1e-9, 0.26e-6, 0.26e-6, 0.26e-6];
        let mut window = HarmonicSums::default();
        for _ in 0..100 {
            window.add(&powers(h, floor));
        }
        let row = window.reading(48);
        assert!(matches!(row.h[0], Reading::Db(_)));
        assert_eq!(row.h[1..], [Reading::BelowFloor; 3]);
        let Reading::Db(thd) = row.thd else {
            panic!("{row:?}")
        };
        assert!((thd - (10.0 * 4e-6f64.log10())).abs() < 1e-9, "{thd}");
        let (h_db, thd_db) = point_levels(&powers(h, floor), 48);
        assert!((h_db[0] + 60.0).abs() < 1e-3 && h_db[1..].iter().all(|v| v.is_nan()));
        assert!(
            (f64::from(thd_db) - thd).abs() < 1e-3,
            "point {thd_db} dB, row {thd} dB"
        );
        // Together under their floors, or more than the fundamental: no total.
        assert!(
            point_levels(&powers(h, [0.26e-6; HARMONICS]), 48)
                .1
                .is_nan()
        );
        assert!(
            point_levels(&powers([0.3; HARMONICS], floor), 48)
                .1
                .is_nan()
        );
        assert!(
            point_levels(&powers([0.3; HARMONICS], [0.2; HARMONICS]), 48)
                .1
                .is_nan()
        );
    }
}
