use super::*;
use ac2_testkit::golden::GoldenSet;

pub(crate) const FS: f64 = 96_000.0;
pub(crate) const N: usize = 65_536;

/// The block of a golden tone set: rows of (frequency, peak amplitude, phase).
pub(crate) fn synth(rows: &[f64], n: usize, fs: f64) -> Vec<f64> {
    let mut x = vec![0.0; n];
    for r in rows.chunks_exact(3) {
        let (f, a, p) = (r[0], r[1], r[2]);
        let step = f / fs;
        for (i, v) in x.iter_mut().enumerate() {
            // Cycles reduced before 2π multiplies them, as the fit's own phase is.
            let c = step * i as f64;
            *v += a * (TAU * (c - c.round()) + p).cos();
        }
    }
    x
}

/// A sine whose frequency changes at `rho` Hz/s, centred on the block.
pub(crate) fn chirp(f: f64, rho: f64, a: f64, p: f64, n: usize, fs: f64) -> Vec<f64> {
    let h = (n as f64 - 1.0) / 2.0;
    (0..n)
        .map(|i| {
            let t = i as f64 - h;
            let c = f / fs * t;
            let q = rho / (2.0 * fs * fs) * t * t;
            a * (TAU * ((c - c.round()) + (q - q.round())) + p).cos()
        })
        .collect()
}

fn db(r: f64) -> f64 {
    10.0 * r.log10()
}

/// Residual of the five-parameter fit re the sine, dB.
fn residual_db(x: &[f64], start: FitStart) -> (SineFit, f64) {
    let fit = fit(x, FS, start).expect("fit");
    let mut r = vec![0.0; x.len()];
    let ms = fit.subtract_into(x, &mut r);
    (fit, db(ms / fit.power()))
}

#[test]
fn pure_sines_leave_only_arithmetic() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    for name in [
        "pure_1000",
        "pure_997",
        "pure_20_5",
        "pure_19999",
        "pure_on_bin",
    ] {
        let rows = g.f64(name).expect("rows");
        let x = synth(&rows, N, FS);
        // Started a quarter of a bin off, as a cold start can leave it.
        let start = FitStart {
            f: rows[0] + 0.25 * FS / N as f64,
            rho: 0.0,
        };
        let (fit, r) = residual_db(&x, start);
        let limit = g.scalar(&format!("{name}_limit_db")).expect("limit");
        assert!(r <= limit, "{name}: residual {r:.1} dBc above {limit}");
        assert!(
            (fit.f - rows[0]).abs() < 1e-9 * rows[0],
            "{name}: f {}",
            fit.f
        );
        assert!(
            (fit.amplitude - rows[1]).abs() < 1e-12,
            "{name}: A {}",
            fit.amplitude
        );
        assert!(fit.rho.abs() < 1e-6, "{name}: rho {}", fit.rho);
    }
}

#[test]
fn harmonics_stay_in_the_residual() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    let rows = g.f64("harmonics").expect("rows");
    let x = synth(&rows, N, FS);
    let (fit, _) = residual_db(
        &x,
        FitStart {
            f: rows[0] + 0.1,
            rho: 0.0,
        },
    );
    // A harmonic projects onto the fundamental's columns by ~1/(2π·cycles): nothing
    // measurable at −60 dBc.
    assert!(
        (fit.amplitude / rows[1] - 1.0).abs() < 1e-7,
        "A {}",
        fit.amplitude
    );
    assert!((fit.f - rows[0]).abs() < 1e-7, "f {}", fit.f);
}

#[test]
fn drift_is_fitted_by_the_chirp_and_left_by_four_parameters() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    let rows = g.f64("drift").expect("rows");
    let rho = g.scalar("drift_rho").expect("rho");
    let x = chirp(rows[0], rho, rows[1], rows[2], N, FS);
    let start = FitStart {
        f: rows[0] + 0.2,
        rho: 0.0,
    };
    let four = fit_model(&x, FS, start, Model::FourParameter).expect("fit");
    let mut r = vec![0.0; N];
    let got = db(four.subtract_into(&x, &mut r) / four.power());
    let want = g.scalar("drift_four_parameter_db").expect("four");
    assert!(
        (got - want).abs() < 0.05,
        "four-parameter {got:.3} vs {want:.3} dBc"
    );
    let (five, r5) = residual_db(&x, start);
    let limit = g.scalar("drift_five_parameter_limit_db").expect("limit");
    assert!(r5 <= limit, "five-parameter residual {r5:.1} dBc");
    assert!((five.rho / rho - 1.0).abs() < 1e-6, "rho {}", five.rho);
}

#[test]
fn too_few_cycles_and_no_sine_are_refused() {
    let x = synth(&[9.0, 0.5, 0.0], N, FS);
    assert_eq!(
        fit(&x, FS, FitStart { f: 9.0, rho: 0.0 }).err(),
        Some(FitError::TooFewCycles)
    );
    let silence = vec![0.0; N];
    assert!(
        fit(
            &silence,
            FS,
            FitStart {
                f: 1000.0,
                rho: 0.0
            }
        )
        .is_err()
    );
}

#[test]
fn cold_start_lands_within_a_hundredth_of_a_bin() {
    let n = N;
    let w = crate::window::Window::Hann.coefficients(n);
    let fft = realfft::RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let df = FS / n as f64;
    for off in [0.0, 0.1, 0.25, 0.37, 0.5] {
        let f = (683.0 + off) * df;
        let mut x: Vec<f64> = synth(&[f, 0.5, 0.4], n, FS)
            .iter()
            .zip(&w)
            .map(|(a, b)| a * b)
            .collect();
        let mut out = fft.make_output_vec();
        fft.process(&mut x, &mut out).expect("fft");
        let power: Vec<f64> = out.iter().map(|z| 2.0 * z.norm_sqr()).collect();
        let mut scratch = Vec::new();
        let s = cold_start(&power, n, FS, 1000.0, &mut scratch).expect("start");
        assert!(
            ((s.f - f) / df).abs() < 0.01,
            "offset {off}: {} vs {f}",
            s.f
        );
    }
}

/// Fits of 1 kHz in white noise scatter as the Cramér–Rao spread they state.
#[test]
fn stated_spread_matches_the_noise() {
    let mut rng = crate::thdn::tests::Rng(7);
    let sigma = 1e-3;
    let mut errors = Vec::new();
    let mut stated = 0.0;
    for k in 0..40 {
        let x: Vec<f64> = synth(&[1000.0, 0.5, 0.1 * f64::from(k)], N, FS)
            .into_iter()
            .map(|v| v + sigma * rng.gauss())
            .collect();
        let fit = fit(
            &x,
            FS,
            FitStart {
                f: 1000.1,
                rho: 0.0,
            },
        )
        .expect("fit");
        let mut r = vec![0.0; N];
        let ms = fit.subtract_into(&x, &mut r);
        stated = fit.sigma_f(ms);
        errors.push(fit.f - 1000.0);
    }
    let rms = (errors.iter().map(|e| e * e).sum::<f64>() / errors.len() as f64).sqrt();
    // 40 draws: the rms lies within ±40 % of σ with a wide margin.
    assert!(
        rms > 0.6 * stated && rms < 1.4 * stated,
        "rms {rms:e} vs {stated:e}"
    );
}
