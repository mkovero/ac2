use super::*;

const SECOND: Time = Time::Seconds(1.0);

fn step(level_dbfs: f64, burst_s: f64) -> JudgedStep {
    JudgedStep {
        level_dbfs,
        burst_s,
        recovered: true,
    }
}

/// 8 dB of gain reduction with every time read: τ 1 s in and out, no drift.
fn row() -> JudgedRow {
    JudgedRow {
        gr_end: Some(8.0),
        gr_settled: Some(8.0),
        attack_tau: SECOND,
        attack_2db: SECOND,
        settle_0_5db: SECOND,
        release_tau: SECOND,
        recovery_2db: SECOND,
        recovery_0_5db: Time::CantTell,
        drift: Some(0.0),
    }
}

fn drifting(d: f64) -> JudgedRow {
    JudgedRow {
        drift: Some(d),
        ..row()
    }
}

fn blind() -> JudgedRow {
    let t = Time::CantTell;
    JudgedRow {
        attack_tau: t,
        attack_2db: t,
        settle_0_5db: t,
        release_tau: t,
        recovery_2db: t,
        recovery_0_5db: t,
        ..row()
    }
}

fn flat() -> JudgedRow {
    JudgedRow {
        gr_end: Some(0.0),
        gr_settled: Some(0.0),
        attack_tau: Time::NoGainReduction,
        ..row()
    }
}

fn silent() -> JudgedRow {
    JudgedRow {
        gr_end: None,
        gr_settled: None,
        drift: None,
        ..blind()
    }
}

fn baseline(r: JudgedRow) -> Baseline {
    judge(&[step(-8.0, 1.0)], &[r]).steps[0].0
}

/// A release τ of 1 s leaves 0.05 dB, so the baseline moved beyond 2 · 0.05 + 0.1 = 0.2 dB,
/// up or down.
#[test]
fn a_baseline_moved_beyond_twice_its_releases_residual() {
    for d in [0.19, -0.19] {
        assert_eq!(baseline(drifting(d)), Baseline::Steady);
    }
    for d in [0.21, -0.21] {
        assert_eq!(baseline(drifting(d)), Baseline::Moved(d));
    }
}

/// From `0.5·e²` dB of gain reduction an exponential tail is at 0.5 dB after two time
/// constants: 10 s of recovery is a τ of 5 s, a limit of 0.6 dB. The longest of the two
/// readings counts, over every step of the level and no other's.
#[test]
fn the_tail_is_the_longest_read_at_the_level() {
    let slow = |d| JudgedRow {
        gr_end: Some(0.5 * 2f64.exp()),
        recovery_0_5db: Time::Seconds(10.0),
        ..drifting(d)
    };
    assert_eq!(baseline(slow(0.59)), Baseline::Steady);
    assert_eq!(baseline(slow(0.61)), Baseline::Moved(0.61));
    let j = judge(
        &[step(-8.0, 0.1), step(-8.0, 1.0), step(-14.0, 1.0)],
        &[slow(0.0), drifting(0.5), drifting(0.5)],
    );
    let steps: Vec<Baseline> = j.steps.iter().map(|s| s.0).collect();
    assert_eq!(
        steps,
        [Baseline::Steady, Baseline::Steady, Baseline::Moved(0.5)]
    );
    // Under 1 dB of gain reduction the recovery says nothing of the tail.
    let small = JudgedRow {
        gr_end: Some(0.99),
        release_tau: Time::WithinPeriod,
        recovery_0_5db: Time::Seconds(10.0),
        ..row()
    };
    assert_eq!(baseline(small), Baseline::CantTell);
}

#[test]
fn a_baseline_without_evidence_is_not_judged() {
    assert_eq!(baseline(silent()), Baseline::CantTell);
    let long = JudgedStep {
        recovered: false,
        ..step(-8.0, 1.0)
    };
    assert_eq!(
        judge(&[long], &[drifting(3.0)]).steps[0].0,
        Baseline::NotRecovered
    );
}

/// A processor that took no gain away has none to give back: a rest that ran to its longest
/// (the gain's readings never stood still) is not one it failed to recover in.
#[test]
fn without_gain_reduction_there_is_nothing_to_recover_from() {
    let long = JudgedStep {
        recovered: false,
        ..step(-8.0, 1.0)
    };
    let none = JudgedRow {
        release_tau: Time::NoGainReduction,
        recovery_2db: Time::NoGainReduction,
        recovery_0_5db: Time::NoGainReduction,
        ..flat()
    };
    assert_eq!(judge(&[long], &[none]).steps[0].0, Baseline::CantTell);
    // Of two inputs in one run, each is judged by its own gain reduction.
    assert_eq!(judge(&[long], &[row()]).steps[0].0, Baseline::NotRecovered);
}

#[test]
fn the_step_after_a_moved_one_is_flagged_too() {
    let steps = [-20.0, -14.0, -8.0, -2.0].map(|l| step(l, 1.0));
    let rows = [0.0, 0.9, 0.0, 0.0].map(drifting);
    let flags: Vec<bool> = judge(&steps, &rows).steps.iter().map(|s| s.1).collect();
    assert_eq!(flags, [false, true, true, false]);
}

#[test]
fn each_level_says_what_its_steps_show() {
    let steps = [-2.0, -8.0, -14.0, -20.0, -2.0].map(|l| step(l, 1.0));
    let rows = [flat(), blind(), flat(), silent(), row()];
    let j = judge(&steps, &rows);
    assert_eq!(
        j.levels,
        [
            (-20.0, LevelSays::NoSignal),
            (-14.0, LevelSays::NoGainReduction),
            (-8.0, LevelSays::CantTell),
            // One step with an attack is enough.
            (-2.0, LevelSays::GainReduction),
        ]
    );
    // Only from the levels that reduce gain.
    assert_eq!(
        j.reduction,
        Reduction::Reached {
            gr_db: 8.0,
            level_dbfs: -2.0,
            settled: true
        }
    );
    assert_eq!(judge(&steps[2..3], &rows[2..3]).reduction, Reduction::None);
}

/// A gain still well below its baseline at the rest's end is on its way back.
#[test]
fn a_gain_still_down_is_a_reduction_though_nothing_is_timed() {
    let says = |d| {
        let r = JudgedRow {
            drift: Some(d),
            ..blind()
        };
        judge(&[step(-8.0, 1.0)], &[r]).levels[0].1
    };
    assert_eq!(says(-0.99), LevelSays::CantTell);
    assert_eq!(says(-1.0), LevelSays::GainReduction);
}

/// A settled reading counts before a larger one at a burst's end.
#[test]
fn the_largest_reduction_is_a_settled_one_where_there_is_one() {
    let gr = |end, settled| JudgedRow {
        gr_end: Some(end),
        gr_settled: settled,
        ..row()
    };
    let steps = [step(-14.0, 1.0), step(-8.0, 1.0)];
    let of = |rows: [JudgedRow; 2]| judge(&steps, &rows).reduction;
    let reached = |gr_db, level_dbfs, settled| Reduction::Reached {
        gr_db,
        level_dbfs,
        settled,
    };
    assert_eq!(
        of([gr(3.0, Some(4.0)), gr(9.0, None)]),
        reached(4.0, -14.0, true)
    );
    assert_eq!(
        of([gr(3.0, None), gr(9.0, None)]),
        reached(9.0, -8.0, false)
    );
}

/// The longer half of a level's bursts, in whatever order they were played: three of five,
/// whose median one noisy reading does not move; the mean of the two of four.
#[test]
fn ringing_is_the_median_drift_after_the_longer_bursts() {
    let of = |played: &[(f64, f64)]| {
        let steps: Vec<JudgedStep> = played.iter().map(|p| step(-8.0, p.0)).collect();
        let rows: Vec<JudgedRow> = played.iter().map(|p| drifting(p.1)).collect();
        judge(&steps, &rows).reduction
    };
    let five = [(3.0, 9.0), (0.1, 0.0), (1.0, 2.5), (0.01, 0.0), (0.3, 2.0)];
    assert_eq!(of(&five), Reduction::Ringing(2.5));
    let four = [(3.0, 1.5), (0.1, 0.0), (1.0, 0.75), (0.01, 0.0)];
    assert_eq!(of(&four), Reduction::Ringing(1.125));
    let noisy = [(3.0, 9.0), (0.1, 0.0), (1.0, 0.0), (0.01, 0.0), (0.3, 0.0)];
    assert!(matches!(of(&noisy), Reduction::Reached { .. }));
    // Without a gain reduction there is nothing the ringing could be mistaken for.
    let gate = JudgedRow {
        drift: Some(20.0),
        ..flat()
    };
    assert_eq!(
        judge(&[step(-8.0, 1.0)], &[gate]).reduction,
        Reduction::None
    );
}

#[test]
fn nothing_played_judges_nothing() {
    let j = judge(&[], &[]);
    assert_eq!((j.steps.len(), j.levels.len()), (0, 0));
    assert_eq!(j.reduction, Reduction::None);
    // A level played without a row has no signal.
    let j = judge(&[step(-8.0, 1.0)], &[]);
    assert_eq!(j.levels, [(-8.0, LevelSays::NoSignal)]);
}
