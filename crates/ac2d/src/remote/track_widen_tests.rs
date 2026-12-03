//! A move of this rig's own time base, as D measured it, told to a tracked rig's servo
//! while the stamps of the move arrive: scripted D samples read once a second beside the
//! frames, in the fan-out's order (a D sample read before the stamps placed in the same
//! wake), the stamps placed through block stamps that moved with the time base.

use ac2_resampler::Pos;

use super::*;
use crate::time_base::{Detector, Follow, StampClockRuns, Widening};

/// Raw time of the harness's zero, s: far from the clock's origin.
const T0: f64 = 10_000.0;
/// D's own rate against the free-running clock, ns per s.
const D_RATE: f64 = 8_400.0;

/// Piecewise linear through `pts` (s, µs); the first value before them, the last after.
fn lerp(pts: &[(f64, f64)], t: f64) -> f64 {
    if t <= pts[0].0 {
        return pts[0].1;
    }
    for w in pts.windows(2) {
        let ((t0, y0), (t1, y1)) = (w[0], w[1]);
        if t <= t1 {
            return y0 + (y1 - y0) * (t - t0) / (t1 - t0);
        }
    }
    pts[pts.len() - 1].1
}

/// P: a lasting ramp of −125 µs over 2.9 s, creeping back to −75 over ten seconds.
fn shape_p(t: f64) -> f64 {
    lerp(
        &[
            (-0.9, 0.0),
            (-0.8, -8.0),
            (-0.7, -19.0),
            (-0.5, -39.0),
            (-0.1, -61.0),
            (0.0, -69.0),
            (0.5, -94.0),
            (1.0, -109.0),
            (1.5, -118.0),
            (2.0, -125.0),
            (3.0, -102.0),
            (5.0, -92.0),
            (7.0, -78.0),
            (10.0, -75.0),
        ],
        t,
    )
}

/// Q: a bump to +68 and back through zero, then a lasting −121.
fn shape_q(t: f64) -> f64 {
    lerp(
        &[
            (-4.0, 0.0),
            (-3.0, 45.0),
            (-1.3, 68.0),
            (-0.7, 0.0),
            (0.0, -71.0),
            (2.1, -121.0),
        ],
        t,
    )
}

/// +100 µs over 1.5 s, the steered clock then running 0.67 ppm faster for good.
fn shape_rate(t: f64) -> f64 {
    lerp(&[(-0.5, 0.0), (1.0, 100.0)], t) + 0.67 * t.max(1.0) - 0.67
}

/// A slow ramp: 120 µs over 3.5 s.
fn shape_slow(t: f64) -> f64 {
    lerp(&[(0.0, 0.0), (3.5, 120.0)], t)
}

/// 100 µs over 1.5 s.
fn shape_100(t: f64) -> f64 {
    lerp(&[(-0.5, 0.0), (1.0, 100.0)], t)
}

type Shape = Box<dyn Fn(f64) -> f64>;

/// One second of the run, read at its end.
#[derive(Debug, Clone, Copy)]
struct Sec {
    t: f64,
    stepped: bool,
    held: bool,
    rate_ppm: f64,
    rate_sd_ppm: f64,
    phase_sd_us: f64,
    following: bool,
    /// The servo's placement less the stamps' own relation at the newest sample, µs.
    err_us: f64,
}

/// A tracked rig's servo beside this rig's own D.
struct Own {
    s: Sim,
    det: Detector,
    follow: Follow,
    runs: StampClockRuns,
    /// The local second of the shapes' zero.
    zero: f64,
    /// What D says the time base did, and what moved the stamps, µs.
    d: Shape,
    stamps: Shape,
    next_d: f64,
    /// From the end of a frame's capture to its placement, s.
    latency: f64,
    rate_widening: bool,
    widened: Vec<(f64, Widening)>,
    rng: u64,
}

impl Own {
    /// Engaged and tracking for two minutes, D sampled from the start at `phase` s into
    /// each local second; the shapes' zero `lead` s after.
    fn new(seed: Option<u64>, phase: f64, lead: f64, d: Shape, stamps: Shape) -> Self {
        let s = match seed {
            Some(seed) => Sim::noisy(7.0, 256, seed),
            None => Sim::new(7.0, 256),
        };
        let mut o = Self {
            s,
            det: Detector::new(),
            follow: Follow::default(),
            runs: StampClockRuns::Steered,
            zero: f64::INFINITY,
            d,
            stamps,
            next_d: phase,
            latency: 0.02,
            rate_widening: true,
            widened: Vec::new(),
            rng: 0x9e37_79b9_7f4a_7c15 ^ seed.unwrap_or(1),
        };
        o.run(1.0);
        o.s.engage();
        o.run(120.0);
        o.zero = o.now() + lead;
        o
    }

    fn now(&self) -> f64 {
        self.s.clock / f64::from(RATE)
    }

    /// 0.2 µs of read scatter, as a clean D has.
    fn scatter_ns(&mut self) -> f64 {
        let mut u = || {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            (self.rng >> 11) as f64 / (1u64 << 53) as f64
        };
        let (a, b) = (u().max(1e-12), u());
        200.0 * (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
    }

    fn sample_d(&mut self) {
        let t = self.next_d;
        self.next_d += 1.0;
        let d = D_RATE * t + (self.d)(t - self.zero) * 1e3 + self.scatter_ns();
        self.det.push(((T0 + t) * 1e9) as u64, Some(d));
        if let Some(mut w) = self.follow.next(self.det.open_move(), self.runs) {
            if !self.rate_widening {
                w.rate_ppm = 0.0;
            }
            self.widened.push((t - self.zero, w));
            let latest = self.s.latest();
            self.s.t.time_base(&w, latest);
        }
    }

    fn run(&mut self, secs: f64) {
        let rate = f64::from(RATE);
        let until = self.s.clock + secs * rate;
        self.s.clock = until;
        while self.s.local(self.s.next) < until {
            let local = self.s.local(self.s.next);
            let placed_at = (local + f64::from(self.s.frames)) / rate + self.latency;
            while self.next_d <= placed_at {
                self.sample_d();
            }
            let err = self.s.noise.as_mut().map_or(0.0, |n| n.next_s() * rate);
            // The time base ahead by x: this rig's block stamps x late, so a remote capture
            // placed through them lands x earlier on this rig's timeline.
            let x = (self.stamps)(placed_at - self.zero) * 1e-6 * rate;
            self.s.frame(Ok(local + err - x));
            if self.s.t.take_windows_stale() {
                // As the joiner does.
                self.s.short = RateWindow::new(rate, 40.0, 0.05);
                self.s.long = RateWindow::new(rate, 60.0, 0.05);
            }
        }
    }

    /// The stamps' own relation: the remote index at this rig's index `l`.
    fn remote_at(&self, l: f64) -> f64 {
        let x = (self.stamps)(l / f64::from(RATE) - self.zero) * 1e-6 * f64::from(RATE);
        self.s.origin.0 as f64 + (l + x - self.s.origin.1) * (1.0 + self.s.ppm * 1e-6)
    }

    fn sec(&self) -> Sec {
        let r = self.s.report();
        let k = self.s.latest();
        let err_us = self
            .s
            .t
            .servo
            .clone()
            .and_then(|mut sv| sv.block(k, 1).ok())
            .map_or(f64::NAN, |(pos, _)| {
                (pos.diff(Pos::from_index(0)) - self.remote_at(k as f64)) / f64::from(RATE) * 1e6
            });
        Sec {
            t: self.now() - self.zero,
            stepped: r.stepped,
            held: self.s.t.held(),
            rate_ppm: r.status.rate_ppm.unwrap_or(f64::NAN),
            rate_sd_ppm: r.status.rate_sd_ppm.unwrap_or(f64::NAN),
            phase_sd_us: r.status.phase_sd_s.unwrap_or(f64::NAN) * 1e6,
            following: self.s.t.following(),
            err_us,
        }
    }

    /// Seconds from `from` to `to` of the shapes, read at the end of each.
    fn seconds(&mut self, from: f64, to: f64) -> Vec<Sec> {
        let start = self.zero + from - self.now();
        if start > 0.0 {
            self.run(start);
        }
        let mut out = Vec::new();
        while self.now() - self.zero < to {
            self.run(1.0);
            out.push(self.sec());
        }
        out
    }
}

/// The D sample's phase in the local second: where the fan-out's once-a-second read falls
/// against the seconds the stamps are means of.
const PHASES: [f64; 4] = [0.05, 0.3, 0.55, 0.8];

fn first_step(run: &[Sec]) -> Option<f64> {
    run.iter().find(|s| s.stepped || s.held).map(|s| s.t)
}

/// Noise seeds for the stamps: `None` is noiseless.
fn seeds() -> impl Iterator<Item = Option<u64>> {
    std::iter::once(None).chain((1..8).map(|k| Some(k * 6 + 5)))
}

/// Every D read phase and noise seed, the stamps and D moving by `stamps` and `d`, from 6 s
/// before the shapes' zero to `to` after: the seconds of each run.
fn runs(
    d: fn(f64) -> f64,
    stamps: fn(f64) -> f64,
    to: f64,
) -> Vec<(f64, Option<u64>, Own, Vec<Sec>)> {
    let mut out = Vec::new();
    for phase in PHASES {
        for seed in seeds() {
            let mut o = Own::new(seed, phase, 30.0, Box::new(d), Box::new(stamps));
            let run = o.seconds(-6.0, to);
            out.push((phase, seed, o, run));
        }
    }
    out
}

fn quiet(name: &str, d: fn(f64) -> f64, stamps: fn(f64) -> f64) {
    for (phase, seed, o, run) in runs(d, stamps, 60.0) {
        let r = o.s.report();
        assert_eq!(first_step(&run), None, "{name} phase {phase} seed {seed:?}");
        assert!(
            r.engaged && r.reacquired == 0,
            "{name} {phase} {seed:?}: {r:?}"
        );
        assert!(!o.widened.is_empty(), "{name}: widened");
    }
}

/// P with D carrying it: no step, no hold (the inputs never taken by count), no re-acquire,
/// at every read phase and noise seed.
#[test]
fn a_lasting_ramp_with_d_is_followed_never_set_aside() {
    quiet("P", shape_p, shape_p);
}

/// P, noiseless, at each read phase: the rate moves by less than its own sd throughout;
/// the placement is within 10 µs of the stamps from 9 s after the shapes' zero (7 s after
/// the ramp's peak, while the creep back still runs to +10 s; 45 µs at most before); the
/// phase sd is back to normal by +11 s, under twelve seconds after the first widening.
#[test]
fn a_lasting_ramp_with_d_is_placed_within_ten_microseconds_by_nine_seconds() {
    for phase in PHASES {
        let mut o = Own::new(None, phase, 30.0, Box::new(shape_p), Box::new(shape_p));
        let normal = o.sec();
        let run = o.seconds(-5.0, 120.0);
        for s in &run {
            assert!(
                (s.rate_ppm - normal.rate_ppm).abs() < s.rate_sd_ppm,
                "phase {phase}: {s:?}"
            );
            if s.t >= 9.0 {
                assert!(s.err_us.abs() < 10.0, "phase {phase}: {s:?}");
            }
            if s.t >= 2.0 {
                assert!(s.err_us.abs() < 50.0, "phase {phase}: {s:?}");
            }
        }
        let first = o.widened.first().expect("widened").0;
        assert!(run.iter().any(|s| s.following));
        let back = run
            .iter()
            .filter(|s| s.t > first)
            .find(|s| !s.following)
            .expect("back")
            .t;
        assert!(
            back <= 11.0 && back - first < 12.0,
            "phase {phase}: {back} after {first}"
        );
        let after = run.iter().find(|s| s.t == back).expect("held");
        assert!(after.phase_sd_us <= normal.phase_sd_us * 1.05, "{after:?}");
    }
}

/// D's moves not told (which clock the stamps run with not measured) or not about the
/// stamps (they run with the free-running clock): no widening, and every second exactly as
/// with D never moving: the step trips 4 s after the shapes' zero, where it always did.
#[test]
fn a_lasting_ramp_not_told_steps_as_it_always_did() {
    use crate::time_base::RunsNotMeasured;
    for phase in PHASES {
        for runs in [
            StampClockRuns::Free,
            StampClockRuns::NotMeasured(RunsNotMeasured::NoStampClock),
            StampClockRuns::NotMeasured(RunsNotMeasured::ClocksTooClose { d_ppm: 0.2 }),
        ] {
            let mut told = Own::new(None, phase, 30.0, Box::new(shape_p), Box::new(shape_p));
            told.runs = runs;
            let mut flat = Own::new(None, phase, 30.0, Box::new(|_| 0.0), Box::new(shape_p));
            let (a, b) = (told.seconds(-6.0, 30.0), flat.seconds(-6.0, 30.0));
            assert!(told.widened.is_empty() && flat.widened.is_empty());
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "{runs:?}");
            assert_eq!(first_step(&a), Some(4.0), "phase {phase} {runs:?}");
        }
    }
}

/// Q: out +68 µs, back through the line and on to a lasting −121: no step.
#[test]
fn a_bump_then_a_lasting_move_with_d_is_followed() {
    quiet("Q", shape_q, shape_q);
}

/// 120 µs over 3.5 s with D: no step, and placed within 10 µs from 11 s after its start.
#[test]
fn a_slow_ramp_with_d_is_followed() {
    quiet("slow", shape_slow, shape_slow);
    for phase in PHASES {
        let mut o = Own::new(
            None,
            phase,
            30.0,
            Box::new(shape_slow),
            Box::new(shape_slow),
        );
        let run = o.seconds(-2.0, 60.0);
        assert!(
            run.iter()
                .filter(|s| s.t >= 11.0)
                .all(|s| s.err_us.abs() < 10.0),
            "phase {phase}: {run:?}"
        );
    }
}

/// D states 100 µs, the stamps move 250: the 150 µs nobody stated is a step, at the same
/// second as without D; the trace of it is told of the widenings in force. The stamps
/// moving by what D stated are no step.
#[test]
fn a_move_beyond_the_stated_one_still_trips() {
    quiet("100", shape_100, shape_100);
    for (phase, seed, mut o, run) in runs(shape_100, |t| 2.5 * shape_100(t), 30.0) {
        assert_eq!(first_step(&run), Some(4.0), "phase {phase} seed {seed:?}");
        let trip = o.s.t.take_trip().expect("traced");
        let stated: f64 = trip.widened.iter().map(|w| w.1).sum();
        assert!((90.0..=110.0).contains(&stated), "{trip:?}");
    }
}

/// D moved, the stamps did not (they run with the steered clock, so this should not
/// happen): only a wider sd for a while; no step, and the placement no farther from a twin
/// whose D stayed still than half the phase sd (measured: at most 11.5 µs against 32.5 µs).
#[test]
fn d_moving_alone_only_widens_for_a_while() {
    for phase in PHASES {
        for seed in seeds() {
            let mut a = Own::new(seed, phase, 30.0, Box::new(shape_p), Box::new(|_| 0.0));
            let mut b = Own::new(seed, phase, 30.0, Box::new(|_| 0.0), Box::new(|_| 0.0));
            let (ra, rb) = (a.seconds(-5.0, 120.0), b.seconds(-5.0, 120.0));
            assert_eq!(first_step(&ra), None, "phase {phase} seed {seed:?}");
            assert!(!a.widened.is_empty());
            for (x, y) in ra.iter().zip(&rb) {
                assert!(
                    (x.err_us - y.err_us).abs() < y.phase_sd_us / 2.0,
                    "phase {phase} seed {seed:?}: {x:?} against {y:?}"
                );
            }
            assert!(!ra.last().expect("held").following);
        }
    }
}

/// +100 µs with a lasting +0.67 ppm of the steered clock, which D's rate carries: the
/// servo's rate is within 0.1 ppm of the new one, for good, 100–127 s after the move with
/// the rate widened, 504–539 s without (asserted: within 130 s, and not within 450).
#[test]
fn a_lasting_rate_change_is_found_faster_with_the_rate_widened() {
    let found = |run: &[Sec]| {
        run.iter()
            .rev()
            .take_while(|s| (s.rate_ppm - 7.67).abs() < 0.1)
            .last()
            .map(|s| s.t)
    };
    for phase in PHASES {
        let mut with = Own::new(
            None,
            phase,
            30.0,
            Box::new(shape_rate),
            Box::new(shape_rate),
        );
        let mut without = Own::new(
            None,
            phase,
            30.0,
            Box::new(shape_rate),
            Box::new(shape_rate),
        );
        without.rate_widening = false;
        let (a, b) = (with.seconds(-5.0, 700.0), without.seconds(-5.0, 700.0));
        assert!(with.widened.iter().any(|w| w.1.rate_ppm > 0.5));
        assert_eq!((first_step(&a), first_step(&b)), (None, None));
        let (a, b) = (found(&a).expect("found"), found(&b).expect("found"));
        assert!(
            a <= 130.0 && b > 450.0,
            "phase {phase}: {a} with, {b} without"
        );
    }
}
