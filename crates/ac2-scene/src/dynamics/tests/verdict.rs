//! The verdict of an input's rows, and the drift beside it.

use super::*;

/// One input's rows of a run of [`LEVELS`] × [`LENGTHS`]: GR at the levels `gr` reads, else none.
fn verdict_of(gr: impl Fn(f64) -> Option<DynamicsRow>) -> String {
    let t = table(|_, s| {
        gr(s.level.0).unwrap_or_else(|| {
            let mut r = row(0, s);
            r.gr_end = Some(Db(0.0));
            r.gr_settled = Some(Db(0.0));
            r.attack_tau = DynamicsTime::NoGainReduction;
            r
        })
    });
    verdict(&t.inputs[0].rows, &t.info.steps)
}

fn with_gr(level: f64, settled: Option<f64>) -> DynamicsRow {
    let mut r = row(0, &ac2_proto::samples::dynamics_data().info.steps[0]);
    r.attack_tau = secs(0.002);
    r.gr_end = Some(Db(level + 20.0));
    r.gr_settled = settled.map(Db);
    r
}

#[test]
fn an_input_without_signal_has_no_gain_reduction_and_no_drift() {
    let r = silent(row(0, &ac2_proto::samples::dynamics_data().info.steps[0]));
    for m in [DynamicsMetric::GrEnd, DynamicsMetric::Drift] {
        assert_eq!(value_text(value(&r, m), m), "no signal");
    }
    // Every step, or the loudest level's only.
    assert_eq!(
        verdict_of(|l| Some(silent(with_gr(l, None)))),
        "no signal at any level"
    );
    let v = verdict_of(|l| {
        Some(match l {
            -8.0 => silent(with_gr(l, None)),
            _ => with_gr(l, Some(l + 21.0)),
        })
    });
    assert_eq!(
        v,
        "gain reduction from \u{2212}20.0 dBFS up: 7.0 dB at \u{2212}14.0 dBFS (settled); \
         no signal at \u{2212}8.0 dBFS"
    );
}

/// Where nothing says whether the baseline held, only that judgement can't tell: the drift was
/// measured and reads.
#[test]
fn a_baseline_that_cannot_tell_still_shows_its_drift() {
    let t = table(|k, s| {
        let mut r = row(k, s);
        r.release_tau = DynamicsTime::CantTell;
        r.recovery_0_5db = DynamicsTime::CantTell;
        r.drift = Some(Db(-0.36));
        r
    });
    let b = baselines(&t.info, &t.inputs[0].rows);
    assert!(b.iter().all(|b| *b == Baseline::CantTell), "{b:?}");
    let steps = step_table(&t, |i| i.to_string());
    let col = DynamicsMetric::ALL
        .iter()
        .position(|m| *m == DynamicsMetric::Drift)
        .expect("a column");
    for r in &steps.blocks[0].rows {
        assert_eq!(r.cells[col + 1], "\u{2212}0.36 dB");
    }
}

/// A linear path whose decay outlasts its rests: the burst never builds up, which reads as
/// gain reduction, and the rest ends above the baseline. A gain that has yet to come back
/// from a reduction ends below it, and a gate still open claims no reduction.
#[test]
fn verdict_cannot_tell_a_long_decay_from_gain_reduction() {
    let drifting = |d: f64| {
        verdict_of(|l| {
            let mut r = with_gr(l, Some(l + 21.0));
            r.drift = Some(Db(d));
            Some(r)
        })
    };
    assert_eq!(
        drifting(24.3),
        "can't tell: the gain is up to 24.3 dB above its baseline after a burst"
    );
    for held in [0.5, -6.0] {
        assert!(drifting(held).starts_with("gain reduction"), "{held}");
    }
    // One noisy reading of a level's lifts no verdict.
    let mut noisy = table(|_, s| with_gr(s.level.0, Some(s.level.0 + 21.0)));
    noisy.inputs[0].rows[0].drift = Some(Db(1.14));
    let v = verdict(&noisy.inputs[0].rows, &noisy.info.steps);
    assert!(v.starts_with("gain reduction"), "{v}");
    // A decay of 0.4 s after bursts of 3 ms to 1 s, whatever order they were played in: the
    // short bursts hardly drive it, and their readings do not hide it.
    let ringing = [
        (0.003, 0.08),
        (0.01, 0.19),
        (0.03, 0.48),
        (0.1, 1.33),
        (0.3, 2.86),
        (1.0, 4.47),
    ];
    let of = |played: &[(f64, f64)]| {
        let step = &ac2_proto::samples::dynamics_data().info.steps[0];
        let (rows, steps): (Vec<_>, Vec<_>) = played
            .iter()
            .map(|&(burst, drift)| {
                let mut r = with_gr(step.level.0, Some(3.2));
                r.drift = Some(Db(drift));
                let mut s = *step;
                s.burst = ac2_proto::units::Seconds(burst);
                (r, s)
            })
            .unzip();
        verdict(&rows, &steps)
    };
    let mut reversed = ringing;
    reversed.reverse();
    for played in [ringing, reversed] {
        assert_eq!(
            of(&played),
            "can't tell: the gain is up to 2.9 dB above its baseline after a burst"
        );
    }
    // Noise on the longest burst's reading alone voids nothing.
    let mut quiet = ringing.map(|(burst, _)| (burst, 0.02));
    quiet[5].1 = 1.14;
    assert!(of(&quiet).starts_with("gain reduction"));
    let gate = table(|k, s| {
        let mut r = row(k, s);
        r.gr_end = Some(Db(-20.0));
        r.attack_tau = DynamicsTime::NoGainReduction;
        r.drift = Some(Db(20.0));
        r
    });
    assert_eq!(
        verdict(&gate.inputs[0].rows, &gate.info.steps),
        "no gain reduction at any level"
    );
}

/// The same path with rests long enough for its decay: no burst settles and the output is above
/// its baseline from the first period after each. A slow attack whose release is timed, and a
/// limiter within a period, keep their verdict; so does a processor too slow for the burst and
/// the rest, whose gain is still down at the rest's end.
#[test]
fn verdict_needs_a_time_to_claim_gain_reduction() {
    let of = |attack, release| {
        verdict_of(|l| {
            let mut r = with_gr(l, None);
            (r.attack_tau, r.attack_2db, r.settle_0_5db) = (attack, attack, attack);
            (r.release_tau, r.recovery_2db, r.recovery_0_5db) = (release, release, release);
            Some(r)
        })
    };
    let (ct, within) = (DynamicsTime::CantTell, DynamicsTime::WithinPeriod);
    assert_eq!(
        of(ct, within),
        "can't tell at \u{2212}20.0, \u{2212}14.0, \u{2212}8.0 dBFS"
    );
    for (attack, release) in [(ct, secs(0.1)), (within, within)] {
        let v = of(attack, release);
        assert!(v.starts_with("gain reduction from"), "{v}");
    }
    let slow = |drift| {
        verdict_of(|l| {
            let mut r = with_gr(l, None);
            (r.attack_tau, r.attack_2db, r.settle_0_5db) = (ct, ct, ct);
            (r.release_tau, r.recovery_2db, r.recovery_0_5db) = (ct, ct, ct);
            r.drift = Some(Db(drift));
            Some(r)
        })
    };
    assert!(slow(-4.3).starts_with("gain reduction from"));
    assert!(slow(-0.5).starts_with("can't tell"));
}

#[test]
fn verdict_says_no_gain_reduction_at_any_level() {
    assert_eq!(verdict_of(|_| None), "no gain reduction at any level");
}

#[test]
fn verdict_names_the_lowest_level_with_gain_reduction_and_the_largest_settled() {
    let v = verdict_of(|l| (l > -20.0).then(|| with_gr(l, Some(l + 21.0))));
    assert_eq!(
        v,
        "gain reduction from \u{2212}14.0 dBFS up: 13.0 dB at \u{2212}8.0 dBFS (settled)"
    );
}

#[test]
fn verdict_lists_levels_that_are_not_a_top_range() {
    let v = verdict_of(|l| (l != -14.0).then(|| with_gr(l, Some(l + 21.0))));
    assert_eq!(
        v,
        "gain reduction at \u{2212}20.0, \u{2212}8.0 dBFS: 13.0 dB at \u{2212}8.0 dBFS (settled)"
    );
}

#[test]
fn verdict_falls_back_to_burst_end_when_nothing_settled() {
    let v = verdict_of(|l| (l == -8.0).then(|| with_gr(l, None)));
    assert_eq!(
        v,
        "gain reduction from \u{2212}8.0 dBFS up: 12.0 dB at \u{2212}8.0 dBFS (at burst end)"
    );
}

#[test]
fn verdict_names_a_level_it_cannot_tell_apart() {
    let blind = |l: f64| {
        let mut r = with_gr(l, Some(5.0));
        r.attack_tau = DynamicsTime::CantTell;
        r.attack_2db = DynamicsTime::CantTell;
        r.settle_0_5db = DynamicsTime::CantTell;
        r.release_tau = DynamicsTime::CantTell;
        r.recovery_2db = DynamicsTime::CantTell;
        r.recovery_0_5db = DynamicsTime::CantTell;
        r
    };
    let v = verdict_of(|l| {
        if l == -8.0 {
            Some(blind(l))
        } else if l == -14.0 {
            Some(with_gr(l, Some(3.0)))
        } else {
            None
        }
    });
    assert_eq!(
        v,
        "gain reduction from \u{2212}14.0 dBFS up: 3.0 dB at \u{2212}14.0 dBFS (settled); \
         can't tell at \u{2212}8.0 dBFS"
    );
    assert_eq!(
        verdict_of(|l| (l == -8.0).then(|| blind(l))),
        "no gain reduction at \u{2212}20.0, \u{2212}14.0 dBFS; can't tell at \u{2212}8.0 dBFS"
    );
}
