//! Simulated time only: a device of known rate delivers 256-frame blocks at 96 kHz, and
//! each wake is the true capture time plus a floor latency plus an exponential lateness.
//! The line should sit on capture time plus the floor latency (plus the small mean of the
//! least-late of a bucket's wakes), so errors are read against that.

use super::*;

const FS: f64 = 96_000.0;
const BLOCK: u64 = 256;
/// Floor latency before any shift, ns.
const FLOOR: f64 = 400_000.0;
/// Mean lateness above the floor, ns.
const LATE: f64 = 250_000.0;

/// Deterministic xorshift for test sequences.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn exp(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.next()).ln()
    }
}

/// A device and host in simulated time.
struct Rig {
    frame: u64,
    /// True capture time of `frame`, ns after `t0`.
    truth: f64,
    t0: i64,
    rng: Rng,
}

impl Rig {
    fn new(frame: u64, t0: i64, seed: u64) -> Self {
        Self {
            frame,
            truth: 0.0,
            t0,
            rng: Rng(seed),
        }
    }

    /// Seconds of host time simulated so far.
    fn t(&self) -> f64 {
        self.truth * 1e-9
    }

    fn wake(&mut self, floor: f64, late: f64) -> i64 {
        self.t0 + (self.truth + floor + self.rng.exp(late)).round() as i64
    }

    /// Line minus (truth + `floor`) at the current frame, ns.
    fn err(&self, line: &CaptureLine, floor: f64) -> f64 {
        let c = line.capture_ns(self.frame).expect("a line");
        (c - self.t0) as f64 - self.truth - floor
    }

    /// Next block at `ppm` off nominal (positive: slow device, longer frames).
    fn advance(&mut self, frames: u64, ppm: f64) {
        self.truth += frames as f64 / FS * 1e9 * (1.0 + ppm * 1e-6);
        self.frame += frames;
    }
}

fn line() -> CaptureLine {
    CaptureLine::new(&CaptureLineConfig::new(FS)).expect("defaults are valid")
}

fn figures(l: &CaptureLine) -> Option<LineFigures> {
    match l.state() {
        CaptureLineState::Tracking(f) => Some(f),
        CaptureLineState::Gathering { .. } => None,
    }
}

/// One simulated second's worth of record, read at the first block of each second.
#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f64,
    err: f64,
    fig: Option<LineFigures>,
}

/// Runs `seconds` of blocks; `env(t)` gives (floor ns, mean lateness ns, ppm) at time t.
/// Returns one sample per second, errors read against `FLOOR`.
fn run(
    l: &mut CaptureLine,
    rig: &mut Rig,
    seconds: f64,
    env: impl Fn(f64) -> (f64, f64, f64),
) -> Vec<Sample> {
    let mut out = Vec::new();
    let mut next = rig.t().ceil();
    let end = rig.t() + seconds;
    while rig.t() < end {
        let (floor, late, ppm) = env(rig.t());
        let w = rig.wake(floor, late);
        l.observe(rig.frame, w);
        if rig.t() >= next {
            next += 1.0;
            let err = l
                .capture_ns(rig.frame)
                .map_or(f64::NAN, |_| rig.err(l, FLOOR));
            out.push(Sample {
                t: rig.t(),
                err,
                fig: figures(l),
            });
        }
        rig.advance(BLOCK, ppm);
    }
    out
}

fn steady(_: f64) -> (f64, f64, f64) {
    (FLOOR, LATE, 37.0)
}

fn first_converged(s: &[Sample]) -> f64 {
    s.iter()
        .find(|s| s.fig.is_some_and(|f| f.converged))
        .expect("converges")
        .t
}

#[test]
fn steady_floor_is_tracked_to_a_microsecond() {
    let mut l = line();
    let mut rig = Rig::new(1_000, 7_000_000_000, 0x2545_f491_4f6c_dd1d);
    let s = run(&mut l, &mut rig, 300.0, steady);
    let conv = first_converged(&s);
    let after: Vec<_> = s.iter().filter(|s| s.t >= conv).collect();
    let max_err = after.iter().map(|s| s.err.abs()).fold(0.0, f64::max);
    let honest = after
        .iter()
        .all(|s| s.fig.expect("a line").uncertainty_ns >= s.err.abs());
    let f = after.last().expect("in range").fig.expect("a line");
    println!(
        "steady: converged at {conv:.1} s, max |err| {max_err:.0} ns, rate {:.3} ppm, \
         uncertainty {:.0} ns, spread {:.0} ns, lateness {:.0} ns",
        f.rate_ppm, f.uncertainty_ns, f.floor_spread_ns, f.mean_lateness_ns
    );
    assert!(conv <= 20.0, "converged at {conv} s");
    // The least-late of 375 wakes of mean 250 µs is late by about 0.7 µs.
    assert!(max_err < 3_000.0, "max error {max_err} ns");
    assert!((f.rate_ppm - 37.0).abs() < 0.05, "rate {}", f.rate_ppm);
    assert!(honest);
    assert!(
        f.uncertainty_ns < 5_000.0,
        "uncertainty {}",
        f.uncertainty_ns
    );
    assert!((f.mean_lateness_ns - LATE).abs() < 0.1 * LATE);
}

#[test]
fn lateness_burst_over_an_unchanged_floor_does_not_move_the_line() {
    let mut l = line();
    let mut rig = Rig::new(0, 1_000, 0xdead_beef_cafe_f00d);
    let s = run(&mut l, &mut rig, 200.0, |t| {
        let late = if (100.0..105.0).contains(&t) {
            3.0 * LATE
        } else {
            LATE
        };
        (FLOOR, late, -12.0)
    });
    let before = s.iter().find(|s| s.t >= 99.0).expect("in range").err;
    let moved = s
        .iter()
        .filter(|s| s.t >= 99.0)
        .map(|s| (s.err - before).abs())
        .fold(0.0, f64::max);
    println!("burst: line moved at most {moved:.0} ns");
    assert!(moved < 2_000.0, "moved {moved} ns");
}

/// A floor that steps by `step` ns at 100 s and stays.
fn level_shift(step: f64) {
    for seed in 1..=16u64 {
        level_shift_seeded(step, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    }
}

fn level_shift_seeded(step: f64, seed: u64) {
    let mut l = line();
    let mut rig = Rig::new(48_000, -3_000_000_000, seed);
    let s = run(&mut l, &mut rig, 500.0, |t| {
        let floor = if t >= 100.0 { FLOOR + step } else { FLOOR };
        (floor, LATE, 5.0)
    });
    let pre = s.iter().find(|s| s.t >= 99.0).expect("in range").err;
    let glide: Vec<_> = s.iter().filter(|s| s.t >= 99.0).collect();
    // Largest change of the line against truth in one second (ns/s, i.e. ppb of rate),
    // and of that rate from one second to the next (ppm/s): the true rate is constant, so
    // these are the line's own moves.
    let mut peak_rate = 0.0f64;
    let mut peak_slew = 0.0f64;
    // Each rate belongs to the middle of its second; samples are a block apart from whole
    // seconds, so the slew is taken between those middles.
    let mut prev_rate: Option<(f64, f64)> = None;
    for w in glide.windows(2) {
        let dt = w[1].t - w[0].t;
        let rate = (w[1].err - w[0].err) / dt;
        let mid = 0.5 * (w[0].t + w[1].t);
        peak_rate = peak_rate.max(rate.abs());
        if let Some((p, pmid)) = prev_rate {
            peak_slew = peak_slew.max((rate - p).abs() / (mid - pmid) * 1e-3);
        }
        prev_rate = Some((rate, mid));
    }
    let within = glide
        .iter()
        .find(|s| s.t > 100.0 && (s.err - pre - step).abs() < 10_000.0)
        .expect("reaches the new level")
        .t
        - 100.0;
    let overshoot = glide
        .iter()
        .map(|s| (s.err - pre) * step.signum() - step.abs())
        .fold(f64::NEG_INFINITY, f64::max);
    // Honesty: until the line has sat on the new level for a window, the uncertainty
    // covers the error against the old level; ever after, against the nearer level.
    let mut margin = f64::INFINITY;
    for s in &glide {
        let f = s.fig.expect("a line");
        let old = (s.err - pre).abs();
        let new = (s.err - pre - step).abs();
        let owed = if s.t <= 100.0 + within + 60.0 {
            old
        } else {
            old.min(new)
        };
        margin = margin.min(f.uncertainty_ns - owed);
        assert!(
            f.uncertainty_ns >= owed,
            "at {:.0} s uncertainty {:.0} < error {owed:.0}",
            s.t,
            f.uncertainty_ns
        );
    }
    let end = glide.last().expect("in range");
    println!(
        "shift {step:+.0} ns: within 10 µs after {within:.0} s, peak line move {peak_rate:.0} \
         ns/s, peak rate change {peak_slew:.4} ppm/s, overshoot {overshoot:.0} ns, \
         smallest uncertainty margin {margin:.0} ns, final uncertainty {:.0} ns",
        end.fig.expect("a line").uncertainty_ns
    );
    // Slew 0.05 ppm/s with the braking curve planned at half of it: a 100 µs glide peaks
    // near √(2 · 0.025 ppm/s · 100 µs) ≈ 2.2 ppm, i.e. 2.2 µs per second.
    assert!(peak_rate < 3_000.0, "peak {peak_rate} ns/s");
    // Stamps are whole ns: ±1 ns on each of three samples a second apart reads as up to
    // 0.002 ppm/s of slew on top of the limit's 0.05.
    assert!(
        peak_slew <= 0.0525,
        "rate changed {peak_slew} ppm in a second"
    );
    assert!(
        (60.0..150.0).contains(&within),
        "within 10 µs after {within} s"
    );
    assert!(overshoot < 3_000.0, "overshoot {overshoot} ns");
    assert!((end.err - pre - step).abs() < 3_000.0);
}

#[test]
fn floor_rising_100_us_is_glided_onto_with_honest_uncertainty() {
    level_shift(100_000.0);
}

#[test]
fn floor_falling_100_us_is_glided_onto_with_honest_uncertainty() {
    level_shift(-100_000.0);
}

#[test]
fn floor_shift_that_returns_after_10_s_barely_moves_the_line() {
    let mut l = line();
    let mut rig = Rig::new(0, 0, 0x1234_5678_9abc_def1);
    let s = run(&mut l, &mut rig, 300.0, |t| {
        let floor = if (100.0..110.0).contains(&t) {
            FLOOR + 100_000.0
        } else {
            FLOOR
        };
        (floor, LATE, 0.0)
    });
    let pre = s.iter().find(|s| s.t >= 99.0).expect("in range").err;
    let peak = s
        .iter()
        .filter(|s| s.t >= 99.0)
        .map(|s| (s.err - pre).abs())
        .fold(0.0, f64::max);
    let honest = s
        .iter()
        .filter_map(|s| s.fig.filter(|f| f.converged).map(|f| (f, s.err)))
        .all(|(f, e)| f.uncertainty_ns >= e.abs());
    println!("returning shift: peak line excursion {peak:.0} ns");
    assert!(peak < 10_000.0, "peak {peak} ns");
    assert!(honest);
}

#[test]
fn crystal_rate_ramp_is_followed() {
    let mut l = line();
    let mut rig = Rig::new(0, 0, 0x0bad_cafe_0bad_cafe);
    // 0.5 ppm over 60 s from 100 s: 0.0083 ppm/s, a board warming briskly.
    let s = run(&mut l, &mut rig, 400.0, |t| {
        let ppm = 20.0 + 0.5 * ((t - 100.0) / 60.0).clamp(0.0, 1.0);
        (FLOOR, LATE, ppm)
    });
    let conv = first_converged(&s);
    let after: Vec<_> = s.iter().filter(|s| s.t >= conv).collect();
    let max_err = after.iter().map(|s| s.err.abs()).fold(0.0, f64::max);
    let margin = after
        .iter()
        .map(|s| s.fig.expect("a line").uncertainty_ns - s.err.abs())
        .fold(f64::INFINITY, f64::min);
    let f = after.last().expect("in range").fig.expect("a line");
    println!(
        "ramp: max |err| {max_err:.0} ns, smallest uncertainty margin {margin:.0} ns, \
         final rate {:.3} ppm",
        f.rate_ppm
    );
    assert!(max_err < 4_000.0, "max error {max_err} ns");
    assert!(margin >= 0.0);
    assert!((f.rate_ppm - 20.5).abs() < 0.05);
}

#[test]
fn reset_forgets_the_line_and_reopens() {
    let mut l = line();
    let mut rig = Rig::new(0, 0, 0x5555_aaaa_3333_cccc);
    run(&mut l, &mut rig, 30.0, steady);
    assert!(figures(&l).expect("a line").converged);
    l.reset();
    assert!(l.capture_ns(rig.frame).is_none());
    assert_eq!(
        l.state(),
        CaptureLineState::Gathering {
            buckets: 0,
            needed: 8
        }
    );
    // The device reopened: count restarts at 0, the host clock carries on.
    rig.frame = 0;
    let s = run(&mut l, &mut rig, 60.0, steady);
    let t0 = s[0].t;
    let first_line = s.iter().find(|s| s.fig.is_some()).expect("in range");
    assert!(!first_line.fig.expect("a line").converged);
    let conv = first_converged(&s) - t0;
    println!(
        "reset: line again after {:.0} s, converged after {conv:.0} s",
        first_line.t - t0
    );
    assert!(conv <= 20.0);
    assert!(s.last().expect("in range").err.abs() < 3_000.0);
}

#[test]
fn a_day_at_frame_counts_past_1e10_keeps_nanosecond_resolution() {
    let mut l = line();
    let mut rig = Rig::new(10_000_000_000, 500_000_000_000_000, 0x0123_4567_89ab_cdef);
    let bucket = FS as u64;
    // Four blocks per bucket keep a simulated day cheap; their lateness is scaled so a
    // floor of four is as tight as one of a whole second's wakes.
    let mut max_err = 0.0f64;
    let mut converged_at = None;
    for sec in 0..86_400u64 {
        // A diurnal swing of ±0.5 ppm.
        let ppm = 10.0 + 0.5 * (sec as f64 * std::f64::consts::TAU / 86_400.0).sin();
        for _ in 0..4 {
            let w = rig.wake(FLOOR, 2_000.0);
            l.observe(rig.frame, w);
            rig.advance(BLOCK, ppm);
        }
        rig.advance(bucket - 4 * BLOCK, ppm);
        if figures(&l).is_some_and(|f| f.converged) {
            converged_at.get_or_insert(sec);
            max_err = max_err.max(rig.err(&l, FLOOR).abs());
        }
    }
    let f = figures(&l).expect("a line");
    println!(
        "day: frame {} , max |err| {max_err:.0} ns, rate {:.3} ppm, uncertainty {:.0} ns",
        rig.frame, f.rate_ppm, f.uncertainty_ns
    );
    assert!(converged_at.expect("in range") < 30);
    assert!(max_err < 3_000.0, "max error {max_err} ns");
    // Frame-to-frame steps at 1.8e10 frames: nominal 10 416.67 ns ± ppm, to the ns.
    let f0 = rig.frame;
    let c0 = l.capture_ns(f0).expect("a line");
    let per = (l.capture_ns(f0 + 4096).expect("a line") - c0) as f64 / 4096.0;
    assert!(
        (per / (1e9 / FS) - 1.0 - 10e-6).abs() < 1e-6,
        "{per} ns per frame"
    );
    for k in 1..=4096u64 {
        let c = l.capture_ns(f0 + k).expect("a line");
        let want = c0 as f64 + k as f64 * per;
        assert!((c as f64 - want).abs() <= 1.0, "frame +{k}: {c} vs {want}");
    }
}

#[test]
fn no_observation_sequence_makes_capture_time_step_or_go_back() {
    for seed in 1..=8u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut l = line();
        let mut frame = 1u64 << 33;
        let mut host = 1_000_000_000i64;
        let mut prev: Option<(u64, i64)> = None;
        for _ in 0..200_000 {
            // Blocks sometimes skipped, wakes with wild latency, latency levels jumping by
            // milliseconds, and wakes up to 2 ms early or 20 ms late of nominal.
            let skip = if rng.next() < 0.01 {
                1 + (rng.next() * 3.0) as u64
            } else {
                1
            };
            frame += BLOCK * skip;
            host += (BLOCK * skip) as i64 * 10_417;
            let level = if rng.next() < 0.5 {
                0.0
            } else {
                3_000_000.0 * rng.next()
            };
            let wake = host + (level + rng.exp(500_000.0) - 2_000_000.0 * rng.next()) as i64;
            l.observe(frame, wake);
            let Some(c) = l.capture_ns(frame) else {
                continue;
            };
            assert!(l.capture_ns(frame + 1).expect("a line") > c);
            if let Some((pf, pc)) = prev {
                let per = (c - pc) as f64 / (frame - pf) as f64;
                let nominal = 1e9 / FS;
                assert!(
                    (per / nominal - 1.0).abs() <= 400e-6,
                    "seed {seed}: {per} ns per frame"
                );
            }
            prev = Some((frame, c));
        }
        let f = figures(&l).expect("a line");
        assert!(f.rate_ppm.abs() <= 300.0);
    }
}

#[test]
fn config_is_checked() {
    let ok = CaptureLineConfig::new(FS);
    let bad = |f: fn(&mut CaptureLineConfig)| {
        let mut c = ok;
        f(&mut c);
        CaptureLine::new(&c).expect_err("invalid")
    };
    assert_eq!(
        bad(|c| c.sample_rate_hz = 0.0),
        CaptureLineError::SampleRate
    );
    assert_eq!(bad(|c| c.open_s = 100.0), CaptureLineError::Open);
    assert_eq!(bad(|c| c.window_s = 1e4), CaptureLineError::Window);
    assert_eq!(bad(|c| c.damping = 0.7), CaptureLineError::Damping);
    assert_eq!(
        bad(|c| c.max_rate_slew_ppm_per_s = 0.0),
        CaptureLineError::Slew
    );
    assert_eq!(
        bad(|c| c.max_rate_ppm = f64::NAN),
        CaptureLineError::MaxRate
    );
}
