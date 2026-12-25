//! Import of realistic analyzer exports and ac2 CSV round trips.

use super::*;

#[test]
fn rew_export_with_star_comments_and_crlf() {
    let t = import(
        &fixture("rew_export.txt"),
        ImportFormat::Auto,
        ImportRole::Trace,
    )
    .unwrap();
    assert_eq!(t.format, ImportFormat::AnalyzerText);
    assert_eq!(t.kind, TraceKind::Transfer);
    assert_eq!(t.rows, 120);
    let GridDef::Log { ppo, .. } = t.grid else {
        panic!("{:?}", t.grid)
    };
    assert_eq!(ppo, 48);
    // 1 kHz is a row of the file and a column of the grid: exact.
    let i = col(&t.grid, 1000.0);
    assert!((t.columns.mag_db[i] - 80.0).abs() < 1e-3);
    assert!(t.columns.phase_deg.is_some());
    assert!(t.columns.coherence.is_none());
}

#[test]
fn smaart_tab_export_maps_columns_by_header() {
    let t = import(
        &fixture("smaart_tf.txt"),
        ImportFormat::AnalyzerText,
        ImportRole::Trace,
    )
    .unwrap();
    let coh = t.columns.coherence.as_ref().unwrap();
    let finite: Vec<f32> = coh.iter().copied().filter(|v| v.is_finite()).collect();
    assert!(!finite.is_empty());
    assert!(finite.iter().all(|v| (0.6..=1.0).contains(v)), "{finite:?}");
    // Outside the file's 31.25 Hz … 16 kHz span the grid has no values.
    assert!(t.columns.mag_db[col(&t.grid, 1000.0 * 2f64.powf(-5.0))].is_finite());
    let first = t.grid.centres()[0];
    assert!(first >= 31.25 - 1e-9, "{first}");
}

#[test]
fn semicolon_decimal_comma_latin1() {
    let t = import(
        &fixture("semicolon_decimal_comma.csv"),
        ImportFormat::Auto,
        ImportRole::Trace,
    )
    .unwrap();
    assert_eq!(t.rows, 17);
    let i = col(&t.grid, 1000.0);
    assert!(
        (t.columns.mag_db[i] + 2.5).abs() < 1e-4,
        "{}",
        t.columns.mag_db[i]
    );
    assert!((t.columns.phase_deg.as_ref().unwrap()[i] - 12.0).abs() < 1e-4);
}

#[test]
fn coherence_in_percent_is_scaled() {
    let t = import(
        &fixture("coh_percent.csv"),
        ImportFormat::Auto,
        ImportRole::Trace,
    )
    .unwrap();
    let c = t.columns.coherence.unwrap();
    assert!(
        c.iter()
            .filter(|v| v.is_finite())
            .all(|v| (0.0..=1.0).contains(v))
    );
}

#[test]
fn target_curve_is_magnitude_only_and_interpolates_in_log_f() {
    let t = import(
        &fixture("house_curve.txt"),
        ImportFormat::Auto,
        ImportRole::Target,
    )
    .unwrap();
    assert_eq!(t.kind, TraceKind::Target);
    assert!(t.columns.phase_deg.is_none() && t.columns.coherence.is_none());
    let f = t.grid.centres();
    let at = |hz: f64| {
        let i = f
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 / hz).ln().abs().total_cmp(&(b.1 / hz).ln().abs()))
            .unwrap()
            .0;
        (f[i], t.columns.mag_db[i])
    };
    let (f1k, v1k) = at(1000.0);
    assert!((f1k - 1000.0).abs() < 1e-9 && v1k.abs() < 1e-6);
    // Halfway between 1 k and 10 k in log frequency is half of −3 dB.
    let (fm, vm) = at(1000.0 * 10f64.sqrt());
    let expect = -3.0 * (fm / 1000.0).log10();
    assert!((f64::from(vm) - expect).abs() < 1e-4, "{vm} vs {expect}");
}

#[test]
fn typed_refusals() {
    let bad = |s: &str| import(s.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap_err();
    let e = bad("20 1\n30 2\n25 3\n");
    assert_eq!((e.line, e.problem), (Some(3), ImportProblem::NotAscending));
    let e = bad("# x\n20 1\n30 2 5\n");
    assert_eq!((e.line, e.problem), (Some(3), ImportProblem::ColumnCount));
    let e = bad("20 1\n30 abc\n");
    assert_eq!((e.line, e.problem), (Some(2), ImportProblem::BadNumber));
    let e = bad("-20 1\n30 2\n");
    assert_eq!((e.line, e.problem), (Some(1), ImportProblem::OutOfRange));
    let e = bad("# nothing here\n\n");
    assert_eq!(e.problem, ImportProblem::NoData);
    let e = bad("20 1 0 1.5\n30 2 0 0.5\n");
    assert_eq!(e.problem, ImportProblem::BadCoherence);
    let e = bad("# ac2 trace export v8\nfreq_hz,mag_db\n20,1\n30,2\n");
    assert_eq!((e.line, e.problem), (Some(1), ImportProblem::BadHeader));
    let e = import(b"20 1\n30 2\n", ImportFormat::Ac2Csv, ImportRole::Trace).unwrap_err();
    assert_eq!(e.problem, ImportProblem::BadHeader);
    let e = import(b"\x00\x01\x02", ImportFormat::Auto, ImportRole::Trace).unwrap_err();
    assert_eq!(e.problem, ImportProblem::NotText);
    let e = bad("20\n30\n");
    assert_eq!(e.problem, ImportProblem::NoData);
}

/// An export of any other version is refused whole, naming its version and this one:
/// its header lines may mean something else, so nothing of it is read.
#[test]
fn other_export_versions_are_refused() {
    let csv = export_csv(&delayed(7, 3, 0.0125, 0.0120, 0.97));
    for v in 1..=6 {
        let old = csv.replacen(
            "# ac2 trace export v7\n",
            &format!("# ac2 trace export v{v}\n"),
            1,
        );
        for format in [ImportFormat::Auto, ImportFormat::Ac2Csv] {
            let e = import(old.as_bytes(), format, ImportRole::Trace).unwrap_err();
            assert_eq!(
                (e.line, e.problem),
                (Some(1), ImportProblem::BadHeader),
                "v{v}"
            );
            assert_eq!(
                e.msg,
                format!("ac2 trace export version {v}; this build reads version 7 only"),
            );
        }
    }
}

#[test]
fn ac2_csv_round_trips_bit_for_bit() {
    let mut t = delayed(7, 3, 0.0125, 0.0120, 0.97);
    t.columns.mag_db[10] = f32::NAN;
    t.columns.mag_db[11] = -2.718_281_7e-3;
    t.meta.edit.name = "Main L, pre EQ".into();
    let csv = export_csv(&t);
    assert!(csv.starts_with("# ac2 trace export v7\n# name: Main L, pre EQ\n"));
    assert!(csv.contains("# delay_ms: 12\n"));
    t.meta.created_at = ac2_proto::units::WallNs(1_797_185_512_000_000_000);
    let csv = export_csv(&t);
    assert!(
        csv.contains("# created_ns: 1797185512000000000\n# created: 2026-12-13T18:11:52Z\n"),
        "{csv}"
    );
    assert!(csv.contains("freq_hz,mag_db,phase_deg,coherence\n"));
    let back = import(csv.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap();
    assert_eq!(back.format, ImportFormat::Ac2Csv);
    assert_eq!(back.name.as_deref(), Some("Main L, pre EQ"));
    assert_eq!(back.grid, t.grid);
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back.columns.mag_db), bits(&t.columns.mag_db));
    assert_eq!(
        bits(back.columns.phase_deg.as_ref().unwrap()),
        bits(t.columns.phase_deg.as_ref().unwrap())
    );
    assert_eq!(
        bits(back.columns.coherence.as_ref().unwrap()),
        bits(t.columns.coherence.as_ref().unwrap())
    );
}

#[test]
fn linear_grid_spectrum_round_trips_with_dc_bin() {
    let g = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 64,
    };
    let n = g.centres().len();
    let t = StoredTrace {
        meta: meta(
            3,
            captured(1),
            0.0,
            TraceKind::Spectrum {
                scale: LevelScale::Dbfs,
                level: SpecLevel::Tone,
            },
            &g,
        ),
        grid: g.clone(),
        columns: Columns {
            mag_db: (0..n).map(|i| -(i as f32)).collect(),
            phase_deg: None,
            coherence: None,
        }
        .into(),
        sweep: None,
        dynamics: None,
        level_steps: None,
        ir: None,
        mic_curve: None,
        crosstalk_mics: Vec::new(),
    };
    let back = import(
        export_csv(&t).as_bytes(),
        ImportFormat::Ac2Csv,
        ImportRole::Trace,
    )
    .unwrap();
    assert_eq!(back.grid, g);
    assert_eq!(back.kind, t.meta.kind);
    assert_eq!(back.columns.mag_db, t.columns.mag_db);
}

/// A captured spectrum's analysis and band levels: one JSON line the import reads back,
/// and the same for reading.
#[test]
fn a_spectrum_export_keeps_its_analysis() {
    use ac2_proto::frame::{NoiseReading, SpecNoise};
    use ac2_proto::model::{
        FreqRange, LevelScale, SpecAveraging, SpecLevel, SpecResolution, SpectrumCapture, Window,
    };
    let mut t = delayed(7, 3, 0.0, 0.0, 0.97);
    t.columns.phase_deg = None;
    t.columns.coherence = None;
    t.meta.kind = TraceKind::Spectrum {
        scale: LevelScale::Dbfs,
        level: SpecLevel::Density,
    };
    let sc = SpectrumCapture {
        window: Window::BlackmanHarris4,
        averaging: SpecAveraging::Fifo { frames: 32 },
        fft: SpecResolution::Fixed { fft_len: 65_536 },
        noise: Some(SpecNoise {
            band: FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            reading: NoiseReading::Read { level: -107.8125 },
        }),
        tones: vec![ac2_proto::model::CapturedTone {
            order: 2,
            freq: Hz(2000.0),
            level: Some(-72.125),
            lobe: FreqRange {
                lo_hz: Hz(1997.5),
                hi_hz: Hz(2002.5),
            },
            louder: None,
        }],
    };
    t.meta.spectrum = Some(Box::new(sc.clone()));
    let csv = export_csv(&t);
    assert!(
        csv.contains("# analysis: Blackman-Harris window · FIFO 32 frames · 65536 pt\n"),
        "{csv}"
    );
    assert!(
        csv.contains("# band_level: 20–20000 Hz -107.8 dBFS\n"),
        "{csv}"
    );
    let back = import(csv.as_bytes(), ImportFormat::Ac2Csv, ImportRole::Trace).unwrap();
    assert_eq!(back.spectrum.as_deref(), Some(&sc));
    // Smoothed on the display, the file says what the smoothing leaves out, as the graph does.
    t.meta.edit.smoothing = Some(ac2_proto::model::Smoothing {
        fraction: ac2_proto::model::SmoothingFraction::Sixth,
        mode: ac2_proto::model::SmoothingMode::Magnitude,
    });
    let smoothed = export_csv(&t);
    assert!(
        smoothed.contains(
            "# smoothing: generator's tones unsmoothed, rest 1/6 octave, magnitude (display only, \
             not applied)\n"
        ),
        "{smoothed}"
    );
    // A file written before captures kept their tones has none, and the A-weighted level it
    // may hold is dropped; a crafted lobe is refused.
    let line = |v: &serde_json::Value| {
        let old = csv.lines().find(|l| l.starts_with("# spectrum: ")).unwrap();
        let file = csv.replace(old, &format!("# spectrum: {v}"));
        import(file.as_bytes(), ImportFormat::Ac2Csv, ImportRole::Trace)
    };
    let mut v = serde_json::to_value(&sc).unwrap();
    v["tones"][0]["lobe"]["hi_hz"] = 1000.0.into();
    assert_eq!(line(&v).unwrap_err().problem, ImportProblem::BadHeader);
    v.as_object_mut().unwrap().remove("tones");
    v["noise"]["reading"]["a_weighted"] = (-110.25).into();
    let mut without = sc.clone();
    without.tones.clear();
    assert_eq!(line(&v).unwrap().spectrum.as_deref(), Some(&without));
    // A file without the line (or a transfer) reads without.
    let tf = export_csv(&delayed(7, 3, 0.0, 0.0, 0.97));
    assert!(!tf.contains("# spectrum: "));
    let back = import(tf.as_bytes(), ImportFormat::Ac2Csv, ImportRole::Trace).unwrap();
    assert_eq!(back.spectrum, None);
}
