//! Display smoothing: applied when served, never stored.

use super::*;

fn sixth() -> Smoothing {
    Smoothing {
        fraction: SmoothingFraction::Sixth,
        mode: SmoothingMode::Magnitude,
    }
}

/// A flat trace with a one-column +12 dB spike at 1 kHz.
fn spiky(id: u32) -> StoredTrace {
    let mut t = delayed(id, 2, 0.010, 0.010, 0.9);
    let i = col(&t.grid, 1000.0);
    t.columns.mag_db[i] = 12.0;
    t
}

#[test]
fn smoothing_is_applied_when_served_and_never_stored() {
    let mut t = spiky(1);
    let i = col(&t.grid, 1000.0);
    assert_eq!(t.data(&[]).mag_db[i], 12.0, "unsmoothed until asked");
    t.meta.edit.smoothing = Some(sixth());
    let shown = t.data(&[]);
    assert!(
        shown.mag_db[i] < 8.0 && shown.mag_db[i] > 2.0,
        "{}",
        shown.mag_db[i]
    );
    assert!(
        shown.mag_db[i + 2] > 0.1,
        "the spike spreads to its neighbours"
    );
    // The stored columns are untouched, and a change of mind is just another setting.
    assert_eq!(t.columns.mag_db[i], 12.0);
    t.meta.edit.smoothing = Some(Smoothing {
        fraction: SmoothingFraction::FortyEighth,
        mode: SmoothingMode::Magnitude,
    });
    // At 1/48 octave on a 48 ppo grid the kernel is the identity.
    assert!((t.data(&[]).mag_db[i] - 12.0).abs() < 1e-4);
    // Spectra and RTA bands are levels: smoothing does not apply to them.
    let mut l = level_trace(
        3,
        TraceKind::Rta {
            weighting: None,
            scale: LevelScale::Dbfs,
        },
        third_octaves(-10, 10),
    );
    l.meta.edit.smoothing = Some(sixth());
    assert_eq!(l.data(&[]).mag_db, l.columns.mag_db);
}

/// Served with every trace that has a phase, of the columns served: fitted over the phase's
/// smoothing, a gap where the magnitude has one.
#[test]
fn a_group_delay_is_served_with_the_phase() {
    let mut t = delayed(1, 2, 0.011, 0.010, 0.9);
    let i = col(&t.grid, 1000.0);
    let n = t.columns.len();
    t.columns.mag_db[i] = f32::NAN;
    let g = t.data(&[]).group_delay_s.unwrap();
    assert_eq!(g.len(), n);
    assert!(g[i].is_nan());
    assert!((g[i + 1] - 1e-3).abs() < 1e-7, "{}", g[i + 1]);

    // A phase step of one column spreads as far as the fit reaches: ±1/24 octave, or half
    // the smoothing.
    let reach = |smoothing| {
        let mut t = delayed(1, 2, 0.010, 0.010, 0.9);
        t.meta.edit.smoothing = smoothing;
        let g = t.data(&[]).group_delay_s.unwrap();
        t.columns.phase_deg.as_mut().unwrap()[i] = 1.0;
        let stepped = t.data(&[]).group_delay_s.unwrap();
        (i..n).take_while(|&j| j == i || stepped[j] != g[j]).count() - 1
    };
    assert_eq!(reach(None), 2);
    assert_eq!(reach(Some(sixth())), 2, "magnitude only");
    let both = Smoothing {
        mode: SmoothingMode::MagnitudePhase,
        ..sixth()
    };
    assert!(reach(Some(both)) > 4);

    t.columns.phase_deg = None;
    assert_eq!(t.data(&[]).group_delay_s, None);
}

#[test]
fn average_and_math_combine_unsmoothed_columns() {
    let a = spiky(1);
    let b = delayed(2, 2, 0.010, 0.010, 0.9);
    let (mut sa, mut sb) = (a.clone(), b.clone());
    sa.meta.edit.smoothing = Some(sixth());
    sb.meta.edit.smoothing = Some(sixth());
    let reference = DelayReference::Trace { trace: TraceId(1) };
    let plain = average(&[&a, &b], AverageMethod::Power, reference).unwrap();
    let smoothed = average(&[&sa, &sb], AverageMethod::Power, reference).unwrap();
    assert_eq!(plain.columns, smoothed.columns);
    let d = binary(&sa, &sb, MathOp::Divide).unwrap();
    let i = col(&sa.grid, 1000.0);
    assert!(
        (d.columns.mag_db[i] - 12.0).abs() < 1e-4,
        "{}",
        d.columns.mag_db[i]
    );
}

/// A sweep's distortion reads at its response's smoothing: each order (and THD, the
/// reference's orders, the floors) is smoothed as a magnitude when served, never stored.
#[test]
fn a_sweeps_distortion_is_smoothed_with_its_response() {
    let mut t = super::sweep::sweep_trace(1);
    let i = col(&t.grid, 1000.0);
    let s = t.sweep.as_mut().unwrap();
    s.harmonics[0].curve.level_db[i] = 0.0;
    s.thd.level_db[i] = 0.0;
    let stored = t.sweep.clone();
    let h2_at = |s: &Option<SweepData>| s.as_ref().unwrap().harmonics[0].curve.level_db[i];
    assert_eq!(h2_at(&t.data(&[]).sweep), 0.0, "unsmoothed until asked");
    t.meta.edit.smoothing = Some(Smoothing {
        fraction: SmoothingFraction::Sixth,
        mode: SmoothingMode::MagnitudePhase,
    });
    let d = t.data(&[]);
    let shown = d.sweep.as_ref().unwrap();
    let h2 = &shown.harmonics[0].curve.level_db;
    assert!(h2[i] < -3.0 && h2[i] > -30.0, "{}", h2[i]);
    assert!(h2[i + 2] > -39.0, "the spike spreads to its neighbours");
    assert!(shown.thd.level_db[i] < -3.0);
    // The last column's gap stays a gap; the floors are smoothed too (a ramp stays close).
    assert!(h2[h2.len() - 1].is_nan());
    let floor = &shown.harmonics[1].curve.floor_db;
    assert!((floor[i] - stored.as_ref().unwrap().harmonics[1].curve.floor_db[i]).abs() < 0.1);
    assert_eq!(
        h2_at(&t.sweep.as_deref().cloned()),
        0.0,
        "the stored curves are untouched"
    );
}

/// Smoothed, THD is the power sum of the orders shown beside it, in every column where it is
/// measured, as the analysis sums the unsmoothed ones.
#[test]
fn a_smoothed_sweeps_thd_is_the_sum_of_its_smoothed_orders() {
    let mut t = super::sweep::sweep_trace(1);
    let i = col(&t.grid, 1000.0);
    let s = t.sweep.as_mut().unwrap();
    s.harmonics[0].curve.level_db[i] = 0.0;
    t.meta.edit.smoothing = Some(sixth());
    let d = t.data(&[]);
    let shown = d.sweep.as_ref().unwrap();
    let mut summed = 0;
    for j in 0..shown.thd.level_db.len() {
        let thd = shown.thd.level_db[j];
        let p: f64 = shown
            .harmonics
            .iter()
            .map(|h| h.curve.level_db[j])
            .filter(|v| !v.is_nan())
            .map(|v| 10f64.powf(f64::from(v) / 10.0))
            .sum();
        if thd.is_nan() || p == 0.0 {
            continue;
        }
        let want = 10.0 * p.log10();
        assert!(
            (f64::from(thd) - want).abs() < 1e-3,
            "column {j}: {thd} vs {want}"
        );
        summed += 1;
    }
    assert!(summed > 100, "{summed}");
}

/// Every order's level and floor of `a` and `b` equal within float rounding.
fn assert_sweeps_equal(a: &SweepData, b: &SweepData) {
    for (g, w) in a.harmonics.iter().zip(&b.harmonics) {
        let pairs = g.curve.level_db.iter().zip(&w.curve.level_db);
        for (x, y) in pairs.chain(g.curve.floor_db.iter().zip(&w.curve.floor_db)) {
            assert!(
                (x.is_nan() && y.is_nan()) || (x - y).abs() < 1e-4,
                "H{}: {x} vs {y}",
                g.order
            );
        }
    }
    assert_eq!(a.harmonics.len(), b.harmonics.len());
}

/// A sweep baked with its mic curve (as an average or A−B does) holds the corrected,
/// unsmoothed sweep and keeps its smoothing, as the columns' bake does: displayed, it is
/// smoothed once, after the correction, and so is the trace not baked: the two read alike.
#[test]
fn a_baked_sweep_is_corrected_then_smoothed_on_display() {
    let mut t = super::mic_curve::with_curve(super::sweep::sweep_trace(1));
    let i = col(&t.grid, 1000.0);
    t.sweep.as_mut().unwrap().harmonics[0].curve.level_db[i] = 0.0;
    let k = t.mic_curve.clone().expect("a mic curve");
    let corrected = ac2_traces::mic::correct_sweep(&t.grid, t.sweep.as_ref().unwrap(), &k);
    // Smoothing off: the baked sweep displays exactly as the trace did.
    let baked = ac2_traces::mic::bake(&t);
    assert_sweeps_equal(baked.sweep.as_ref().unwrap(), &corrected);
    assert_sweeps_equal(&baked.display_sweep().unwrap(), &t.display_sweep().unwrap());
    // Smoothing on: kept, and applied once on display to the corrected sweep.
    t.meta.edit.smoothing = Some(sixth());
    let baked = ac2_traces::mic::bake(&t);
    assert_eq!(baked.meta.edit.smoothing, t.meta.edit.smoothing);
    assert_sweeps_equal(baked.sweep.as_ref().unwrap(), &corrected);
    let mut want = corrected;
    ac2_traces::smooth::smooth_sweep(&t.grid, &mut want, sixth());
    assert_sweeps_equal(&baked.display_sweep().unwrap(), &want);
    assert_sweeps_equal(&t.display_sweep().unwrap(), &want);
}

/// A mic curve applied after capture, under smoothing, reads as the live curve does: the
/// corrected magnitude smoothed. The other order would leave the curve's corner sharp and
/// weigh the average by what the mic made of it.
#[test]
fn a_mic_curve_is_taken_off_before_the_smoothing_as_live() {
    let mut t = super::mic_curve::with_curve(delayed(4, 2, 0.0125, 0.0125, 0.95));
    // 12 dB in a sixth of an octave.
    let k = ac2_traces::mic::correction(&[[1000.0, 0.0], [1122.0, 12.0]], 1000.0).unwrap();
    t.mic_curve = Some(k.clone());
    t.meta.edit.smoothing = Some(sixth());
    let mut corrected = t.columns.clone();
    ac2_traces::mic::correct(&t.grid, &mut corrected.mag_db, &k);
    let want = ac2_traces::smooth::smooth(&t.grid, &corrected, sixth());
    let shown = t.display_columns();
    assert_eq!(shown, want);
    // At the corner the average holds columns the curve took up to 6 dB off.
    let i = col(&t.grid, 1000.0);
    assert!(shown.mag_db[i] < -0.5, "{}", shown.mag_db[i]);
}

/// A spectrum on 10 Hz bins at −100 dBFS holding a 10 kHz tone read at −20 dBFS.
fn tone_spectrum() -> StoredTrace {
    let mut t = level_trace(
        3,
        TraceKind::Spectrum {
            scale: LevelScale::Dbfs,
            level: SpecLevel::Tone,
        },
        GridDef::Linear {
            fs: Hz(48_000.0),
            n: 4800,
        },
    );
    t.columns.mag_db.fill(-100.0);
    t.columns.mag_db[1000] = -21.4;
    t.meta.spectrum = Some(Box::new(SpectrumCapture {
        window: Window::Hann,
        averaging: SpecAveraging::Off,
        fft: SpecResolution::Fixed { fft_len: 4800 },
        noise: None,
        tones: vec![ac2_proto::model::CapturedTone {
            order: 1,
            freq: Hz(10_000.0),
            level: Some(-20.0),
            lobe: FreqRange {
                lo_hz: Hz(9_975.0),
                hi_hz: Hz(10_025.0),
            },
            louder: None,
        }],
    }));
    t
}

/// A captured spectrum's tone reads its own level less the curve at its frequency, smoothed
/// or not.
#[test]
fn a_captured_tone_reads_its_level_less_the_mic_curve() {
    let mut t = super::mic_curve::with_curve(tone_spectrum());
    for smoothing in [None, Some(sixth())] {
        t.meta.edit.smoothing = smoothing;
        let shown = t.display_columns();
        let i = shown
            .mag_db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!((t.grid.centres()[i] - 10_000.0).abs() < 1.0);
        assert!((shown.mag_db[i] + 23.0).abs() < 1e-4, "{}", shown.mag_db[i]);
    }
}
