//! A compressor whose release depends on how long it was driven: a fast and a slow detector
//! whose gain reductions add. Its gain at every sample is known, and every figure of the step
//! table is compared with the one read off that gain.

use super::*;

const THRESHOLD_DBFS: f64 = -30.0;
const RATIO: f64 = 4.0;
const PILOT: f64 = -46.0;
/// The weak and the strong square term: a second harmonic of −70 and −26.5 dB at −10 dBFS.
const SQUARES: [f64; 2] = [2e-3, 0.3];

/// One detector: what it adds of the gain reduction asked for, and its one-pole attack and
/// release in dB, s.
#[derive(Debug, Clone, Copy)]
struct Stage {
    share: f64,
    attack: f64,
    release: f64,
}

/// A burst in samples of the capture: its first sample, the first of the rest.
#[derive(Debug, Clone, Copy)]
struct Span {
    s: usize,
    e: usize,
}

/// The compressor, driven by the levels the programme plays (its detectors do not see the
/// carrier), with a square term ahead of the gain: `v + c·v²`, whose second harmonic is `c·A/2`
/// re a fundamental of peak `A` whatever the gain does.
#[derive(Debug, Clone)]
struct TwoStage {
    prog: Programme,
    stages: [Stage; 2],
    square: f64,
    bursts: Vec<Span>,
    /// The gain reduction at every sample so far, dB.
    gr: Vec<f64>,
    /// Each stage's at the last edge, and its sample.
    held: [f64; 2],
    edge: usize,
}

impl TwoStage {
    fn new(prog: &Programme, stages: [Stage; 2], square: f64) -> Self {
        Self {
            prog: prog.clone(),
            stages,
            square,
            bursts: Vec::new(),
            gr: Vec::new(),
            held: [0.0; 2],
            edge: 0,
        }
    }

    /// The full reduction the ratio asks for in step `i`, dB.
    fn full(&self, i: usize) -> f64 {
        (1.0 - 1.0 / RATIO) * (self.prog.step_level_dbfs(i) - THRESHOLD_DBFS)
    }

    /// Each stage's reduction at sample `n`, in closed form from the last edge.
    fn stages_at(&self, n: usize, full: Option<f64>) -> [f64; 2] {
        let t = (n - self.edge) as f64 / FS;
        std::array::from_fn(|i| {
            let (q, from) = (self.stages[i], self.held[i]);
            match full {
                Some(f) => q.share * f + (from - q.share * f) * (-t / q.attack).exp(),
                None => from * (-t / q.release).exp(),
            }
        })
    }
}

impl Device for TwoStage {
    fn play(&mut self, x: &[f32]) -> Vec<f32> {
        // Past the 6 dB step of the linearity check only a burst is louder than the pilot.
        let pilot = 1.01 * 10f64.powf(PILOT / 20.0);
        x.iter()
            .map(|&v| {
                let (n, v) = (self.gr.len(), f64::from(v));
                if let Some(b) = self.bursts.last()
                    && n == b.e
                {
                    self.held = self.stages_at(n, Some(self.full(self.bursts.len() - 1)));
                    self.edge = n;
                }
                let inside = self.bursts.last().is_some_and(|b| n < b.e);
                if !inside && v.abs() > pilot {
                    self.held = self.stages_at(n, None);
                    self.edge = n;
                    let i = self.bursts.len();
                    let len = self.prog.step_periods(i) as usize * self.prog.period as usize;
                    // A zero onset's first sample is a zero: the one before this.
                    let s = n - usize::from(self.prog.onset == Onset::Zero);
                    self.edge = s;
                    self.bursts.push(Span { s, e: s + len });
                }
                let full = (self.bursts.last())
                    .is_some_and(|b| n < b.e)
                    .then(|| self.full(self.bursts.len() - 1));
                let gr = self.stages_at(n, full).iter().sum::<f64>();
                self.gr.push(gr);
                ((v + self.square * v * v) * 10f64.powf(-gr / 20.0)) as f32
            })
            .collect()
    }
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// What `row` states of step `i` of `dev`'s run, against `dev`'s own gain at every sample.
/// `y` is its output.
fn check(what: &str, dev: &TwoStage, y: &[f32], res: &DynamicsResult, rows: &[StepRow], i: usize) {
    let (row, b, p) = (&rows[i], dev.bursts[i], dev.prog.period as usize);
    let (level, _) = dev.prog.step(i);
    // The level's longest settled burst is what its attack times refer to.
    let n = dev.prog.burst_periods.len();
    let longest = (level * n..(level + 1) * n).rfind(|&k| rows[k].settled);
    let longest = dev.bursts[longest.unwrap_or_else(|| panic!("{what}: nothing settled"))];
    let end_of = |b: Span| mean(&dev.gr[b.e - p..b.e]);
    let (end, settled) = (end_of(b), end_of(longest));
    let rest_end = b.e + res.steps[i].rest_samples as usize;
    let (burst, rest) = (&dev.gr[b.s..b.e], &dev.gr[b.e..rest_end]);

    assert_near(&format!("{what} GR end"), gain(row.gr_end), end, 0.01);
    assert_near(
        &format!("{what} GR settled"),
        gain(row.gr_settled),
        settled,
        0.01,
    );
    // The rest's gain is read over a period 10 ms before the next burst.
    let last = rest.len() - (0.010 * FS) as usize;
    let left = -mean(&rest[last - p..last]);
    assert_near(&format!("{what} drift"), gain(row.drift), left, 0.001);

    // A time is the crossing between two samples of the gain. The one-period average of a gain
    // moving by s per period keeps s/4π of the carrier's image: 1/4π of a period in time.
    let tolerance = (1.0 + p as f64 / (4.0 * std::f64::consts::PI)) / FS;
    let time = |name: &str, got: Time, crossed: Option<usize>, of: &[f64]| {
        let name = format!("{what} {name}");
        match crossed {
            // Never within the stretch.
            None => assert_eq!(got, Time::CantTell, "{name}"),
            Some(n) if n + 1 >= of.len() => assert_eq!(got, Time::CantTell, "{name}"),
            Some(n) => assert_near(&name, secs(got), n as f64 / FS, tolerance),
        }
    };
    let outside = |band: f64| burst.iter().rposition(|g| (g - settled).abs() > band);
    time(
        "atk τ",
        row.attack_tau,
        burst.iter().position(|&g| g >= 0.63 * settled),
        burst,
    );
    time("atk 2dB", row.attack_2db, outside(2.0), burst);
    time("set 0.5", row.settle_0_5db, outside(0.5), burst);
    // Counted from the burst's last sample, one before the rest's first.
    let after = |n: Option<usize>| n.map(|n| n + 1);
    time(
        "rel τ",
        row.release_tau,
        after(rest.iter().position(|&g| g <= 0.37 * end)),
        rest,
    );
    let over = |x: f64| after(rest.iter().rposition(|&g| g >= x));
    time("rec 2dB", row.recovery_2db, over(2.0), rest);
    time("rec 0.5", row.recovery_0_5db, over(0.5), rest);

    let peak = |v: &[f32]| f64::from(v.iter().fold(0f32, |m, x| m.max(x.abs())));
    let tail = longest.e - (longest.e - longest.s) / 10;
    let over = 20.0 * (peak(&y[b.s..b.e]) / peak(&y[tail..longest.e])).log10();
    let stated = row
        .overshoot
        .unwrap_or_else(|| panic!("{what}: no overshoot"));
    assert_near(&format!("{what} overshoot"), stated.db, over, 0.01);

    // Attack, settled, release, rest: the square term's second harmonic at the burst's level
    // and at the pilot's. While the gain moves its leakage hides the weak one, or lies 6 dB or
    // more under it and adds up to 1 dB. The last tenth of 10 ms is a 1 kHz carrier's last
    // period: every window there holds the burst's end, and none is read.
    let h2 = |dbfs: f64| 20.0 * (dev.square * 10f64.powf(dbfs / 20.0) / 2.0).log10();
    let (loud, pilot) = (h2(res.steps[i].level_dbfs), h2(PILOT));
    let weak = dev.square == SQUARES[0];
    let short = b.e - b.s < (0.05 * FS) as usize;
    let windows = [
        ("attack", loud, true),
        ("settled", loud, short),
        ("release", pilot, true),
        ("rest", pilot, false),
    ];
    for ((name, want, moving), h) in windows.into_iter().zip(&row.harmonics) {
        match h.thd {
            Reading::Db(v) => {
                let tolerance = if weak && moving { 1.0 } else { 0.1 };
                assert_near(&format!("{what} THD {name}"), v, want, tolerance);
            }
            _ => assert!(
                (weak && moving) || (short && name == "settled"),
                "{what} THD {name}: {h:?}, it is {want:.1} dB"
            ),
        }
    }
    // The strong square term's own DC is a thump; the weak one's lies under the floor, and the
    // gain alone, however it moves, is none.
    if weak {
        for t in row.thump.iter().flat_map(|t| [t.peak, t.rms]) {
            assert!(!matches!(t, Reading::Db(_)), "{what}: {:?}", row.thump);
        }
    }
}

/// Runs a compressor of `stages` at two levels and every length of `durations`, and checks
/// every figure of its table, once with a weak square term and once with a strong one.
fn checked((carrier, onset): (f64, Onset), stages: [Stage; 2], durations: &[f64]) {
    let mut cfg = config(carrier, onset, &[-16.0, -10.0], durations, 30.0);
    cfg.pilot_dbfs = PILOT;
    let prog = programme(&cfg, FS);
    let mut devices = SQUARES.map(|c| TwoStage::new(&prog, stages, c));
    let run = run(&prog, &mut devices, 480);
    let res = result(&run);
    for ((dev, y), input) in devices.iter().zip(&run.outputs).zip(&res.inputs) {
        assert_eq!(dev.bursts.len(), prog.steps());
        for i in 0..prog.steps() {
            let what = format!("{carrier} Hz, square {}, step {i}", dev.square);
            check(&what, dev, y, res, &input.rows, i);
        }
    }
}

const FAST: Stage = Stage {
    share: 0.6,
    attack: 0.004,
    release: 0.06,
};
const SLOW: Stage = Stage {
    share: 0.4,
    attack: 0.3,
    release: 2.0,
};

/// From 10 ms, which hardly charges the slow detector, to 4 s, which fills it.
const DURATIONS: [f64; 4] = [0.01, 0.1, 1.0, 4.0];

#[test]
fn every_figure_of_a_two_stage_release_is_its_own() {
    checked((1000.0, Onset::Zero), [FAST, SLOW], &DURATIONS);
}

#[test]
fn every_figure_of_a_two_stage_release_is_its_own_at_a_peak_onset() {
    checked((4000.0, Onset::Peak), [FAST, SLOW], &DURATIONS);
}

/// A rest ends once the gain moves under 0.05 dB in a second: a tail slower than that is still
/// there when the next burst starts. The figures are of the gain as it is, held charge included.
#[test]
fn a_tail_that_outlasts_its_rest_is_read_as_it_is() {
    let slow = Stage {
        share: 0.15,
        attack: 0.3,
        release: 10.0,
    };
    checked((1000.0, Onset::Zero), [FAST, slow], &DURATIONS[1..]);
}

/// A second detector that takes longer than the burst: a gain that creeps by under 0.05 dB over
/// the burst's last tenth counts as settled, and the attack times refer to where it was.
#[test]
fn a_creeping_attack_is_timed_against_the_gain_it_reached() {
    let slow = Stage {
        share: 0.1,
        attack: 5.0,
        release: 5.0,
    };
    checked((1000.0, Onset::Zero), [FAST, slow], &DURATIONS[2..]);
}
