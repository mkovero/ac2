//! Inputs that fall silent: nothing reads as a number the input gives no evidence of.

use super::*;

/// A 20 ms and a 0.3 s burst, each followed by 2 s of pilot.
fn prog() -> Programme {
    let mut cfg = config(1000.0, Onset::Zero, &[BURST], &[0.02, 0.3], 4.0);
    cfg.replay_rests_s = Some(vec![2.0, 2.0]);
    programme(&cfg, FS)
}

fn limiter(prog: &Programme) -> Limiter {
    Limiter::new(prog, THRESHOLD, 0.010, 0.040)
}

/// `y` muted over `[from, to)` seconds before its end: digital silence, or what an analogue
/// mute leaves, noise of peak `noise`.
fn muted(y: &[f32], (from, to): (f64, f64), noise: f32) -> Vec<f32> {
    let at = |s: f64| y.len() - ((s * FS) as usize).min(y.len());
    let mut seed = 1u32;
    let mut z = y.to_vec();
    for v in &mut z[at(from)..at(to)] {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *v = 2.0 * noise * (seed as f32 / u32::MAX as f32 - 0.5);
    }
    z
}

fn analysed(prog: &Programme, reference: &[f32], inputs: &[&[f32]]) -> DynamicsResult {
    let mut an = Analyser::new(prog, inputs.len());
    if let Err(e) = an.push(reference, inputs) {
        panic!("{e}");
    }
    an.finish().unwrap_or_else(|e| panic!("{e}"))
}

/// A mute anywhere in the last step, digital or analogue: every number left is one of the
/// limiter's own (12 dB of gain reduction, no drift, no distortion), the rest says it cannot
/// tell. Rounding residue and noise make no harmonics hundreds of dB over the carrier, no
/// 200 dB of gain reduction and no release time.
#[test]
fn a_mute_leaves_no_number_it_makes_up() {
    let prog = prog();
    let first = run(&prog, &mut [limiter(&prog)], 256);
    // Where the last burst is, s before the capture's end: about 2.3 to 2.0.
    for (what, from, to, end_held, rest_held) in [
        ("the burst's start", 2.29, 2.24, true, true),
        ("inside the burst", 2.25, 2.20, true, true),
        ("the burst's end", 2.05, 2.00, false, true),
        ("the burst's end into the rest", 2.05, 1.0, false, true),
        ("inside the rest's first second", 1.5, 1.45, true, true),
        ("inside the rest's last second", 0.5, 0.45, true, true),
        ("the rest from its middle", 1.0, 0.0, true, false),
        ("the burst to the end", 2.15, 0.0, false, false),
    ] {
        for noise in [0.0, 1e-5, 1e-4] {
            let what = format!("{what}, noise {noise}");
            let y = muted(&first.outputs[0], (from, to), noise);
            let res = analysed(&prog, &first.reference, &[&y]);
            let input = &res.inputs[0];
            let row = &input.rows[1];
            assert_eq!(row.gr_end.is_some(), end_held, "{what}: {row:?}");
            assert_eq!(row.drift.is_some(), rest_held, "{what}: {row:?}");
            assert_eq!(row.settled, end_held, "{what}: {row:?}");
            if let Some(g) = row.gr_end {
                assert_near(&what, g, GR, 0.05);
            } else {
                assert_eq!(row.release_tau, Time::CantTell, "{what}: {row:?}");
                assert_eq!(row.recovery_0_5db, Time::CantTell, "{what}: {row:?}");
                assert_eq!(row.attack_tau, Time::CantTell, "{what}: {row:?}");
                assert_eq!(row.overshoot, None, "{what}: {row:?}");
            }
            if let Some(d) = row.drift {
                assert_near(&what, d, 0.0, 0.05);
            }
            for r in row
                .harmonics
                .iter()
                .flat_map(|w| w.h.iter().chain([&w.thd]))
            {
                assert!(!matches!(r, Reading::Db(v) if *v >= 0.0), "{what}: {row:?}");
            }
            let points = input.envelopes[1].iter();
            for p in points {
                assert!(!p.gr_db.is_infinite(), "{what}: {p:?}");
                assert!(
                    noise > 0.0 || p.gr_db.is_nan() || p.gr_db < 80.0,
                    "{what}: {p:?}"
                );
                assert!(!p.h_db.iter().any(|h| *h >= 0.0), "{what}: {p:?}");
            }
        }
        // The first step, before the mute, reads as it did.
        let y = muted(&first.outputs[0], (from, to), 0.0);
        let row = |r: &DynamicsResult| r.inputs[0].rows[0].clone();
        let (got, want) = (
            row(&analysed(&prog, &first.reference, &[&y])),
            row(result(&first)),
        );
        assert_eq!(got.gr_end, want.gr_end);
        assert_eq!(got.recovery_0_5db, want.recovery_0_5db);
    }
}

/// An input that carries nothing (digital silence, or noise) does not take the run from the
/// others: they read as they do alone, their rests end as soon, and it has no numbers.
#[test]
fn a_silent_input_keeps_the_others() {
    let prog = programme(
        &config(1000.0, Onset::Zero, &[BURST], &[0.02, 0.3], 4.0),
        FS,
    );
    let first = run(&prog, &mut [limiter(&prog)], 256);
    let alone = result(&first);
    let y = &first.outputs[0];
    for noise in [0.0, 1e-5] {
        let quiet = muted(y, (1e9, 0.0), noise);
        let res = analysed(&prog, &first.reference, &[&quiet, y]);
        assert_eq!(res.steps, alone.steps);
        assert_eq!(res.inputs[1].rows, alone.inputs[0].rows);
        let silent = &res.inputs[0];
        assert_eq!((silent.g0_db, silent.delay_samples), (None, None));
        assert_eq!(silent.rows.len(), 2);
        assert_eq!(silent.envelopes.len(), 2);
        for r in &silent.rows {
            assert_eq!((r.gr_end, r.drift, r.gr_settled), (None, None, None));
            assert_eq!(r.attack_tau, Time::CantTell);
            assert_eq!(r.release_tau, Time::CantTell);
        }
    }
    // Muted once the run is under way, the other input's rests still end when it recovers.
    let gone = muted(y, (2.4, 0.0), 0.0);
    let res = analysed(&prog, &first.reference, &[&gone, y]);
    assert_eq!(res.steps, alone.steps);
    assert_eq!(res.inputs[1].rows, alone.inputs[0].rows);
}

/// An input that passes nothing 6 dB below the pilot is told in words: no difference in dB
/// can be read from silence.
#[test]
fn a_gate_shut_below_the_pilot_differs_by_no_number() {
    let prog = prog();
    let first = run(&prog, &mut [limiter(&prog)], 256);
    let mut y = first.outputs[0].clone();
    // −6 dB re the pilot peaks at 0.5 % of full scale, the pilot at 1 %.
    let open = y.iter().position(|v| v.abs() > 0.008).unwrap_or(0);
    y[..open].fill(0.0);
    let mut an = Analyser::new(&prog, 1);
    let e = an.push(&first.reference, &[&y]).map_err(|e| e.to_string());
    assert_eq!(
        e,
        Err("pilot is not below threshold: no signal passes 6 dB below it".into())
    );
}

/// The recovery times and the envelope's last points end before the next burst, which is in
/// the capture before its first sample: a processor back at its baseline reads recovered.
#[test]
fn the_recovery_ends_before_the_next_burst() {
    let fs = 96_000.0;
    let mut cfg = config(8000.0, Onset::Peak, &[-11.0, -1.0], &[0.3], 2.5);
    cfg.pilot_dbfs = -39.0;
    let prog = programme(&cfg, fs);
    let mut procs = [0.0, 0.45, -0.45]
        .map(|late| Limiter::new(&prog, THRESHOLD, 0.010, 0.040).through(Converter::new(late)));
    let mut loopback = Converter::new(0.0);
    let mut path = |x: &[f32]| x.iter().map(|&v| loopback.next(v)).collect::<Vec<_>>();
    let run = run_path(&prog, &prog, &mut procs, 256, 777, Some(&mut path));
    for input in &result(&run).inputs {
        for (row, env) in input.rows.iter().zip(&input.envelopes) {
            assert!(secs(row.recovery_0_5db) < 0.3, "{row:?}");
            assert!(secs(row.recovery_2db) < 0.3, "{row:?}");
            let late = env.iter().filter(|p| p.edge == Edge::End && p.t > 1.0);
            let worst = late.fold(0f32, |w, p| w.max(p.gr_db.abs()));
            assert!(worst < 0.05, "off by {worst} dB");
        }
    }
}
