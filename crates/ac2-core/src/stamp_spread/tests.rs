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

/// Seeds every randomised test runs over: consecutive, none picked.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=16;

/// Over 18 h of hourly swings the spread, once measured, reads the size of the largest swing
/// it still remembers. A swing of 5 s or more that ended at least a block and at most a day
/// ago has [`BLOCK_RANK`] of its seconds in one remembered closed block (or two of them
/// carried into it), so the spread is no less than its level less 2 sd of the noise (the 3rd
/// of 5–79 seconds at the level is near or above their median). Nothing the stamps did before
/// the last day and a block is remembered, so the spread is no more than the largest level
/// since, or the noise's own figure where that is larger, plus 3 sd (the noise's top seconds
/// over a long swing, about 2.5 sd at the 3rd of 79).
#[test]
fn two_level_swings_read_their_size() {
    const KEPT_S: usize = KEPT_BLOCKS * BLOCK_S;
    for seed in SEEDS {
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
        for (t, spread) in s.iter().enumerate().skip(HOUR) {
            let now = t + 1;
            let must = largest(
                now.saturating_sub(KEPT_S),
                now.saturating_sub(BLOCK_S),
                5,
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
        }
    }
}

/// A first-order Gauss–Markov wander of 20 µs sd and 100 s: the wander holds a level for far
/// longer than [`BLOCK_RANK`] seconds, so a block's figure is close to its largest excursion,
/// and the spread to the largest excursion since the start (18 h is inside the day's memory):
/// over n correlation times the expected maximum of |x| is about √(2 ln 2n) sd, 2.9 sd at an
/// hour (36) and 3.8 sd at 18 h (648). It reads 2.2–4.6 sd, 44–92 µs, and never falls.
#[test]
fn gauss_markov_wander_reads_its_tail() {
    for seed in SEEDS {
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
        assert!(lo >= 44e-6 && hi <= 92e-6, "seed {seed}: {lo:e}–{hi:e}");
        assert!(after.windows(2).all(|w| w[1] >= w[0]), "seed {seed}");
    }
}

/// Two wild seconds of 250 µs in a block leave its figure on the quiet seconds: at most the
/// largest of them, the two wild ones taking the ranks above. A third sets it; a third of 5 ms
/// puts the block beyond the ceiling, and it gets no figure.
#[test]
fn two_wild_seconds_do_not_move_a_block() {
    let mut rng = Rng::new(7);
    let quiet: Vec<f64> = (0..BLOCK_S).map(|_| 10e-6 * rng.gaussian()).collect();
    let quiet_max = quiet.iter().fold(0.0f64, |m, r| m.max(r.abs()));
    let figure = |wild: usize, size: f64| {
        let mut b = SpreadBlocks::new();
        for (i, r) in quiet.iter().enumerate() {
            b.push(if i % 100 == 50 && i / 100 < wild {
                size
            } else {
                *r
            });
        }
        b.figures[0]
    };
    let quiet_figure = figure(0, 0.0).expect("a full block");
    assert!(quiet_figure > 0.0 && quiet_figure < quiet_max);
    assert!(figure(2, 250e-6).expect("a full block") <= quiet_max);
    assert_eq!(figure(3, 250e-6), Some(250e-6));
    assert!(figure(2, 5e-3).expect("a full block") <= quiet_max);
    assert_eq!(figure(3, 5e-3), None);
}

/// A level held for `len` s from second `from` of quiet stamps: the figure of the block
/// it ends in (or, ending on a boundary, of the block before), the open block's once it
/// holds a minute.
fn swing_figure(from: usize, len: usize) -> f64 {
    let mut b = SpreadBlocks::new();
    let end = from + len;
    for t in 0..end.div_ceil(BLOCK_S) * BLOCK_S + OPEN_MIN_S {
        b.push(if (from..end).contains(&t) {
            200e-6
        } else {
            10e-6
        });
    }
    b.figures
        .iter()
        .flatten()
        .copied()
        .fold(b.figure_s(), f64::max)
}

/// A level held for three seconds sets the figure inside a block, at its end, or split two and
/// one across a boundary (the closing block's two seconds beyond its figure carried into the
/// next). Split one and two it does not: one second before the boundary is not told from a
/// lone wild one. Two seconds never do. A six-second swing centred on a boundary sets it too.
#[test]
fn a_three_second_level_sets_the_figure_even_across_a_boundary() {
    for from in [100, BLOCK_S - 3, BLOCK_S - 2, BLOCK_S - 5] {
        assert_eq!(swing_figure(from, 3), 200e-6, "from {from}");
        assert!(swing_figure(from, 2) < 20e-6, "from {from}");
    }
    assert!(swing_figure(BLOCK_S - 1, 3) < 20e-6);
    assert_eq!(swing_figure(BLOCK_S - 3, 6), 200e-6);
    // Six seconds past the boundary, a level of two before it is no longer carried.
    let mut b = SpreadBlocks::new();
    for t in 0..2 * BLOCK_S {
        b.push(
            if t == BLOCK_S - 7 || t == BLOCK_S - 6 || t == BLOCK_S + 100 {
                200e-6
            } else {
                10e-6
            },
        );
    }
    assert!(b.figures.iter().flatten().all(|f| *f < 20e-6));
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
    (0..OPEN_MIN_S).for_each(|_| b.push(250e-6));
    assert!(!b.measured());
    assert_eq!(b.spread_s(), 250e-6);
}

/// A block's figure is read for the [`KEPT_BLOCKS`] blocks closed after it, then forgotten.
#[test]
fn a_block_is_forgotten_a_day_later() {
    let mut b = SpreadBlocks::new();
    (0..BLOCK_S).for_each(|_| b.push(100e-6));
    (0..MEASURED_BLOCKS * BLOCK_S).for_each(|_| b.push(10e-6));
    assert_eq!(b.spread_s(), 100e-6);
    // The last block before it ages out closes; the open one holds less than a minute.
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

/// The quiet stamps of these tests: 20 µs at most, every minute alike, so every block's
/// figure is the same and a spread compared across blocks moves only with what was added.
fn periodic(t: usize) -> f64 {
    20e-6 * (std::f64::consts::TAU * t as f64 / 60.0).sin()
}

/// A rate step the servo follows: the residuals ramp to 600 µs over a minute and back over
/// three, inside one block. Beyond the ceiling it is no latency scatter: the block is set
/// aside and told once, the spread once the ramp is past the ceiling and 20 minutes on reads
/// what it did before, and the ceiling is not the rule.
#[test]
fn one_event_beyond_the_ceiling_is_set_aside_and_told_once() {
    let mut b = SpreadBlocks::new();
    (0..2 * HOUR).for_each(|t| b.push(periodic(t)));
    let before = b.spread_s();
    assert!(b.measured() && (before - 20e-6).abs() < 1e-12, "{before:e}");
    let from = 2 * HOUR + 100;
    for t in 2 * HOUR..from + 20 * 60 {
        let k = t.saturating_sub(from) as f64;
        let event = if k < 60.0 {
            600e-6 * k / 60.0
        } else {
            (600e-6 * (1.0 - (k - 60.0) / 180.0)).max(0.0)
        };
        b.push(periodic(t) + event);
        assert!(!b.beyond_ceiling(), "{t}");
        if t >= from + 40 {
            assert_eq!(b.spread_s(), before, "{t}");
        }
    }
    assert_eq!(b.set_aside(), 1);
    let told = b.take_set_aside().expect("told");
    assert!(told > SPREAD_CEILING_S, "{told:e}");
    assert_eq!(b.take_set_aside(), None);
    assert_eq!(b.spread_s(), before);
}

/// Stamps that scatter 400 µs for good from the middle of a block: within half an hour the
/// ceiling is the rule and the spread is held there, and stays, though no block has a figure
/// that far out; the text's figure is the scatter's.
#[test]
fn lasting_scatter_beyond_the_ceiling_is_held_at_it() {
    let mut b = SpreadBlocks::new();
    (0..2 * HOUR).for_each(|t| b.push(periodic(t)));
    let from = 2 * HOUR + 250;
    (2 * HOUR..from).for_each(|t| b.push(periodic(t)));
    let wide = |t: usize| 20.0 * periodic(t);
    let held = (from..from + 30 * 60).find(|t| {
        b.push(wide(*t));
        b.beyond_ceiling()
    });
    assert!(held.is_some(), "not held within 30 min");
    for t in held.expect("held") + 1..from + 5 * HOUR {
        b.push(wide(t));
        assert!(b.beyond_ceiling(), "{t}");
        assert_eq!(b.spread_s(), SPREAD_CEILING_S, "{t}");
    }
    assert!(b.beyond_s().is_some_and(|s| (s - 400e-6).abs() < 1e-12));
    // The first two blocks were set aside as events; once it is the rule, nothing is told.
    assert!(b.take_set_aside().is_some());
    assert!(b.figure_s() <= 20e-6 + 1e-12);
    // Not yet measured: the start value is under the ceiling, the ceiling still holds.
    let mut b = SpreadBlocks::new();
    (0..2 * BLOCK_S + OPEN_MIN_S).for_each(|t| b.push(wide(t)));
    assert!(!b.measured() && b.beyond_ceiling());
    assert_eq!(b.spread_s(), SPREAD_CEILING_S);
}

/// A block set aside has no figure: it does not count towards measured.
#[test]
fn a_block_set_aside_is_not_figured() {
    let mut b = SpreadBlocks::new();
    (0..(MEASURED_BLOCKS - 1) * BLOCK_S).for_each(|_| b.push(20e-6));
    (0..BLOCK_S).for_each(|_| b.push(1e-3));
    assert!(!b.measured());
    assert_eq!(b.take_set_aside(), Some(1e-3));
    assert_eq!(b.spread_s(), START_SPREAD_S);
    (0..BLOCK_S).for_each(|_| b.push(20e-6));
    assert!(b.measured());
    assert_eq!(b.spread_s(), 20e-6);
}

/// The closing block's last seconds are carried only when two of them lie beyond its own
/// figure: then two seconds there and one after the boundary set the next block's figure.
/// Seconds within the figure (an earlier swing set it) or a lone one beyond it are not carried,
/// so they and two or one lone seconds of the next block do not.
#[test]
fn only_a_level_in_progress_is_carried() {
    let next_figure = |wild: &[usize]| {
        let mut b = SpreadBlocks::new();
        for t in 0..2 * BLOCK_S {
            b.push(if wild.contains(&t) { 150e-6 } else { 10e-6 });
        }
        b.figures[1].expect("a full block")
    };
    let end = BLOCK_S - 1;
    assert_eq!(next_figure(&[end - 3, end - 1, BLOCK_S + 100]), 150e-6);
    assert_eq!(next_figure(&[end - 1, BLOCK_S + 100, BLOCK_S + 300]), 10e-6);
    // An earlier swing of 200 µs set the closing block's figure.
    let mut b = SpreadBlocks::new();
    for t in 0..2 * BLOCK_S {
        b.push(match t {
            100..=102 => 200e-6,
            _ if t == end - 3 || t == end - 1 || t == BLOCK_S + 100 => 150e-6,
            _ => 10e-6,
        });
    }
    assert_eq!(b.figures[0], Some(200e-6));
    assert_eq!(b.figures[1], Some(10e-6));
}

/// Measured means figures in memory: hours with nothing pushed age them out, and once fewer
/// than [`MEASURED_BLOCKS`] are held the start value applies again, to the second.
#[test]
fn measured_lapses_as_its_figures_age_out() {
    let mut b = SpreadBlocks::new();
    (0..MEASURED_BLOCKS * BLOCK_S).for_each(|_| b.push(20e-6));
    assert!(b.measured());
    // The first block with a figure ages out as the block a day after it closes.
    (0..(KEPT_BLOCKS + 1 - MEASURED_BLOCKS) * BLOCK_S - 1).for_each(|_| b.skip());
    assert!(b.measured());
    assert_eq!(b.spread_s(), 20e-6);
    b.skip();
    assert!(!b.measured());
    assert_eq!(b.spread_s(), START_SPREAD_S);
    // A full day of nothing forgets every figure.
    (0..KEPT_BLOCKS * BLOCK_S).for_each(|_| b.skip());
    assert_eq!(b.figures, [None; KEPT_BLOCKS]);
    assert!(!b.measured());
    // Stamps again: measured after another hour of them.
    (0..MEASURED_BLOCKS * BLOCK_S - 1).for_each(|_| b.push(20e-6));
    assert!(!b.measured());
    b.push(20e-6);
    assert!(b.measured());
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
    assert_eq!(b.figures, [None; KEPT_BLOCKS]);
    (0..MEASURED_BLOCKS * BLOCK_S - 1).for_each(|_| b.push(10e-6));
    assert!(!b.measured());
    b.push(10e-6);
    assert!(b.measured());
    assert_eq!(b.spread_s(), 10e-6);
    // Exactly the minimum: the block counts.
    let mut b = SpreadBlocks::new();
    (0..BLOCK_MIN_PUSHED).for_each(|_| b.push(40e-6));
    (0..BLOCK_S - BLOCK_MIN_PUSHED).for_each(|_| b.skip());
    assert_eq!(b.figures[0], Some(40e-6));
    // A skipped stretch of a day forgets every figure.
    (0..KEPT_BLOCKS * BLOCK_S).for_each(|_| b.skip());
    assert_eq!(b.figures, [None; KEPT_BLOCKS]);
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
