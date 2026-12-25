use super::*;
use std::f64::consts::{PI, SQRT_2};

fn wrap(d: f64) -> f32 {
    ((d + 180.0).rem_euclid(360.0) - 180.0) as f32
}

/// 48 columns per octave around 1 kHz.
fn freqs(k: std::ops::RangeInclusive<i32>) -> Vec<f64> {
    k.map(|k| 1000.0 * 2f64.powf(f64::from(k) / 48.0)).collect()
}

fn of(freqs: &[f64], phase: impl Fn(f64) -> f64, b: u32) -> Vec<f64> {
    let phase_deg: Vec<f32> = freqs.iter().map(|&f| wrap(phase(f))).collect();
    let c = Columns {
        freqs,
        phase_deg: &phase_deg,
        coherence: None,
    };
    group_delay(c, |_| Column::Value, b)
}

/// `captured.csv` holds columns and the group delay the app's own fit gave them before the
/// calculation moved here: a delay, a crossover's all-pass over both spans, noise at low
/// coherence, gaps of every kind and a joined range. What is read must not have moved.
#[test]
fn reads_what_the_app_read() {
    let mut cases: Vec<(&str, Vec<[&str; 6]>)> = Vec::new();
    for line in include_str!("captured.csv").lines().skip(1) {
        let mut it = line.split(',');
        let name = it.next().unwrap();
        let row = std::array::from_fn(|_| it.next().unwrap());
        match cases.last_mut() {
            Some((n, rows)) if *n == name => rows.push(row),
            _ => cases.push((name, vec![row])),
        }
    }
    assert_eq!(cases.len(), 6);
    for (name, rows) in cases {
        let col = |k: usize| rows.iter().map(move |r| r[k]);
        let freqs: Vec<f64> = col(1).map(|v| v.parse().unwrap()).collect();
        let phase: Vec<f32> = col(2).map(|v| v.parse().unwrap()).collect();
        let coherence: Vec<f32> = col(3).map(|v| v.parse().unwrap()).collect();
        let got = group_delay(
            Columns {
                freqs: &freqs,
                phase_deg: &phase,
                coherence: Some(&coherence),
            },
            |i| match rows[i][4] {
                "value" => Column::Value,
                "gap" => Column::Gap,
                "thinned" => Column::Thinned,
                other => panic!("{other}"),
            },
            rows[0][0].parse().unwrap(),
        );
        let mut read = 0;
        for (i, want) in col(5).enumerate() {
            let want: f64 = want.parse().unwrap();
            assert_eq!(got[i].is_nan(), want.is_nan(), "{name} {}", freqs[i]);
            if want.is_finite() {
                read += 1;
                let off = (got[i] - want).abs();
                assert!(off < 1e-13, "{name} {}: {} vs {want}", freqs[i], got[i]);
            }
        }
        assert!(read > 40, "{name}: {read} read");
    }
}

#[test]
fn a_delay_reads_as_itself() {
    let freqs = freqs(-268..=207);
    for tau in [0.0, 1e-3, -0.4e-3] {
        for b in [3, 12] {
            let got = of(&freqs, |f| -360.0 * f * tau, b);
            for (f, g) in freqs.iter().zip(&got) {
                assert!((g - tau).abs() < 1e-7, "{f} Hz 1/{b}: {g} s of {tau} s");
            }
        }
    }
}

/// The sum of a fourth-order Linkwitz-Riley crossover, a second-order all-pass of Q 1/√2:
/// `τ(f) = (√2/πf₀) (1 + x²) / (1 + x⁴)`, `x = f/f₀`.
#[test]
fn an_all_pass_reads_its_closed_form() {
    let f0 = 100.0;
    let freqs = freqs(-268..=207);
    let got = of(
        &freqs,
        |f| {
            let x = f / f0;
            -2.0 * (SQRT_2 * x).atan2(1.0 - x * x).to_degrees()
        },
        12,
    );
    for (f, g) in freqs.iter().zip(&got) {
        let x2 = (f / f0) * (f / f0);
        let want = SQRT_2 / (PI * f0) * (1.0 + x2) / (1.0 + x2 * x2);
        // The line over ±1/24 octave rounds the curvature; the step shown is 0.01 ms.
        assert!((g - want).abs() < 1e-5, "{f} Hz: {g} vs {want}");
    }
}

#[test]
fn thinned_columns_make_the_estimates_neighbours_and_gaps_do_not() {
    let freqs = freqs(-240..=-140);
    let phase: Vec<f32> = freqs.iter().map(|f| wrap(-360.0 * f * 2e-3)).collect();
    let c = Columns {
        freqs: &freqs,
        phase_deg: &phase,
        coherence: None,
    };
    let own = |i: usize| i.is_multiple_of(8);
    let empty = |kind| group_delay(c, move |i| if own(i) { Column::Value } else { kind }, 12);
    let (thinned, gaps) = (empty(Column::Thinned), empty(Column::Gap));
    for i in 0..freqs.len() {
        assert!(gaps[i].is_nan(), "{i}");
        // The outermost estimates have one neighbour: two points are no fit.
        let fitted = own(i) && i != 0 && i + 8 < freqs.len();
        assert_eq!(thinned[i].is_finite(), fitted, "{i}");
        if fitted {
            assert!((thinned[i] - 2e-3).abs() < 1e-7, "{i}: {}", thinned[i]);
        }
    }
}

#[test]
fn nothing_to_fit_is_no_group_delay() {
    assert!(of(&[], |_| 0.0, 12).is_empty());
    assert!(of(&[100.0, 101.0], |_| 0.0, 12).iter().all(|g| g.is_nan()));
    // Coherence 0 has no weight.
    let freqs = freqs(-10..=10);
    let c = Columns {
        freqs: &freqs,
        phase_deg: &[0.0; 21],
        coherence: Some(&[0.0; 21]),
    };
    assert!(
        group_delay(c, |_| Column::Value, 12)
            .iter()
            .all(|g| g.is_nan())
    );
}

/// A path whose group delay is known exactly: a second-order Butterworth high-pass at
/// 3 Hz and 3.7 µs of delay, measured with a phase ripple of 0.03° and period 1.1 Hz
/// (an echo 0.9 s out, the size the sweep's LF phase shows). The neighbour difference
/// reads the ripple's own slope, up to 476 µs, next to the high-pass's 2.7 ms at 16 Hz;
/// a fit over most of a period averages it out.
#[test]
fn the_fit_holds_at_low_frequencies() {
    use std::f64::consts::{PI, SQRT_2};
    let (f0, delay) = (3.0, 3.7e-6);
    let ripple = |f: f64| 0.03 * (2.0 * PI * f / 1.1).sin();
    // Phase lead of the high-pass, degrees, continuous above f0.
    let hp = |f: f64| {
        let (w, w0) = (2.0 * PI * f, 2.0 * PI * f0);
        (PI - (w * w0 * SQRT_2).atan2(w0 * w0 - w * w)).to_degrees()
    };
    let path = |f: f64| hp(f) - 360.0 * f * delay;
    let exact = |f: f64| {
        let h = 1e-4;
        -(path(f + h) - path(f - h)) / (2.0 * h) / 360.0
    };
    let freqs: Vec<f64> = (0..=240)
        .map(|k| 10.0 * 2f64.powf(f64::from(k) / 48.0))
        .collect();
    // Too slow a path to wrap between columns.
    let phase: Vec<f64> = freqs.iter().map(|&f| path(f) + ripple(f)).collect();
    let phase_deg: Vec<f32> = phase.iter().map(|&p| p as f32).collect();
    // Worst relative error of the fit and of the neighbour difference in `lo..=hi` Hz.
    let worst = |span_b: u32, lo: f64, hi: f64| {
        let columns = Columns {
            freqs: &freqs,
            phase_deg: &phase_deg,
            coherence: None,
        };
        let g = group_delay(columns, |_| Column::Value, span_b);
        let (mut fit, mut central) = (0.0f64, 0.0f64);
        for i in (1..freqs.len() - 1).filter(|&i| (lo..=hi).contains(&freqs[i])) {
            let want = exact(freqs[i]);
            let cd = -(phase[i + 1] - phase[i - 1]) / (360.0 * (freqs[i + 1] - freqs[i - 1]));
            fit = fit.max((g[i] / want - 1.0).abs());
            central = central.max((cd / want - 1.0).abs());
        }
        (fit, central)
    };
    let (fit, central) = worst(12, 16.0, 25.0);
    assert!(fit < 0.05, "fit {fit}");
    assert!(central > 0.10, "neighbour difference {central}");
    // 1/6 octave spans the ripple's period further up too.
    let (fit, central) = worst(6, 16.0, 50.0);
    assert!(fit < 0.035, "fit {fit}");
    assert!(central > 0.20, "neighbour difference {central}");
}
