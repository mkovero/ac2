use super::*;

/// splitmix64 with Box–Muller: deterministic, so each series is the same on every run.
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn uniform(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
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

/// A latency level held on the stamps: from second `from` for `len` seconds.
#[derive(Clone, Copy)]
struct Swing {
    from: usize,
    len: usize,
    size: f64,
}

const NOISE_SD: f64 = 15e-6;

/// The swinging host's stamps: 15 µs of white noise, and once in each hour a latency level of
/// 50–110 µs of either sign held for 5–79 s.
fn two_level(seed: u64, hours: usize) -> (Vec<f64>, Vec<Swing>) {
    let mut rng = Rng::new(seed);
    let mut level = vec![0.0; hours * HOUR];
    let mut swings = Vec::new();
    for h in 0..hours {
        let size = (50.0 + 60.0 * rng.uniform()) * 1e-6;
        let sign = if rng.uniform() < 0.5 { -1.0 } else { 1.0 };
        let len = 5 + (75.0 * rng.uniform()) as usize;
        let from = h * HOUR + (rng.uniform() * (HOUR - len) as f64) as usize;
        level[from..from + len].fill(sign * size);
        swings.push(Swing { from, len, size });
    }
    let series = level
        .into_iter()
        .map(|l| l + NOISE_SD * rng.gaussian())
        .collect();
    (series, swings)
}

/// The spread read after each second of `series`.
fn spreads(series: &[f64]) -> Vec<f64> {
    let mut b = SpreadBlocks::new();
    series
        .iter()
        .map(|r| {
            b.push(*r);
            b.spread_s()
        })
        .collect()
}

/// Over 18 h of hourly swings the spread, once measured, reads the size of the largest swing
/// it still remembers. A swing of 12 s or more that ended at least a block and at most four
/// hours ago has [`BLOCK_RANK`] of its seconds in one remembered closed block, so the spread
/// is no less than its level less 2 sd of the noise (the 6th of 6–79 seconds at the level is
/// near or above their median). No swing that ended more than four hours and a block ago is
/// remembered, so the spread is no more than the largest level since, or the noise's own
/// figure where that is larger, plus 3 sd (the noise's top seconds over a long swing, about
/// 1.5 sd at the 6th of 79). Uniform levels of 50–110 µs put the spread at 76–128 µs over these
/// seeds: four hours hold about four swings, whose largest sits near the top of the range.
#[test]
fn two_level_swings_read_their_size() {
    const KEPT_S: usize = KEPT_BLOCKS * BLOCK_S;
    for seed in 1..=4 {
        let (series, swings) = two_level(seed, 18);
        let s = spreads(&series);
        // The largest level of the swings of `min_len` s or more that ended after
        // `ended_after` and began before `began_by` (ending, if `ended`, by then too).
        let largest = |ended_after: usize, began_by: usize, min_len: usize, ended: bool| {
            swings
                .iter()
                .filter(|w| w.len >= min_len && w.from + w.len > ended_after)
                .filter(|w| {
                    if ended {
                        w.from + w.len <= began_by
                    } else {
                        w.from < began_by
                    }
                })
                .map(|w| w.size)
                .fold(0.0, f64::max)
        };
        let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
        for (t, spread) in s.iter().enumerate().skip(HOUR) {
            let now = t + 1;
            let must = largest(
                now.saturating_sub(KEPT_S),
                now.saturating_sub(BLOCK_S),
                12,
                true,
            );
            let may =
                largest(now.saturating_sub(KEPT_S + BLOCK_S), now, 1, false).max(3.0 * NOISE_SD);
            assert!(
                *spread >= must - 2.0 * NOISE_SD && *spread <= may + 3.0 * NOISE_SD,
                "seed {seed}, {now} s: {:.1} µs, swings {:.1}–{:.1} µs",
                spread * 1e6,
                must * 1e6,
                may * 1e6
            );
            (lo, hi) = (lo.min(*spread), hi.max(*spread));
        }
        println!("seed {seed}: {:.1}–{:.1} µs", lo * 1e6, hi * 1e6);
        assert!(lo >= 70e-6 && hi <= 140e-6, "seed {seed}");
    }
}

/// A first-order Gauss–Markov wander of 20 µs sd and 100 s: the wander holds a level for far
/// longer than [`BLOCK_RANK`] seconds, so a block's figure is close to its largest excursion,
/// and the spread to the largest excursion of four hours, about 144 correlation times: the
/// expected maximum of |x| over that many is about 3.4 sd (√(2 ln 288)), 67 µs. It reads
/// 2.5–4 sd, 50–80 µs.
#[test]
fn gauss_markov_wander_reads_its_tail() {
    for seed in 1..=4 {
        let mut rng = Rng::new(seed);
        let keep = (-1.0f64 / 100.0).exp();
        let drive = 20e-6 * (1.0 - keep * keep).sqrt();
        let mut x = 20e-6 * rng.gaussian();
        let series: Vec<f64> = (0..18 * HOUR)
            .map(|_| {
                x = keep * x + drive * rng.gaussian();
                x
            })
            .collect();
        let s = spreads(&series);
        let after = &s[HOUR..];
        let (lo, hi) = after.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), x| {
            (lo.min(*x), hi.max(*x))
        });
        println!("seed {seed}: {:.1}–{:.1} µs", lo * 1e6, hi * 1e6);
        assert!(lo >= 50e-6 && hi <= 80e-6, "seed {seed}: {lo:e}–{hi:e}");
    }
}

/// Five seconds of 5 ms in a block leave its figure on the quiet seconds: at most the
/// largest of them, the five wild ones taking the five ranks above. A sixth sets it.
#[test]
fn five_wild_seconds_do_not_move_a_block() {
    let mut rng = Rng::new(7);
    let quiet: Vec<f64> = (0..BLOCK_S).map(|_| 10e-6 * rng.gaussian()).collect();
    let quiet_max = quiet.iter().fold(0.0f64, |m, r| m.max(r.abs()));
    let figure = |wild: usize| {
        let mut b = SpreadBlocks::new();
        for (i, r) in quiet.iter().enumerate() {
            b.push(if i % 100 == 50 && i / 100 < wild {
                5e-3
            } else {
                *r
            });
        }
        b.figures[0]
    };
    assert!(figure(0) > 0.0 && figure(0) < quiet_max);
    assert!(figure(5) <= quiet_max);
    assert_eq!(figure(6), 5e-3);
}

/// The start value holds until the sixth block closes, and not a second longer.
#[test]
fn start_value_holds_for_the_first_hour() {
    let mut b = SpreadBlocks::new();
    for _ in 0..MEASURED_BLOCKS * BLOCK_S - 1 {
        b.push(20e-6);
        assert!(!b.measured());
        assert_eq!(b.spread_s(), START_SPREAD_S);
    }
    b.push(20e-6);
    assert!(b.measured());
    assert_eq!(b.spread_s(), 20e-6);
    // Measured above the start value: the larger one is read even before the hour is up.
    let mut b = SpreadBlocks::new();
    (0..OPEN_MIN_S).for_each(|_| b.push(300e-6));
    assert!(!b.measured());
    assert_eq!(b.spread_s(), 300e-6);
}

/// A block's figure is read for the 24 blocks closed after it, then forgotten.
#[test]
fn a_block_is_forgotten_24_blocks_later() {
    let mut b = SpreadBlocks::new();
    (0..BLOCK_S).for_each(|_| b.push(100e-6));
    (0..MEASURED_BLOCKS * BLOCK_S).for_each(|_| b.push(10e-6));
    assert_eq!(b.spread_s(), 100e-6);
    // The 23rd block after it closes; the open 24th holds less than a minute.
    (0..(KEPT_BLOCKS - 1 - MEASURED_BLOCKS) * BLOCK_S + OPEN_MIN_S - 1).for_each(|_| b.push(10e-6));
    assert_eq!(b.spread_s(), 100e-6);
    (0..BLOCK_S - OPEN_MIN_S).for_each(|_| b.push(10e-6));
    assert_eq!(b.spread_s(), 100e-6);
    b.push(10e-6);
    assert_eq!(b.spread_s(), 10e-6);
}

/// The open block counts from its 60th second; until then only closed ones do.
#[test]
fn the_open_block_counts_from_a_minute() {
    let mut b = SpreadBlocks::new();
    (0..MEASURED_BLOCKS * BLOCK_S).for_each(|_| b.push(10e-6));
    (0..OPEN_MIN_S - 1).for_each(|_| b.push(200e-6));
    assert_eq!(b.spread_s(), 10e-6);
    b.push(200e-6);
    assert_eq!(b.spread_s(), 200e-6);
}

/// Non-finite residuals are ignored and counted; a reset forgets everything.
#[test]
fn non_finite_is_ignored_and_reset_forgets() {
    let mut b = SpreadBlocks::new();
    (0..MEASURED_BLOCKS * BLOCK_S).for_each(|_| b.push(-30e-6));
    b.push(f64::NAN);
    b.push(f64::INFINITY);
    assert_eq!(b.ignored(), 2);
    assert_eq!(b.spread_s(), 30e-6);
    b.reset();
    assert!(!b.measured());
    assert_eq!(b.ignored(), 0);
    assert_eq!(b.spread_s(), START_SPREAD_S);
}

/// Blocks close on elapsed seconds: a block mostly skipped closes without a figure, neither
/// widening the spread nor counting towards the first hour, and still ages out older ones.
#[test]
fn skipped_seconds_close_blocks_without_a_figure() {
    let mut b = SpreadBlocks::new();
    // A short block: 299 residuals of 1 ms, the rest skipped.
    (0..BLOCK_MIN_PUSHED - 1).for_each(|_| b.push(1e-3));
    (0..BLOCK_S - BLOCK_MIN_PUSHED + 1).for_each(|_| b.skip());
    assert_eq!(b.figures, [0.0; KEPT_BLOCKS]);
    (0..MEASURED_BLOCKS * BLOCK_S - 1).for_each(|_| b.push(10e-6));
    assert!(!b.measured());
    b.push(10e-6);
    assert!(b.measured());
    assert_eq!(b.spread_s(), 10e-6);
    // Exactly the minimum: the block counts.
    let mut b = SpreadBlocks::new();
    (0..BLOCK_MIN_PUSHED).for_each(|_| b.push(40e-6));
    (0..BLOCK_S - BLOCK_MIN_PUSHED).for_each(|_| b.skip());
    assert_eq!(b.figures[0], 40e-6);
    // A skipped stretch of four hours forgets every figure.
    (0..KEPT_BLOCKS * BLOCK_S).for_each(|_| b.skip());
    assert_eq!(b.figures, [0.0; KEPT_BLOCKS]);
}

/// The window's own least-squares rate through stamps of an exact clock whose level changes by
/// `delta_s` at fraction `at` of a 40 s window, ppm.
fn rate_through_level_change(delta_s: f64, at: f64) -> (f64, f64) {
    use crate::clock_rate::RateWindow;
    let rate = 48_000.0;
    let mut w = RateWindow::new(rate, 40.0, 0.05);
    let blocks = (40.0 * rate / 256.0) as u64 + 1;
    let change = (at * 40.0 * rate) as u64;
    for b in 0..blocks {
        let s = b * 256;
        let level = if s >= change { delta_s } else { 0.0 };
        let ns = ((s as f64 / rate + 1.0 + level) * 1e9) as u64;
        w.push(s, ns, false);
    }
    let r = w.rate().expect("a full window");
    (r.ppm, r.span_s)
}

/// A level change at the centre of the window moves the window's fitted rate by the factor
/// times the change over the span, and off the centre by less (6 a (1 − a)).
#[test]
fn a_level_change_at_the_centre_moves_the_fitted_rate_by_the_factor() {
    let delta = 200e-6;
    let (ppm, span) = rate_through_level_change(delta, 0.5);
    let worst = LEVEL_RATE_FACTOR * delta / span * 1e6;
    assert!(
        (ppm.abs() - worst).abs() < 0.02 * worst,
        "{ppm} ppm, {worst}"
    );
    for at in [0.1, 0.25, 0.4, 0.6, 0.9] {
        let (p, span) = rate_through_level_change(delta, at);
        let expected = 6.0 * at * (1.0 - at) * delta / span * 1e6;
        assert!(p.abs() < ppm.abs(), "{at}: {p}");
        assert!(
            (p.abs() - expected).abs() < 0.03 * worst,
            "{at}: {p}, {expected}"
        );
    }
    // The bound for a spread whose step bound is that change: base plus exactly the worst case.
    let bound = rate_bound_ppm(3.0, delta / STEP_SPREADS, span);
    assert!((bound - 3.0 - worst).abs() < 1e-9, "{bound}");
}
