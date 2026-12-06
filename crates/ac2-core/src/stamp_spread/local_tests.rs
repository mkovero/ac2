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

/// What `series` told (one mean stamp a second, `None`: no stamp), with the second each was
/// told at; the local line after the last.
fn told(series: &[Option<f64>]) -> (Vec<(usize, Told)>, LocalLine) {
    let mut l = LocalLine::new();
    let mut out = Vec::new();
    for (k, y) in series.iter().enumerate() {
        match y {
            Some(y) => {
                if let Some(t) = l.push(second(k, *y)) {
                    out.push((k, t));
                }
            }
            None => l.skip(),
        }
    }
    (out, l)
}

/// The breaks declared over `series`, with the second each was declared at, nothing else
/// told; the local line after the last.
fn run(series: &[Option<f64>]) -> (Vec<(usize, Break)>, LocalLine) {
    let (out, l) = told(series);
    let breaks = out
        .into_iter()
        .map(|(k, t)| match t {
            Told::Moved(b) => (k, b),
            Told::RanAway(r) => panic!("ran away at {k}: {r:?}"),
        })
        .collect();
    (breaks, l)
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
        assert!(!b.during_fill);
        // A first-hour stream: the start value, so a bound of 1.2 ms.
        assert!(!l.block.measured());
        assert!((b.bound_s - 1.2e-3).abs() < 1e-9);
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
    for seed in 1..=16 {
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
        assert!((60e-6..=170e-6).contains(&spread), "seed {seed}: {spread}");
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

/// A move while the line fills is told too: it starts the fill over, and once the two
/// seconds after its first agree it is declared against the mean of the seconds held before
/// it, the size said to be less sure. A second move in the next fill likewise. The block is
/// cut at each, so the local spread over the next hours is what the same stamps read without
/// them.
#[test]
fn a_move_while_the_line_fills_is_told() {
    let n = 2 * HOUR;
    let quiet = noise(8, n);
    let mut s = quiet.clone();
    s[5..].iter_mut().for_each(|y| *y = y.map(|y| y + 23.35e-3));
    s[14..].iter_mut().for_each(|y| *y = y.map(|y| y - 10e-3));
    let (told, l) = run(&s);
    let at: Vec<(usize, u64)> = told.iter().map(|t| (t.0, t.1.from / RATE)).collect();
    assert_eq!(at, [(7, 5), (16, 14)], "{told:?}");
    assert!(told.iter().all(|t| t.1.during_fill));
    assert!((told[0].1.size_s - 23.35e-3).abs() < 50e-6, "{told:?}");
    assert!((told[1].1.size_s + 10e-3).abs() < 50e-6, "{told:?}");
    assert_eq!(l.watch.accepted(), crate::stamp_spread::TRAILING_S);
    let (_, alone) = run(&quiet);
    let (moved, quiet) = (l.block.figure_s(), alone.block.figure_s());
    assert!(l.block.measured());
    assert!(
        (moved - quiet).abs() <= 0.1 * quiet,
        "{moved:e} vs {quiet:e}"
    );
}

/// A move that falls half way through a second leaves that second's mean half way: the size
/// is the agreeing seconds' after it, not the run's mean.
#[test]
fn a_move_inside_a_second_reads_its_full_size() {
    for size in [23.35e-3, -23.35e-3] {
        let mut s = noise(3, 2_000);
        s[1_000] = s[1_000].map(|y| y + size / 2.0);
        s[1_001..].iter_mut().for_each(|y| *y = y.map(|y| y + size));
        let (told, _) = run(&s);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].0, told[0].1.from), (1_002, 1_000 * RATE));
        assert!((told[0].1.size_s - size).abs() < 100e-6, "{told:?}");
    }
}

/// The stamps gain 200 ppm on the count for good, on a measured quiet stream: each second's
/// residual grows by 200 µs, more than two spreads, so no two agree and no break is declared.
/// Ten seconds beyond the bound restart the line, told within 13 s of the change with its
/// rate; the line follows the new rate from there, and a move a minute later is caught. The
/// change's first two seconds (200 and 400 µs) lie inside the bound of 0.5 ms and are taken
/// into the line, tilting it by some 25 ppm: the bound is crossed at the fourth second, and
/// the rate against the line before reads that much less than the change.
#[test]
fn stamps_that_run_away_restart_the_line() {
    let mut s = noise(10, HOUR + 200);
    let from = HOUR + 20;
    for (k, y) in s.iter_mut().enumerate().skip(from) {
        *y = y.map(|y| y + 200e-6 * (k - from) as f64);
    }
    s[from + 70..]
        .iter_mut()
        .for_each(|y| *y = y.map(|y| y + 23.35e-3));
    let (told, l) = told(&s);
    assert_eq!(told.len(), 2, "{told:?}");
    let Told::RanAway(r) = told[0].1 else {
        panic!("{told:?}");
    };
    assert!(told[0].0 <= from + 13, "{told:?}");
    assert!((160.0..=200.0).contains(&r.ppm), "{r:?}");
    let Told::Moved(b) = told[1].1 else {
        panic!("{told:?}");
    };
    assert_eq!(told[1].0, from + 72);
    assert!((b.size_s - 23.35e-3).abs() < 100e-6, "{b:?}");
    assert!(l.block.measured());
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

/// `ys` (s, one a second) through a [`LineBlock`] for one block: the figure it closed with.
fn block_figure(ys: &[f64]) -> f64 {
    assert_eq!(ys.len(), BLOCK_S);
    let mut b = LineBlock::new();
    for (k, y) in ys.iter().enumerate() {
        let s = second(k, *y);
        b.push(s.x_ns, s.y_ns);
    }
    b.figure_s()
}

/// The figure of `ys` about one least-squares line: the third-largest |residual|.
fn one_line_figure(ys: &[f64]) -> f64 {
    let n = ys.len() as f64;
    let mx = (n - 1.0) / 2.0;
    let my = ys.iter().sum::<f64>() / n;
    let (sxx, sxy) = ys.iter().enumerate().fold((0.0, 0.0), |(a, b), (k, y)| {
        let x = k as f64 - mx;
        (a + x * x, b + x * (y - my))
    });
    let slope = sxy / sxx;
    let mut r: Vec<f64> = (ys.iter().enumerate())
        .map(|(k, y)| (y - my - slope * (k as f64 - mx)).abs())
        .collect();
    r.sort_by(|a, b| b.total_cmp(a));
    r[crate::stamp_spread::BLOCK_RANK - 1]
}

fn white(seed: u64, sd: f64) -> Vec<f64> {
    let mut rng = Rng(seed);
    (0..BLOCK_S).map(|_| sd * rng.gaussian()).collect()
}

/// Scatter without a level change keeps its one-line figure: white scatter, swings of the
/// latency over two minutes and over the whole block, and a swing held for a minute that
/// comes back. Two lines through them fit a few per cent of the scatter at most, far from
/// the half that would be taken.
#[test]
fn scatter_without_a_level_change_keeps_its_figure() {
    for seed in 1..=20 {
        let w = white(seed, 30e-6);
        let swing: Vec<f64> = (w.iter().enumerate())
            .map(|(k, n)| 50e-6 * (std::f64::consts::TAU * k as f64 / 120.0).sin() + n / 3.0)
            .collect();
        let slow: Vec<f64> = (w.iter().enumerate())
            .map(|(k, n)| 50e-6 * (std::f64::consts::TAU * k as f64 / 600.0).sin() + n / 3.0)
            .collect();
        let held: Vec<f64> = (w.iter().enumerate())
            .map(|(k, n)| n / 2.0 + if (200..260).contains(&k) { 80e-6 } else { 0.0 })
            .collect();
        for (what, ys) in [
            ("white", &w),
            ("swing", &swing),
            ("slow", &slow),
            ("held", &held),
        ] {
            let (got, one) = (block_figure(ys), one_line_figure(ys));
            assert!(
                (got - one).abs() <= 0.03 * one,
                "seed {seed}, {what}: {got:e} against {one:e}"
            );
        }
    }
}

/// A level change of 0.33 ms inside a block over scatter whose figure is some 30 µs (10 µs
/// sd), under the break bound and told by nothing: one line through it leaves residuals near
/// 165 µs; split at the change, the figure is the scatter's own. (Over scatter three times
/// that, a figure near 100 µs, one line reads some 200 µs and two lines are not taken: a
/// change under twice the scatter's figure inflates it by less than twice.)
#[test]
fn a_level_change_inside_a_block_is_not_read_as_scatter() {
    for seed in 1..=20 {
        for at in [300, 100, 500] {
            let w = white(seed, 10e-6);
            let ys: Vec<f64> = (w.iter().enumerate())
                .map(|(k, n)| n + if k >= at { 0.33e-3 } else { 0.0 })
                .collect();
            let one = one_line_figure(&ys);
            assert!(one > 100e-6, "seed {seed}, {at}: {one:e}");
            let (got, own) = (block_figure(&ys), block_figure(&w));
            assert!(
                got <= 1.2 * own && got >= 0.8 * own,
                "seed {seed}, {at}: {got:e} against the scatter's {own:e}"
            );
        }
    }
}

/// Stamps drifting 100 ppm against the count while the line fills, one second 2 ms out after
/// twelve held: judged against those twelve's mean, the seconds after it would read 750 µs and
/// more off and make a move of nothing; against the line through them they read nothing.
#[test]
fn a_spike_while_the_line_fills_on_drifting_stamps_is_no_move() {
    let mut w = BreakWatch::new();
    let told: Vec<_> = (0..40)
        .filter_map(|k| {
            let y = 100e-6 * k as f64 + if k == 12 { 2e-3 } else { 0.0 };
            w.push(second(k, y), 60e-6).map(|t| (k, t))
        })
        .collect();
    assert!(told.is_empty(), "{told:?}");
}

/// …while a real move of 2 ms at the same point is told, at its full size.
#[test]
fn a_move_while_the_line_fills_on_drifting_stamps_is_told() {
    let mut w = BreakWatch::new();
    let told: Vec<_> = (0..40)
        .filter_map(|k| {
            let y = 100e-6 * k as f64 + if k >= 12 { 2e-3 } else { 0.0 };
            w.push(second(k, y), 60e-6).map(|t| (k, t))
        })
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    let Told::Moved(m) = told[0].1 else {
        panic!("{told:?}");
    };
    assert_eq!(m.from, 12 * RATE);
    assert!(m.during_fill);
    assert!((m.size_s - 2e-3).abs() < 50e-6, "{m:?}");
}
