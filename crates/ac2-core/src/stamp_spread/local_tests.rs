use super::*;
use crate::stamp_spread::BLOCK_S;

/// splitmix64 with Box–Muller: deterministic, so each series is the same on every run.
struct Rng(u64);

impl Rng {
    fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn gaussian(&mut self) -> f64 {
        let r = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        r * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

const HOUR: usize = 3600;
const RATE: u64 = 96_000;
/// One second's mean stamp scatter: a few hundred blocks' wake latency averaged.
const NOISE_SD: f64 = 15e-6;
/// The stamps' offset from the count at the stream's open: a boot-time clock's hours.
const Y0_NS: i64 = 12 * 3_600_000_000_000;

fn second(k: usize, y_s: f64) -> Second {
    Second {
        from: k as u64 * RATE,
        x_ns: k as i64 * 1_000_000_000,
        y_ns: Y0_NS + (y_s * 1e9).round() as i64,
    }
}

/// The breaks declared over `series` (one mean stamp a second, `None`: no stamp), with the
/// second each was declared at; the local line after the last.
fn run(series: &[Option<f64>]) -> (Vec<(usize, Break)>, LocalLine) {
    let mut l = LocalLine::new();
    let mut out = Vec::new();
    for (k, y) in series.iter().enumerate() {
        match y {
            Some(y) => {
                if let Some(b) = l.push(second(k, *y)) {
                    out.push((k, b));
                }
            }
            None => l.skip(),
        }
    }
    (out, l)
}

fn noise(seed: u64, n: usize) -> Vec<Option<f64>> {
    let mut rng = Rng(seed);
    (0..n).map(|_| Some(NOISE_SD * rng.gaussian())).collect()
}

/// A move of ±23.35 ms at second 1000 with nothing else to say so: declared at the third
/// second beyond the bound, from the first, its size to within 50 µs.
#[test]
fn a_move_of_either_sign_is_declared_at_its_third_second() {
    for (seed, size) in [(1, 23.35e-3), (2, -23.35e-3)] {
        let mut s = noise(seed, 2_000);
        s[1_000..].iter_mut().for_each(|y| *y = y.map(|y| y + size));
        let (told, l) = run(&s);
        assert_eq!(told.len(), 1, "{size}: {told:?}");
        let (at, b) = told[0];
        assert_eq!(at, 1_002, "{size}");
        assert_eq!(b.from, 1_000 * RATE);
        assert!((b.size_s - size).abs() < 50e-6, "{size}: {}", b.size_s);
        assert_eq!(b.bound_s, break_bound_s(b.spread_s));
        // A first-hour stream: the start value, so a bound of 1.2 ms.
        assert!(!l.block.measured());
        assert!((b.bound_s - 1.2e-3).abs() < 1e-9);
        println!("{size}: {:.1} µs off", (b.size_s - size) * 1e6);
    }
}

/// A 30 ms stall the stamps come back from after two seconds is no break.
#[test]
fn an_excursion_that_returns_within_two_seconds_is_no_break() {
    let mut s = noise(4, 600);
    for y in &mut s[300..302] {
        *y = y.map(|y| y + 30e-3);
    }
    assert!(run(&s).0.is_empty());
    // Two missing seconds between two beyond: the run ends at the hole.
    let mut s = noise(5, 600);
    s[300] = s[300].map(|y| y + 30e-3);
    s[301] = None;
    s[302] = None;
    s[303] = s[303].map(|y| y + 30e-3);
    s[304] = s[304].map(|y| y + 30e-3);
    assert!(run(&s).0.is_empty());
}

/// One missing second inside the run neither counts nor ends it: declared a second later.
#[test]
fn one_missing_second_inside_the_run_is_passed_over() {
    let mut s = noise(6, 600);
    s[300..]
        .iter_mut()
        .for_each(|y| *y = y.map(|y| y + 23.35e-3));
    s[301] = None;
    let told = run(&s).0;
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].0, told[0].1.from), (303, 300 * RATE));
}

/// The swinging host's stamps: a latency level of 50–144 µs of either sign held for 5–79 s
/// once an hour, the crystal 1 ppm off with a slow wander of its rate, over 18 hours: never a
/// break, and the local spread reads about the swings' size.
#[test]
fn latency_swings_and_crystal_drift_never_trip() {
    for seed in 1..=3 {
        let mut rng = Rng(seed);
        let n = 18 * HOUR;
        let mut level = vec![0.0; n];
        for h in 0..18 {
            let size = (50.0 + 94.0 * rng.uniform()) * 1e-6;
            let sign = if rng.uniform() < 0.5 { -1.0 } else { 1.0 };
            let len = 5 + (75.0 * rng.uniform()) as usize;
            let from = h * HOUR + (rng.uniform() * (HOUR - len) as f64) as usize;
            level[from..from + len].fill(sign * size);
        }
        let s: Vec<Option<f64>> = (0..n)
            .map(|k| {
                let t = k as f64;
                // 1 ppm, its rate wandering by 0.05 ppm over hours.
                let drift = 1e-6 * t + 0.05e-6 * 3_600.0 * (t / 7_200.0).sin();
                Some(drift + level[k] + NOISE_SD * rng.gaussian())
            })
            .collect();
        let (told, l) = run(&s);
        assert!(told.is_empty(), "seed {seed}: {told:?}");
        let (spread, measured) = l.spread();
        assert!(measured);
        println!(
            "seed {seed}: spread {:.1} µs, bound {:.0} µs",
            spread * 1e6,
            l.bound_s() * 1e6
        );
        assert!((60e-6..=170e-6).contains(&spread), "{spread}");
    }
}

/// A stream with a measured spread of ~50 µs tells one lost 64-frame period at 96 kHz.
#[test]
fn a_measured_quiet_stream_tells_one_lost_short_period() {
    let mut s = noise(7, 2 * HOUR);
    let lost = 64.0 / 96_000.0;
    s[HOUR + 500..]
        .iter_mut()
        .for_each(|y| *y = y.map(|y| y + lost));
    let (told, _) = run(&s);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].0, HOUR + 502);
    assert_eq!(told[0].1.bound_s, BREAK_FLOOR_S);
}

/// Nothing is declared before sixteen seconds are accepted, and a move while filling starts
/// the fill over rather than reading later as a move back.
#[test]
fn nothing_before_sixteen_accepted_seconds() {
    let mut s = noise(8, 400);
    s[5..].iter_mut().for_each(|y| *y = y.map(|y| y + 23.35e-3));
    s[14..].iter_mut().for_each(|y| *y = y.map(|y| y - 10e-3));
    let (told, l) = run(&s);
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(l.watch.accepted(), crate::stamp_spread::TRAILING_S);
}

/// After a break the line restarts from the new level: the next move is caught too, and the
/// block's fit is cut where each began, so neither reads as scatter.
#[test]
fn after_a_break_the_next_is_caught() {
    let mut s = noise(9, 3 * BLOCK_S);
    s[400..]
        .iter_mut()
        .for_each(|y| *y = y.map(|y| y + 23.35e-3));
    s[450..].iter_mut().for_each(|y| *y = y.map(|y| y - 5e-3));
    s[1_300..].iter_mut().for_each(|y| *y = y.map(|y| y + 2e-3));
    let (told, l) = run(&s);
    let at: Vec<usize> = told.iter().map(|t| t.0).collect();
    assert_eq!(at, [402, 452, 1_302], "{told:?}");
    assert!((told[1].1.size_s + 5e-3).abs() < 50e-6);
    // The blocks were fitted on each side of the cuts: their figures are the noise's.
    assert!(l.block.spread_s() <= crate::stamp_spread::START_SPREAD_S);
}
