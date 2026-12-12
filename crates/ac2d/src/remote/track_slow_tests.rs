//! The slow cross-rate window: small rate steps told once it spans its window, the short and
//! long windows unwidened before that and widened from then on.

use super::*;
use crate::remote::track::windows::CROSS_SLOW_S;
use ac2_core::stamp_spread::{START_SPREAD_S, slow_rate_bound_ppm};

/// The rate the relation starts at, ppm: [`Sim::measuring`]'s.
const FROM_PPM: f64 = 7.0;

/// Whether `s` re-acquired within `secs` after its rate stepped by `by` ppm: the second, the
/// span of the window that told it, and the servo's rate each second before.
fn told_after(s: &mut Sim, by: f64, secs: u32) -> (Option<(u32, f64)>, Vec<f64>) {
    s.step(FROM_PPM + by);
    let mut servo = Vec::new();
    let at = (1..=secs).find(|_| {
        servo.push(s.report().status.rate_ppm.unwrap_or(FROM_PPM));
        s.run_late(1.0, 0.0);
        s.report().reacquired > 0
    });
    let span = at.map(|n| (n, s.t.told_span_s.expect("a window told it")));
    (span, servo)
}

/// A full slow window's least-squares rate a fraction `a` of its span after a rate step of
/// `r`: the slope of a ramp starting at the window's fraction 1 − a.
fn slow_reads(r: f64, a: f64) -> f64 {
    let a = a.clamp(0.0, 1.0);
    r * (3.0 * a * a - 2.0 * a * a * a)
}

/// The slow window's rate less the servo's, ppm, `n` s after a step of `r` ppm, the servo's
/// rate each second in `servo`.
fn gap(r: f64, n: usize, servo: &[f64]) -> f64 {
    slow_reads(r, n as f64 / CROSS_SLOW_S) - (servo[n - 1] - FROM_PPM)
}

/// A 5 ppm step on a quiet relation in its first hour (its spread the start value, so the
/// short and long windows widened to 17.1 and 11.4 ppm): the slow window tells it, at the
/// second its fit and the servo's slow following predict, within 30 s. The servo follows
/// such a step at a few tenths of it per ten minutes, so the gap between the window and the
/// servo peaks at about 0.55 times the step, some 500 s after it.
#[test]
fn a_5_ppm_step_in_the_first_hour_is_told_by_the_slow_window() {
    let bound = slow_rate_bound_ppm(BOUND_PPM, START_SPREAD_S, CROSS_SLOW_S);
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(1200, 0.0), 0);
        assert!(!s.spread().measured);
        let (told, mut servo) = told_after(&mut s, 5.0, 900);
        // The servo's rate past the second it was told, on as it went over the last minute.
        let k = servo.len();
        let slope = (servo[k - 1] - servo[k.saturating_sub(61)]) / 60.0;
        let last = servo[k - 1];
        servo.extend((1..=60).map(|j| last + slope * f64::from(j)));
        let want = (1..=servo.len()).find(|&n| gap(5.0, n, &servo) > bound);
        let what = format!("seed {seed}: told {told:?}, predicted {want:?}");
        let (n, span) = told.expect(&what);
        assert!(span >= CROSS_SLOW_S - 1.0, "{what}");
        let want = want.expect(&what);
        assert!((n as usize).abs_diff(want) <= 30, "{what}");
    });
}

/// A 3.5 ppm step in the first hour, after the first ten minutes, is told by no window: the
/// widened short and long bounds (17.1, 11.4 ppm) are far beyond it, and the servo, following
/// it at a few tenths per ten minutes, stays within the slow window's 2.4 ppm (the gap peaks
/// near 0.55 times the step, 1.9 ppm). The servo carries it as phase instead: the stamps lag
/// its line by some 600 µs at ten minutes while its rate closes on the step over the next
/// tens of minutes.
#[test]
fn a_3_5_ppm_step_in_the_first_hour_is_followed_as_phase() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(1200, 0.0), 0);
        let (told, servo) = told_after(&mut s, 3.5, 900);
        assert_eq!(told, None, "seed {seed}");
        let most = (1..=servo.len())
            .map(|n| gap(3.5, n, &servo))
            .fold(0.0, f64::max);
        assert!((1.5..2.3).contains(&most), "seed {seed}: {most}");
    });
}

/// A 3.5 ppm step in the relation's first ten minutes, the slow window not yet full: the
/// short and long windows' unwidened bounds (3 and 2 ppm) tell it within a minute.
#[test]
fn a_3_5_ppm_step_in_the_first_ten_minutes_is_told_unwidened() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(300, 0.0), 0);
        let (told, _) = told_after(&mut s, 3.5, 120);
        let (n, span) = told.unwrap_or_else(|| panic!("seed {seed}: not told"));
        assert!(n <= 60 && span <= 60.5, "seed {seed}: {n} s, {span} s");
    });
}

/// A 20 ppm step in the first hour with the slow window full: told by the short window
/// against its bound widened by the start spread (17.1 ppm), within 40 s. On a measured
/// spread the bound is narrower and the step is told sooner
/// (`a_20_ppm_rate_step_on_a_swinging_relation_reacquires`).
#[test]
fn a_20_ppm_step_with_the_slow_window_full_is_told_by_the_short_window() {
    per_seed(|seed| {
        let mut s = Sim::quiet(seed);
        assert_eq!(s.steps_over(1200, 0.0), 0);
        let (told, _) = told_after(&mut s, 20.0, 60);
        let (n, span) = told.unwrap_or_else(|| panic!("seed {seed}: not told"));
        assert!(n <= 40 && span <= 40.5, "seed {seed}: {n} s, {span} s");
    });
}

/// A latency swing of 110 µs for a minute in the relation's first ten minutes, either way:
/// the unwidened windows may take its tilt for a rate step, once at most.
#[test]
fn a_swing_in_the_first_ten_minutes_reacquires_once_at_most() {
    per_seed(|seed| {
        for late in [110e-6, -110e-6] {
            let mut s = Sim::quiet(seed);
            s.steps_over(200, 0.0);
            s.steps_over(60, late);
            s.steps_over(600, 0.0);
            let n = s.report().reacquired;
            assert!(n <= 1, "seed {seed}, {late}: {n}");
        }
    });
}

/// Sixteen hours of the swinging host's stamps (a swing an hour): past the first ten minutes,
/// with the slow window full, no swing is a re-acquire nor a step.
#[test]
fn a_swinging_relation_reacquires_on_no_swing_once_the_slow_window_is_full() {
    per_seed(|seed| {
        let noise = StampNoise::new(seed, RATE, SPREAD_FRAMES)
            .wander(15e-6)
            .swinging();
        let mut s = Sim::measuring(noise);
        s.steps_over(CROSS_SLOW_S as u32, 0.0);
        let early = s.report().reacquired;
        assert!(early <= 1, "seed {seed}: {early}");
        assert_eq!(s.steps_over(16 * 3600, 0.0), 0, "seed {seed}");
        assert_eq!(s.report().reacquired, early, "seed {seed}");
    });
}

impl Sim {
    /// How far the servo places this rig's newest sample from where the clocks have it, s;
    /// `None` while it places none.
    fn off_s(&mut self) -> Option<f64> {
        let l = self.latest();
        let truth = self.origin.0 as f64 + (l as f64 - self.origin.1) * (1.0 + self.ppm * 1e-6);
        let (pos, _) = self.t.block(l, 1)?.ok()?;
        Some((pos.index() as f64 + pos.fraction() - truth) / f64::from(RATE))
    }
}

/// A re-acquire resets the servo but not the windows: for ten minutes the slow window spans
/// the reset and does not count, the short and long windows staying widened (17.1 and
/// 11.4 ppm on a quiet first-hour relation). A step under them 100 s after a 20 ppm one was
/// told is not told again at once; the servo's loop follows it, trailing the stamps by up to
/// a few hundred µs for minutes. Through all of it the lag stated with the spread covers how
/// far the placement truly is off, so a delay read across the rigs meanwhile is not stated
/// better than it is.
#[test]
fn a_step_followed_after_a_reacquire_is_within_the_lag_stated() {
    per_seed(|seed| {
        for by in [10.0, -10.0, 15.0, 5.0] {
            let mut s = Sim::quiet(seed);
            assert_eq!(s.steps_over(1200, 0.0), 0);
            let (told, _) = told_after(&mut s, 20.0, 60);
            assert!(told.is_some(), "seed {seed}: the 20 ppm step not told");
            s.steps_over(100, 0.0);
            assert_eq!(s.report().reacquired, 1, "seed {seed}");
            s.step(FROM_PPM + 20.0 + by);
            let mut most = 0.0f64;
            for n in 1..=1500 {
                s.run_late(1.0, 0.0);
                let Some(off) = s.off_s() else { continue };
                let r = s.report();
                if n <= 60 {
                    assert_eq!(r.reacquired, 1, "seed {seed}, {by}: told at {n} s");
                }
                let stated = r.lag_s.expect("acquired") + s.spread().s;
                assert!(
                    off.abs() <= stated,
                    "seed {seed}, {by} ppm, {n} s: {off} off, {stated} stated"
                );
                most = most.max(off.abs());
            }
            // The follow is not free: without the stated lag it would read as scatter alone.
            assert!(most > s.spread().s.min(80e-6), "seed {seed}, {by}: {most}");
        }
    });
}

/// A loaded host's stamps swing 120 to 140 µs within 40 s, which reads 3 ppm and more on the
/// short window. After a re-acquire, the slow window spanning the reset for ten minutes, the
/// swings are inside the widened bounds: none is a re-acquire. Held to the base bounds
/// there, each one was, and each re-acquire began the ten minutes again.
#[test]
fn swings_after_a_reacquire_are_no_further_reacquires() {
    per_seed(|seed| {
        for late in [120e-6, -120e-6, 140e-6, -140e-6] {
            let mut s = Sim::quiet(seed);
            assert_eq!(s.steps_over(1200, 0.0), 0);
            let (told, _) = told_after(&mut s, 20.0, 60);
            assert!(told.is_some(), "seed {seed}: the 20 ppm step not told");
            for _ in 0..6 {
                s.steps_over(40, late);
                s.steps_over(50, 0.0);
            }
            assert_eq!(s.report().reacquired, 1, "seed {seed}, {late}");
        }
    });
}
