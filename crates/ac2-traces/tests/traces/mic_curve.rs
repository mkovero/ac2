//! Mic curves applied to stored traces as a display edit.

use super::*;

pub(super) fn curve_points() -> Vec<[f64; 2]> {
    // A mic reading +3 dB at 10 kHz and −2 dB at 50 Hz, flat at 1 kHz.
    vec![[50.0, -2.0], [1000.0, 0.0], [10_000.0, 3.0]]
}

fn curve_ref() -> MicCurveRef {
    MicCurveRef {
        label: "90°".into(),
        file_name: "MM1-34804.txt".into(),
        content_hash: "0123456789abcdef".into(),
        points: 3,
        f_lo: Hz(50.0),
        f_hi: Hz(10_000.0),
        imported_at: WallNs(1),
        stated_sensitivity: Some(15.0),
    }
}

pub(super) fn with_curve(mut t: StoredTrace) -> StoredTrace {
    t.mic_curve = Some(ac2_traces::mic::correction(&curve_points(), 1000.0).unwrap());
    t.meta.mic_curve = Some(Box::new(TraceMicCurve {
        mic: "MM1 34804".into(),
        curve: curve_ref(),
        f_norm: Hz(1000.0),
    }));
    t
}

/// A mic curve applied after capture is a display edit: the served magnitude is corrected
/// (the curve's values at its points, 0 at f_norm), the stored columns, phase and coherence
/// are not; exports state it; a session keeps it with its points.
#[test]
fn mic_curve_on_a_stored_trace_is_a_display_edit() {
    let raw = delayed(4, 2, 0.0125, 0.0125, 0.95);
    let t = with_curve(raw.clone());
    let g = &t.grid;
    let d = t.data(&[]);
    // Flat 0 dB measured: the served magnitude is minus the curve, 0 at 1 kHz, −3 dB from
    // 10 kHz up, +2 dB from 50 Hz down (held flat outside the points).
    let k = t.mic_curve.clone().unwrap();
    for (f, v) in g.centres().iter().zip(&d.mag_db) {
        assert!((f64::from(*v) + k.db(*f)).abs() < 1e-5, "{f}: {v}");
    }
    assert_eq!(d.mag_db[col(g, 1000.0)], 0.0);
    assert!((d.mag_db[col(g, 16_000.0)] + 3.0).abs() < 1e-5);
    assert!((d.mag_db[col(g, 31.25)] - 2.0).abs() < 1e-5);
    assert_eq!(t.columns, raw.columns);
    assert_eq!(d.phase_deg, raw.data(&[]).phase_deg);
    assert_eq!(d.coherence, raw.data(&[]).coherence);
    // Export: raw columns, the curve named.
    let csv = export_csv(&t);
    assert!(
        csv.contains(
            "# mic: MM1 34804 (curve: 90°, applied after capture as a display edit, \
             not in the columns; 0 dB at 1000 Hz"
        ),
        "{}",
        &csv[..1500]
    );
    let back = import(csv.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap();
    assert_eq!(back.columns.mag_db, raw.columns.mag_db);
    assert_eq!(back.notes, vec![ImportNote::MicCurveNotApplied]);
    // Session: the curve and its points come back.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("mic");
    session::save(
        &dir,
        &Session {
            saved_at: WallNs(5),
            measurements: vec![],
            spl_logs: vec![],
            traces: vec![t.clone()],
            walks: vec![],
            plans: vec![],
            remote_inputs: vec![],
        },
    )
    .unwrap();
    let l = session::load(&dir).unwrap();
    assert_eq!(l.traces[0], t);
    assert_eq!(l.traces[0].data(&[]), d);
    // Averages combine corrected columns.
    let other = with_curve(delayed(5, 2, 0.0125, 0.0125, 0.95));
    let avg = average(
        &[&t, &other],
        AverageMethod::Power,
        DelayReference::Trace { trace: TraceId(4) },
    )
    .unwrap();
    let i = col(g, 16_000.0);
    assert!(
        (avg.columns.mag_db[i] + 3.0).abs() < 1e-4,
        "{}",
        avg.columns.mag_db[i]
    );
    // ... and say which curve their columns carry.
    let baked = ac2_traces::mic::bake(&t);
    assert_eq!(baked.meta.mic.unwrap().curve, Some(curve_ref()));
    assert!(baked.meta.mic_curve.is_none());
}

/// A trace whose capture applied a curve, a target and a locked trace refuse a curve.
#[test]
fn mic_curve_refusals() {
    use ac2_traces::mic::{MicCurveError, check};
    let mut t = delayed(4, 2, 0.0125, 0.0125, 0.95).meta;
    assert_eq!(check(&t), Ok(()));
    t.mic = Some(MicState {
        name: "MM1".into(),
        curve: Some(curve_ref()),
    });
    let e = check(&t).unwrap_err();
    assert!(matches!(e, MicCurveError::InColumns { .. }));
    assert!(e.to_string().contains("correct twice"), "{e}");
    t.mic = None;
    t.kind = TraceKind::Target;
    assert_eq!(check(&t), Err(MicCurveError::Target));
    t.kind = TraceKind::Transfer;
    t.edit.locked = true;
    assert_eq!(check(&t), Err(MicCurveError::Locked));
}

/// A sweep's distortion through the curve: order n at f moves by c(f) − c(n·f), and THD
/// is the power sum of the corrected orders.
#[test]
fn mic_curve_corrects_sweep_distortion() {
    let t = with_curve(sweep_trace(5));
    let k = t.mic_curve.clone().unwrap();
    let s = t.sweep.as_ref().unwrap();
    let d = t.data(&[]).sweep.unwrap();
    let f = t.grid.centres();
    let i = col(&t.grid, 1000.0);
    for (h, raw) in d.harmonics.iter().zip(&s.harmonics) {
        let n = f64::from(h.order);
        let want = f64::from(raw.curve.level_db[i]) - (k.db(n * f[i]) - k.db(f[i]));
        assert!((f64::from(h.curve.level_db[i]) - want).abs() < 1e-4);
        assert!(h.curve.level_db[i] != raw.curve.level_db[i]);
    }
    let p: f64 = d
        .harmonics
        .iter()
        .map(|h| 10f64.powf(f64::from(h.curve.level_db[i]) / 10.0))
        .sum();
    assert!((f64::from(d.thd.level_db[i]) - 10.0 * p.log10()).abs() < 1e-4);
    // The impulse response is never touched.
    assert_eq!(d.ir, s.ir);
}

/// Crosstalk through the driven input's curve: the ratio's lower term moves by −c(f), so the
/// curve reads +c(f) higher, floor alike. A digital silence has no level to move, and an
/// undriven input's own curve moves its term the other way: the same curve on both cancels.
#[test]
fn mic_curve_corrects_crosstalk() {
    let mut t = with_curve(sweep_trace(5));
    let n = t.grid.centres().len();
    let xt = |input: u16, level: f32, floor: f32| CrosstalkCurve {
        input,
        name: format!("Input {}", input + 1),
        mic: None,
        mic_curve: None,
        curve: DistortionCurve {
            level_db: (0..n)
                .map(|i| if i == 3 { f32::NAN } else { level })
                .collect(),
            floor_db: vec![floor; n],
        },
    };
    t.sweep.as_mut().unwrap().crosstalk = vec![xt(5, -60.0, -90.0), xt(6, -200.0, -200.0)];
    let k = t.mic_curve.clone().unwrap();
    let d = t.data(&[]).sweep.unwrap();
    for (i, f) in t.grid.centres().iter().enumerate() {
        let c = &d.crosstalk[0].curve;
        assert!((f64::from(c.floor_db[i]) - (-90.0 + k.db(*f))).abs() < 1e-4);
        if i == 3 {
            assert!(c.level_db[i].is_nan());
        } else {
            let l = f64::from(c.level_db[i]);
            assert!((l - (-60.0 + k.db(*f))).abs() < 1e-4, "{f}: {l}");
        }
    }
    let raw = t.sweep.clone().unwrap();
    assert_eq!(
        d.crosstalk[1].curve.floor_db,
        raw.crosstalk[1].curve.floor_db
    );
    assert_eq!(d.crosstalk[1].curve.level_db[10], -200.0);

    // The same curve on both inputs cancels, on the driven one alone is as above, on the
    // undriven one alone reads c(f) lower: always of the same columns, as measured.
    let named = t.meta.mic_curve.clone();
    for x in &mut t.sweep.as_mut().unwrap().crosstalk {
        x.mic_curve = named.clone();
    }
    t.crosstalk_mics = vec![Some(k.clone()); 2];
    let both = t.data(&[]).sweep.unwrap();
    let mut undriven = t.clone();
    (undriven.meta.mic_curve, undriven.mic_curve) = (None, None);
    let alone = undriven.data(&[]).sweep.unwrap();
    for (i, f) in t.grid.centres().iter().enumerate().filter(|(i, _)| *i != 3) {
        let (b, a) = (&both.crosstalk[0].curve, &alone.crosstalk[0].curve);
        assert!((b.level_db[i] + 60.0).abs() < 1e-4);
        assert!((b.floor_db[i] + 90.0).abs() < 1e-4);
        assert!((f64::from(a.level_db[i]) + 60.0 + k.db(*f)).abs() < 1e-4);
        assert!((f64::from(a.floor_db[i]) + 90.0 + k.db(*f)).abs() < 1e-4);
        assert_eq!(both.crosstalk[1].curve.level_db[i], -200.0);
    }
    // (As text: a gap is not equal to itself.)
    assert_eq!(
        format!("{:?}", alone.harmonics),
        format!("{:?}", raw.harmonics)
    );
    // Baked: the served values are the columns, and say so.
    for t in [&t, &undriven] {
        let b = ac2_traces::mic::bake(t);
        let (s, d) = (b.sweep.as_ref().unwrap(), t.data(&[]).sweep.unwrap());
        for (x, d) in s.crosstalk.iter().zip(&d.crosstalk) {
            assert_eq!(x.curve.floor_db, d.curve.floor_db);
            assert_eq!(x.curve.level_db[10], d.curve.level_db[10]);
            assert_eq!(x.mic.as_ref().unwrap().curve, Some(curve_ref()));
            assert!(x.mic_curve.is_none());
        }
        let thd = b.data(&[]).sweep.unwrap().thd;
        assert_eq!(format!("{thd:?}"), format!("{:?}", d.thd));
        assert!(b.crosstalk_mics.is_empty());
    }
}

/// The mic curve of a crosstalk input is kept as the trace's own: an export has the columns
/// as measured and names the curve, an import comes back without it and says so, a session
/// keeps it with its points. A file that names none reads as not corrected.
#[test]
fn a_crosstalk_inputs_mic_curve_is_named_and_kept() {
    let mut t = with_curve(sweep_trace(5));
    let n = t.grid.centres().len();
    let xt = |input: u16| CrosstalkCurve {
        input,
        name: format!("Input {}", input + 1),
        mic: None,
        mic_curve: None,
        curve: DistortionCurve {
            level_db: vec![-60.0; n],
            floor_db: vec![-90.0; n],
        },
    };
    let mic = |name: &str| MicState {
        name: name.into(),
        curve: None,
    };
    t.sweep.as_mut().unwrap().crosstalk = vec![
        CrosstalkCurve {
            mic: Some(mic("MM1 34804")),
            mic_curve: t.meta.mic_curve.clone(),
            ..xt(5)
        },
        CrosstalkCurve {
            mic: Some(mic("M30")),
            ..xt(6)
        },
        xt(7),
    ];
    t.crosstalk_mics = vec![t.mic_curve.clone(), None, None];
    let raw = t.sweep.as_ref().unwrap();
    let csv = export_csv(&t);
    for line in [
        "\n# crosstalk_mic: Input 6: MM1 34804 (curve: 90°, applied after capture as a display \
         edit, not in the columns; 0 dB at 1000 Hz",
        "\n# crosstalk_mic: Input 7: M30 (curve: none)\n",
        "\n# crosstalk_mic: Input 8: none, not corrected for this input's mic\n",
    ] {
        assert!(csv.contains(line), "{line}");
    }
    let back = import(csv.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap();
    assert_eq!(
        back.notes,
        [
            ImportNote::MicCurveNotApplied,
            ImportNote::CrosstalkMicCurveNotApplied
        ]
    );
    let s = back.sweep.unwrap();
    for (x, raw) in s.crosstalk.iter().zip(&raw.crosstalk) {
        assert_eq!((&x.mic, &x.curve), (&raw.mic, &raw.curve));
        assert_eq!(x.mic_curve, None);
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("mics");
    let session = Session {
        saved_at: WallNs(5),
        measurements: vec![],
        spl_logs: vec![],
        traces: vec![t.clone()],
        walks: vec![],
        plans: vec![],
        remote_inputs: vec![],
    };
    session::save(&dir, &session).unwrap();
    // (As text: a gap is not equal to itself.)
    let loaded = session::load(&dir).unwrap();
    assert_eq!(format!("{:?}", loaded.traces[0]), format!("{t:?}"));
    // Points and names that disagree are a damaged session.
    let file = dir.join("session.json");
    let good = std::fs::read(&file).unwrap();
    for points in [
        serde_json::json!([]),
        serde_json::json!([null, null, null]),
        serde_json::json!([curve_points()]),
        serde_json::json!([curve_points(), curve_points(), null]),
    ] {
        let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
        v["traces"][0]["crosstalk_mic_points"] = points.clone();
        std::fs::write(&file, v.to_string()).unwrap();
        let e = session::load(&dir).unwrap_err();
        assert!(e.to_string().contains("mic curve"), "{points}: {e}");
    }

    // A file from before the mics were recorded.
    let head = csv.lines().find(|l| l.starts_with("# sweep_crosstalk: "));
    let old = csv.replace(
        head.unwrap(),
        "# sweep_crosstalk: [{\"input\":5,\"name\":\"Input 6\"},\
         {\"input\":6,\"name\":\"Input 7\"},{\"input\":7,\"name\":\"Input 8\"}]",
    );
    let old = import(old.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap();
    assert_eq!(old.notes, [ImportNote::MicCurveNotApplied]);
    for (x, raw) in old.sweep.unwrap().crosstalk.iter().zip(&raw.crosstalk) {
        assert_eq!((&x.mic, &x.mic_curve), (&None, &None));
        assert_eq!(x.curve, raw.curve);
    }
}
