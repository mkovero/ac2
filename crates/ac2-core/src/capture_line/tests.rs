//! Simulated time only: a device of known rate delivers blocks, and each wake is the true
//! capture time plus a floor latency plus an exponential lateness (mean 250 µs above a
//! 400 µs floor). The line should sit on capture time plus the floor latency plus the least
//! lateness the wakes showed, so errors are read against that.

use super::*;
use std::collections::VecDeque;

mod glides;
mod hostile;
mod steady;

/// Floor latency before any shift, ns.
const FLOOR: f64 = 400_000.0;
/// Mean lateness above the floor, ns.
const LATE: f64 = 250_000.0;
/// Seconds of least lateness the honesty reference looks back over: the window, plus the
/// second a sample is read into.
const LOOKBACK: usize = 61;

/// A sample rate and block size.
#[derive(Debug, Clone, Copy)]
struct Setup {
    fs: f64,
    block: u64,
}

/// 375 wakes a second.
const DENSE: Setup = Setup {
    fs: 96_000.0,
    block: 256,
};
/// The core cases run at each of these: from about ten wakes a second to 48 000.
const SETUPS: [Setup; 4] = [
    DENSE,
    Setup {
        fs: 44_100.0,
        block: 4096,
    },
    Setup {
        fs: 48_000.0,
        block: 1024,
    },
    Setup {
        fs: 768_000.0,
        block: 16,
    },
];

impl Setup {
    fn wakes_per_s(&self) -> f64 {
        self.fs / self.block as f64
    }

    fn line(&self) -> CaptureLine {
        CaptureLine::new(&CaptureLineConfig::new(self.fs)).expect("defaults are valid")
    }
}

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
    setup: Setup,
    frame: u64,
    /// True capture time of `frame`, ns after `t0`.
    truth: f64,
    t0: i64,
    rng: Rng,
    /// Least lateness of the second being simulated, and of each finished second.
    sec_least: f64,
    least: VecDeque<f64>,
}

impl Rig {
    fn new(setup: Setup, frame: u64, t0: i64, seed: u64) -> Self {
        Self {
            setup,
            frame,
            truth: 0.0,
            t0,
            rng: Rng(seed | 1),
            sec_least: f64::INFINITY,
            least: VecDeque::new(),
        }
    }

    /// Seconds of host time simulated so far.
    fn t(&self) -> f64 {
        self.truth * 1e-9
    }

    fn wake(&mut self, floor: f64, late: f64) -> i64 {
        let l = self.rng.exp(late);
        self.sec_least = self.sec_least.min(l);
        self.t0 + (self.truth + floor + l).round() as i64
    }

    /// A second ended: its least lateness joins the look-back.
    fn tick(&mut self) {
        self.least.push_back(self.sec_least);
        self.sec_least = f64::INFINITY;
        if self.least.len() > LOOKBACK {
            self.least.pop_front();
        }
    }

    /// Least lateness over the look-back.
    fn least(&self) -> f64 {
        self.least.iter().copied().fold(self.sec_least, f64::min)
    }

    /// Line minus (truth + `floor`) at the current frame, ns.
    fn err(&self, line: &CaptureLine, floor: f64) -> f64 {
        let c = line.capture_ns(self.frame).expect("a line");
        (c - self.t0) as f64 - self.truth - floor
    }

    /// Next block at `ppm` off nominal (positive: slow device, longer frames).
    fn advance(&mut self, frames: u64, ppm: f64) {
        self.truth += frames as f64 / self.setup.fs * 1e9 * (1.0 + ppm * 1e-6);
        self.frame += frames;
    }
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
    /// Line minus truth plus the floor latency `FLOOR`.
    err: f64,
    /// Line minus truth plus the floor latency in effect plus the least lateness of the
    /// look-back: the level the window's evidence supports.
    err_ref: f64,
    /// [`CaptureLine::uncertainty_at`] the sampled frame.
    unc: f64,
    fig: Option<LineFigures>,
}

/// Runs `seconds` of blocks; `env(t)` gives (floor ns, mean lateness ns, ppm) at time t.
/// Returns one sample per second.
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
            rig.tick();
            let (err, err_ref) = match l.capture_ns(rig.frame) {
                Some(_) => (rig.err(l, FLOOR), rig.err(l, floor + rig.least())),
                None => (f64::NAN, f64::NAN),
            };
            out.push(Sample {
                t: rig.t(),
                err,
                err_ref,
                unc: l.uncertainty_at(rig.frame).unwrap_or(f64::NAN),
                fig: figures(l),
            });
        }
        rig.advance(rig.setup.block, ppm);
    }
    out
}

/// The smallest margin of uncertainty over error against the evidence's level, from the
/// first figure on; negative is dishonest.
fn honesty_margin(s: &[Sample]) -> f64 {
    let worst = s
        .iter()
        .filter(|s| s.fig.is_some())
        .min_by(|a, b| (a.unc - a.err_ref.abs()).total_cmp(&(b.unc - b.err_ref.abs())));
    let Some(w) = worst else {
        return f64::INFINITY;
    };
    let margin = w.unc - w.err_ref.abs();
    if margin < 0.0 {
        println!(
            "dishonest at {:.0} s: error {:.0} ns, uncertainty {:.0} ns, {:?}",
            w.t, w.err_ref, w.unc, w.fig
        );
    }
    margin
}

fn first_settled(s: &[Sample]) -> f64 {
    s.iter()
        .find(|s| s.fig.is_some_and(|f| f.mode == LineMode::Settled))
        .expect("settles")
        .t
}

fn first_line(s: &[Sample]) -> f64 {
    s.iter().find(|s| s.fig.is_some()).expect("opens").t
}

fn last_fig(s: &[Sample]) -> LineFigures {
    s.last().and_then(|s| s.fig).expect("a line")
}
