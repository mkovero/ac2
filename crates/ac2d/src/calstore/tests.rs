use super::*;
use ac2_proto::model::{
    CalBasis, CalKey, CalMethod, CurveChoice, ElectricalConnection, InputKind, LineCal, LineCalKey,
    MicLoading, Pair, PairSide, SensitivitySource, SplCal,
};
use ac2_proto::units::{Db, DbSpl, Dbfs, Hz, MvPerPa, Ohms, Volts, WallNs};

fn key(dev: &str, ch: u16, mic: &str) -> CalKey {
    CalKey {
        device: DeviceId(dev.into()),
        channel: ch,
        mic: mic.into(),
    }
}

fn spl(sens: f64, at: u64, freq: f64) -> SplCal {
    SplCal {
        sensitivity: Db(sens),
        method: CalMethod::Acoustic {
            calibrator_level: DbSpl(94.0),
        },
        freq: Hz(freq),
        measured: Dbfs(94.0 - sens),
        calibrated_at: WallNs(at),
    }
}

/// An electrical calibration: 15 mV in-line read at −40 dBFS with the data sheet's
/// 15 mV/Pa, the tone at `freq`.
fn electrical(at: u64, freq: f64) -> SplCal {
    SplCal {
        sensitivity: Db(cal::electrical_sensitivity_db(1.5, 15.0)),
        method: CalMethod::Electrical {
            connection: ElectricalConnection::InLine,
            volts: Volts(0.015),
            full_scale: Volts(1.5),
            mic_sensitivity: MvPerPa(15.0),
            mic_sensitivity_from: SensitivitySource::DataSheet {
                label: "0°".into(),
                file_name: "449350_34804_0Grad.txt".into(),
            },
            loading: None,
            uncertainty: Db(1.0),
        },
        freq: Hz(freq),
        measured: Dbfs(-40.0),
        calibrated_at: WallNs(at),
    }
}

const ACOUSTIC: CalBasis = CalBasis::Acoustic {
    calibrator_level: DbSpl(94.0),
};

fn entry(k: CalKey, s: SplCal) -> CalEntry {
    CalEntry { key: k, spl: s }
}

fn curve_ref(label: &str, at: u64) -> MicCurveRef {
    MicCurveRef {
        label: label.into(),
        file_name: format!("{label}.frd"),
        content_hash: content_hash(label.as_bytes()),
        points: 3,
        f_lo: Hz(20.0),
        f_hi: Hz(10_000.0),
        imported_at: WallNs(at),
        stated_sensitivity: Some(15.0),
    }
}

fn setup(ch: u16, mic: Option<&str>, curve: CurveChoice) -> InputSetup {
    InputSetup {
        channel: ch,
        kind: InputKind::Mic {
            mic: mic.map(Into::into),
            curve,
        },
        pair: None,
    }
}

fn line(ch: u16, pair: Option<PairSide>) -> InputSetup {
    InputSetup {
        channel: ch,
        kind: InputKind::Line,
        pair,
    }
}

fn label(l: &str) -> CurveChoice {
    CurveChoice::Curve { label: l.into() }
}

fn points(gain_hi: f64) -> Arc<MicCurve> {
    Arc::new(MicCurve::from_points(&[(20.0, 0.0), (1000.0, 0.0), (10_000.0, gain_hi)]).expect("c"))
}

fn id(mic: &str, label: &str) -> MicCurveId {
    MicCurveId {
        mic: mic.into(),
        label: label.into(),
    }
}

fn state(c: &Contents) -> State {
    let mut s = ac2_proto::samples::state();
    s.calibrations = c.calibrations.clone();
    s.line_calibrations = c.line_calibrations.clone();
    s.mics = c.mics.clone();
    s.inputs = c.inputs.clone();
    s.pairs = c.pairs.clone();
    s
}

#[test]
fn sensitivity_matching_rules() {
    let dev = DeviceId("hw:A".into());
    let mut c = Contents {
        calibrations: vec![
            entry(key("hw:A", 2, "M30"), spl(120.0, 10, 1000.0)),
            entry(key("hw:A", 2, "ECM"), spl(110.0, 20, 1000.0)),
            entry(key("hw:B", 5, "UMIK"), spl(100.0, 5, 250.0)),
        ],
        ..Contents::default()
    };
    let store = CalStore::memory();
    let mut r = |inputs: Vec<InputSetup>, ch: u16| {
        c.inputs = inputs;
        resolve(&state(&c), &store, &dev, ch)
    };

    // Exact device + channel + mic.
    let x = r(vec![setup(2, Some("M30"), CurveChoice::Off)], 2);
    assert_eq!(
        x.status,
        CalStatus::Verified {
            calibrated_at: WallNs(10),
            basis: ACOUSTIC,
        }
    );
    assert_eq!(x.sensitivity, Some(120.0));
    // Another mic on this input: the newest calibration of this input, flagged.
    let x = r(vec![setup(2, Some("Other"), CurveChoice::Off)], 2);
    assert_eq!(
        x.status,
        CalStatus::OtherMicOrInput {
            calibrated_at: WallNs(20),
            basis: ACOUSTIC,
        }
    );
    assert_eq!(x.sensitivity, Some(110.0));
    // No mic name set: same, flagged (never verified without a name).
    let x = r(vec![], 2);
    assert!(matches!(x.status, CalStatus::OtherMicOrInput { .. }));
    // The mic moved to another input / device: its calibration, flagged.
    let x = r(vec![setup(7, Some("UMIK"), CurveChoice::Off)], 7);
    assert_eq!(
        x.status,
        CalStatus::OtherMicOrInput {
            calibrated_at: WallNs(5),
            basis: ACOUSTIC,
        }
    );
    assert_eq!(x.sensitivity, Some(100.0));
    // Nothing applies.
    let x = r(vec![setup(7, Some("New"), CurveChoice::Off)], 7);
    assert_eq!(x.status, CalStatus::Uncalibrated);
    assert_eq!(x.sensitivity, None);
}

#[test]
fn only_the_chosen_curve_applies() {
    let dev = DeviceId("hw:A".into());
    let mut c = Contents {
        calibrations: vec![entry(key("hw:A", 2, "MM1"), spl(120.0, 10, 250.0))],
        mics: vec![Mic {
            name: "MM1".into(),
            curves: vec![curve_ref("0°", 1), curve_ref("90°", 2)],
        }],
        inputs: vec![],
        line_calibrations: vec![],
        pairs: vec![],
    };
    let mut store = CalStore::memory();
    let mut curves = HashMap::new();
    curves.insert(id("MM1", "0°"), points(1.0));
    curves.insert(id("MM1", "90°"), points(6.0));
    store.persist(&c, curves).expect("memory persist");
    let mut r = |row: InputSetup| {
        let ch = row.channel;
        c.inputs = vec![row];
        resolve(&state(&c), &store, &dev, ch)
    };

    // The chosen curve, normalised at the calibration's calibrator frequency.
    let x = r(setup(2, Some("MM1"), label("90°")));
    let k = x.correction.expect("curve");
    assert_eq!(k.f_norm(), 250.0);
    assert!((k.db(10_000.0) - 6.0).abs() < 1e-12);
    assert_eq!(x.curve.map(|c| c.label), Some("90°".into()));
    let x = r(setup(2, Some("MM1"), label("0°")));
    assert!((x.correction.expect("curve").db(10_000.0) - 1.0).abs() < 1e-12);
    // Off, none chosen among two, a label not stored, another mic: nothing applies.
    for row in [
        setup(2, Some("MM1"), CurveChoice::Off),
        setup(2, Some("MM1"), CurveChoice::NotChosen),
        setup(2, Some("MM1"), label("45°")),
        setup(2, Some("ECM"), label("0°")),
        setup(2, None, CurveChoice::NotChosen),
    ] {
        let x = r(row.clone());
        assert!(x.correction.is_none() && x.curve.is_none(), "{row:?}");
    }
    // The curve follows the mic to an uncalibrated input: normalised at 1 kHz.
    let x = r(setup(5, Some("MM1"), label("90°")));
    assert_eq!(x.correction.expect("curve").f_norm(), 250.0);
    c.calibrations.clear();
    let mut store2 = CalStore::memory();
    let mut curves = HashMap::new();
    curves.insert(id("MM1", "90°"), points(6.0));
    store2.persist(&c, curves).expect("memory persist");
    c.inputs = vec![setup(5, Some("MM1"), label("90°"))];
    let x = resolve(&state(&c), &store2, &dev, 5);
    assert_eq!(x.correction.expect("curve").f_norm(), DEFAULT_F_NORM);
    // An electrical calibration read at 250 Hz still normalises at 1 kHz: the data-sheet
    // sensitivity is the capsule's there. Its basis travels with the status.
    c.calibrations = vec![entry(key("hw:A", 5, "MM1"), electrical(30, 250.0))];
    let x = resolve(&state(&c), &store2, &dev, 5);
    assert_eq!(x.correction.expect("curve").f_norm(), 1000.0);
    assert!(matches!(
        x.status,
        CalStatus::Verified {
            basis: CalBasis::Electrical {
                data_sheet: true,
                ..
            },
            ..
        }
    ));
    assert!((x.sensitivity.expect("calibrated") - 133.979_400_086_720_4).abs() < 1e-9);
}

#[test]
fn file_round_trip_and_atomic_write() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("cal").join("calibrations.json");
    let (mut s, c) = CalStore::open(&path);
    assert_eq!(c, Contents::default());
    s.check().expect("missing file is fine");
    let c = Contents {
        calibrations: vec![
            entry(
                key("hw:A", 2, "M30 #1"),
                spl(120.050_816_734_789_08, 10, 1000.0),
            ),
            entry(key("hw:A", 3, "ECM"), spl(110.0, 20, 1000.0)),
            entry(key("hw:A", 4, "MM1"), electrical(30, 997.0)),
        ],
        mics: vec![Mic {
            name: "M30 #1".into(),
            curves: vec![curve_ref("0°", 3), curve_ref("90°", 4)],
        }],
        line_calibrations: vec![LineCalEntry {
            key: LineCalKey {
                device: DeviceId("hw:A".into()),
                channel: 6,
            },
            line: LineCal {
                v_fs: Volts(3.461_5),
                volts: Volts(1.227_7),
                measured: Dbfs(-9.0),
                calibrated_at: WallNs(40),
            },
        }],
        inputs: vec![
            setup(2, Some("M30 #1"), label("90°")),
            setup(3, None, CurveChoice::NotChosen),
            setup(4, Some("ECM"), CurveChoice::Off),
            line(6, Some(PairSide::Left)),
            line(7, Some(PairSide::Right)),
            InputSetup {
                channel: 8,
                kind: InputKind::Digital,
                pair: None,
            },
        ],
        pairs: vec![Pair {
            left: 6,
            right: 7,
            name: Some("Main".into()),
        }],
    };
    let mut curves = HashMap::new();
    curves.insert(id("M30 #1", "0°"), points(1.5));
    curves.insert(id("M30 #1", "90°"), points(4.5));
    s.persist(&c, curves).expect("persist");
    // Only the file itself: no temporary left behind.
    let names: Vec<_> = std::fs::read_dir(path.parent().expect("dir"))
        .expect("ls")
        .map(|d| d.expect("e").file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    // The times are decimal strings: a reader with double-precision numbers keeps them.
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    assert_eq!(doc["sensitivities"][0]["spl"]["calibrated_at"], "10");
    assert_eq!(doc["mics"][0]["curves"][0]["reference"]["imported_at"], "3");
    assert_eq!(doc["lines"][0]["line"]["calibrated_at"], "40");

    let (s2, c2) = CalStore::open(&path);
    s2.check().expect("readable");
    assert_eq!(c2, c);
    assert_eq!(
        s2.curve("M30 #1", "90°").map(|c| c.gains().to_vec()),
        Some(vec![0.0, 0.0, 4.5])
    );
    assert_eq!(
        s2.curve("M30 #1", "0°").map(|c| c.gains().to_vec()),
        Some(vec![0.0, 0.0, 1.5])
    );
    // The line input resolves to its line calibration, in dBu, with no dB SPL sensitivity.
    let dev = DeviceId("hw:A".into());
    let x = resolve(&state(&c2), &s2, &dev, 6);
    assert_eq!(x.sensitivity, None);
    assert!(matches!(
        x.status,
        CalStatus::Line {
            calibrated_at: WallNs(40),
            ..
        }
    ));
    assert_eq!(
        resolve(&state(&c2), &s2, &dev, 7).status,
        CalStatus::Uncalibrated
    );
    assert_eq!(
        resolve(&state(&c2), &s2, &dev, 8).status,
        CalStatus::Uncalibrated
    );
}

/// The pair sides written must agree with the pair list, and the pairs obey their rules: a
/// file that says otherwise was not written by this daemon.
#[test]
fn pairs_in_the_file_are_checked() {
    let head =
        r#"{"format":"ac2-calibrations","version":5,"sensitivities":[],"lines":[],"mics":[],"#;
    let ok = format!(
        r#"{head}"inputs":[{{"channel":0,"kind":{{"type":"line"}},"pair":"left"}},{{"channel":1,"kind":{{"type":"line"}},"pair":"right"}}],"pairs":[{{"left":0,"right":1,"name":null}}]}}"#
    );
    let (c, _) = parse(ok.as_bytes()).expect("valid");
    assert_eq!(c.pairs.len(), 1);
    assert_eq!(c.inputs[1].pair, Some(PairSide::Right));
    let sides_wrong = format!(
        r#"{head}"inputs":[{{"channel":0,"kind":{{"type":"line"}},"pair":null}},{{"channel":1,"kind":{{"type":"line"}},"pair":"right"}}],"pairs":[{{"left":0,"right":1,"name":null}}]}}"#
    );
    assert!(
        parse(sides_wrong.as_bytes())
            .expect_err("pair sides")
            .contains("pair sides")
    );
    let mic_pair = format!(
        r#"{head}"inputs":[{{"channel":0,"kind":{{"type":"mic","mic":null,"curve":{{"type":"not_chosen"}}}},"pair":"left"}},{{"channel":1,"kind":{{"type":"line"}},"pair":"right"}}],"pairs":[{{"left":0,"right":1,"name":null}}]}}"#
    );
    assert!(
        parse(mic_pair.as_bytes())
            .expect_err("microphone")
            .contains("microphone")
    );
    let dup_line = r#"{"format":"ac2-calibrations","version":5,"sensitivities":[],"lines":[{"key":{"device":"d","channel":0},"line":{"v_fs":1.0,"volts":0.5,"measured":-6.0,"calibrated_at":"1"}},{"key":{"device":"d","channel":0},"line":{"v_fs":2.0,"volts":0.5,"measured":-12.0,"calibrated_at":"2"}}],"mics":[],"inputs":[],"pairs":[]}"#;
    assert!(
        parse(dup_line.as_bytes())
            .expect_err("duplicate line")
            .contains("duplicate line")
    );
}

/// The loading travels through the store; a stored electrical calibration that states none
/// (written before the mic's and preamp's impedances could be given) is one taken unloaded,
/// which is what its sensitivity counts.
#[test]
fn electrical_loading_round_trip_and_absent_reads_unloaded() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("calibrations.json");
    let (mut s, _) = CalStore::open(&path);
    let mut loaded = electrical(30, 1000.0);
    let l = MicLoading {
        mic_impedance: Ohms(330.0),
        input_impedance: Ohms(2000.0),
    };
    if let CalMethod::Electrical { loading, .. } = &mut loaded.method {
        *loading = Some(l);
    }
    loaded.sensitivity = Db(cal::electrical_sensitivity_db(
        1.5,
        cal::loaded_sensitivity(MvPerPa(15.0), Some(&l))
            .expect("valid")
            .0,
    ));
    let c = Contents {
        calibrations: vec![
            entry(key("hw:A", 4, "MM1"), loaded),
            entry(key("hw:A", 5, "MM1"), electrical(31, 1000.0)),
        ],
        ..Contents::default()
    };
    s.persist(&c, HashMap::new()).expect("persist");
    let (s2, c2) = CalStore::open(&path);
    s2.check().expect("readable");
    assert_eq!(c2, c);

    // The same file with the key left out entirely reads as unloaded.
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    let mut removed = 0;
    for e in v["sensitivities"].as_array_mut().expect("entries") {
        let m = e["spl"]["method"].as_object_mut().expect("method");
        removed += usize::from(m.remove("loading").is_some());
    }
    assert_eq!(removed, 2);
    std::fs::write(&path, serde_json::to_vec(&v).expect("json")).expect("write");
    let (s3, c3) = CalStore::open(&path);
    s3.check().expect("readable");
    assert_eq!(c3.calibrations[1], c.calibrations[1]);
    assert!(matches!(
        c3.calibrations[0].spl.method,
        CalMethod::Electrical { loading: None, .. }
    ));
}

#[test]
fn a_store_of_an_older_format_is_set_aside() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("calibrations.json");
    let old = br#"{"format":"ac2-calibrations","version":1,"entries":[{"key":{"device":"d","channel":0,"mic":"MM1 34804"},"spl":null,"mic_curve":{"reference":{"name":"c","file_name":"c.txt","content_hash":"0","points":2,"f_lo":20.0,"f_hi":200.0,"imported_at":1},"points":[[20.0,0.0],[200.0,0.0]]}}],"inputs":[{"channel":0,"mic":"MM1 34804","mic_curve":true}]}"#;
    std::fs::write(&path, old).expect("write");
    let (mut s, c) = CalStore::open(&path);
    // Empty and writable: the old file is kept beside, never deleted or read as this format.
    assert_eq!(c, Contents::default());
    s.check().expect("writable");
    let aside = dir.path().join("calibrations.json.v1");
    assert_eq!(std::fs::read(&aside).expect("set aside"), old);
    assert!(!path.exists());
    s.persist(&Contents::default(), HashMap::new())
        .expect("persist");
    assert!(path.exists());
    // A second old file does not overwrite the first one set aside.
    std::fs::write(&path, old).expect("write");
    let (s, _) = CalStore::open(&path);
    s.check().expect("writable");
    let n = std::fs::read_dir(dir.path())
        .expect("ls")
        .filter(|e| {
            e.as_ref().is_ok_and(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("calibrations.json.v1")
            })
        })
        .count();
    assert_eq!(n, 2);

    // Version 2 (sensitivity calibrations without a method) is set aside the same way.
    let v2 = br#"{"format":"ac2-calibrations","version":2,"sensitivities":[{"key":{"device":"d","channel":0,"mic":"M"},"spl":{"sensitivity":120.0,"calibrator_level":94.0,"calibrator_freq":1000.0,"measured":-26.0,"calibrated_at":1}}],"mics":[],"inputs":[]}"#;
    std::fs::write(&path, v2).expect("write");
    let (s, c) = CalStore::open(&path);
    s.check().expect("writable");
    assert_eq!(c, Contents::default());
    assert_eq!(
        std::fs::read(dir.path().join("calibrations.json.v2")).expect("set aside"),
        v2
    );

    // Version 3, the one before this (input rows holding a mic name and curve choice, no
    // line calibrations, no pairs), is set aside the same way: nothing read from it.
    let cal = entry(key("hw:A", 2, "M30"), spl(120.0, 10, 1000.0));
    let v3 = format!(
        r#"{{"format":"ac2-calibrations","version":3,"sensitivities":[{}],"mics":[{{"name":"M30","curves":[{{"reference":{{"label":"0deg","file_name":"c","content_hash":"0","points":2,"f_lo":20.0,"f_hi":200.0,"imported_at":1,"stated_sensitivity":null}},"points":[[20.0,0.0],[200.0,0.0]]}}]}}],"inputs":[{{"channel":2,"mic":"M30","curve":{{"type":"curve","label":"0deg"}}}}]}}"#,
        serde_json::to_string(&cal).expect("json")
    );
    std::fs::write(&path, &v3).expect("write");
    let (mut s, c) = CalStore::open(&path);
    s.check().expect("writable");
    // Reported as a file of another version, never as damage.
    let d = s.take_damage().expect("reported");
    assert!(
        matches!(d.cause, crate::damage::Cause::OtherVersion { found: 3, reads, .. } if reads == VERSION),
        "{d:?}"
    );
    assert_eq!(c, Contents::default());
    assert!(s.curve("M30", "0deg").is_none());
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calibrations.json.v3")).expect("set aside"),
        v3
    );
}

#[test]
fn a_damaged_file_is_kept_and_its_previous_copy_read() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("calibrations.json");
    let good = Contents {
        calibrations: vec![entry(key("hw:A", 2, "M30"), spl(1.0, 1, 1000.0))],
        ..Contents::default()
    };
    for bad in [
        &b"{ not json"[..],
        b"",
        b"\0\0\0\0\0\0",
        br#"{"format":"other","version":2,"sensitivities":[],"mics":[],"inputs":[]}"#,
        br#"{"format":"ac2-calibrations","version":5,"sensitivities":[],"lines":[],"mics":[{"name":"m","curves":[{"reference":{"label":"0deg","file_name":"c","content_hash":"0","points":2,"f_lo":20.0,"f_hi":10.0,"imported_at":"1","stated_sensitivity":null},"points":[[20.0,0.0],[10.0,0.0]]}]}],"inputs":[],"pairs":[]}"#,
        br#"{"format":"ac2-calibrations","version":5,"sensitivities":[],"lines":[],"mics":[{"name":"m","curves":[]}],"inputs":[],"pairs":[]}"#,
    ] {
        // No previous copy: an empty store, writable.
        let _ = std::fs::remove_file(crate::damage::prev_path(&path));
        std::fs::write(&path, bad).expect("write");
        let (mut s, c) = CalStore::open(&path);
        assert_eq!(c, Contents::default());
        s.check().expect("writable");
        let d = s.take_damage().expect("damage");
        assert_eq!(d.kind, ac2_proto::model::StateFile::Calibrations);
        assert_eq!(std::fs::read(d.set_aside_as.expect("aside")).expect("kept"), bad);
        s.persist(&good, HashMap::new()).expect("write");
        s.persist(&Contents::default(), HashMap::new()).expect("write again");

        // A previous copy: what the store held before its last write.
        std::fs::write(&path, bad).expect("write");
        let (mut s, c) = CalStore::open(&path);
        assert_eq!(c, good);
        assert!(s.take_damage().expect("damage").reason.contains("previous copy"));
        std::fs::remove_file(&path).ok();
    }
}

#[test]
fn labels_and_stated_sensitivity_from_the_real_headers() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mic_curves");
    for (file, want) in [
        ("449350_34804_0Grad.txt", "0°"),
        ("449350_34804_90Grad.txt", "90°"),
    ] {
        let bytes = std::fs::read(dir.join(file)).expect("fixture");
        let info = ac2_core::mic_curve::file_info(&bytes, file);
        assert_eq!(cal::default_label(info.angle_deg, file), want);
        assert_eq!(info.stated_sensitivity_mv_per_pa, Some(15.0));
        let c = MicCurve::parse(&bytes).expect("parses");
        assert_eq!(c.len(), 100);
    }
}

#[test]
fn mic_names_labels_and_curve_errors() {
    for ok in ["M30", "M30 #1234", "Ä-mic"] {
        check_mic_name(ok).expect(ok);
    }
    let long = "x".repeat(cal::MAX_MIC_NAME + 1);
    for bad in ["", " M30", "M30 ", "a\tb", long.as_str()] {
        assert_eq!(check_mic_name(bad).expect_err(bad).code, ErrorCode::Invalid);
    }
    for bad in ["", "off", "None", " 0°"] {
        assert_eq!(check_label(bad).expect_err(bad).code, ErrorCode::Invalid);
    }
    let e = curve_error(MicCurveFileError::NotAscending { line: 7 });
    assert_eq!(e.code, ErrorCode::Invalid);
    assert_eq!(
        e.detail,
        Some(ErrorDetail::MicCurveFile {
            line: Some(7),
            reason: MicCurveFileReason::NotAscending
        })
    );
    assert_eq!(content_hash(b""), "cbf29ce484222325");
    assert_eq!(content_hash(b"a"), "af63dc4c8601ec8c");
}

const TORN: &[u8] = b"{\"format\":\"ac2-calibr";

fn good() -> Contents {
    Contents {
        calibrations: vec![entry(key("hw:A", 2, "M30"), spl(1.0, 1, 1000.0))],
        ..Contents::default()
    }
}

/// The files beside the store whose names start with `calibrations.json.`.
fn kept(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .expect("dir")
        .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
        .filter(|n| n.starts_with("calibrations.json."))
        .collect();
    n.sort();
    n
}

/// `calibrations.json` holding `good()` with the same as its previous copy, then torn.
fn torn_with_prev(dir: &Path) -> (PathBuf, Vec<u8>) {
    let path = dir.join("calibrations.json");
    let (mut s, _) = CalStore::open(&path);
    s.persist(&good(), HashMap::new()).expect("write");
    let prev = crate::damage::prev_path(&path);
    std::fs::copy(&path, &prev).expect("prev");
    std::fs::write(&path, TORN).expect("tear");
    let prev_bytes = std::fs::read(&prev).expect("prev");
    (path, prev_bytes)
}

/// A torn file is kept by copy and replaced in place by its previous copy: the store is never
/// without its file, so a cut at any point starts with the previous copy's calibrations.
#[test]
fn a_torn_file_is_replaced_by_its_previous_copy() {
    let dir = tempfile::tempdir().expect("tmp");
    let (path, prev_bytes) = torn_with_prev(dir.path());
    let (mut s, c) = CalStore::open(&path);
    assert_eq!(c, good());
    s.check().expect("writable");
    let d = s.take_damage().expect("damage");
    assert!(d.reason.contains("previous copy"), "{}", d.reason);
    let copy = d.set_aside_as.expect("kept");
    assert_eq!(std::fs::read(&copy).expect("copy"), TORN);
    let names = kept(dir.path());
    assert_eq!(names.len(), 2, "{names:?}");

    // The file now reads whole: a clean start, nothing new beside it.
    let (mut s, c) = CalStore::open(&path);
    assert_eq!(c, good());
    assert!(s.take_damage().is_none());
    assert_eq!(kept(dir.path()), names);
    assert_eq!(
        std::fs::read(crate::damage::prev_path(&path)).expect("prev"),
        prev_bytes
    );
}

#[test]
fn a_torn_file_without_a_previous_copy_is_replaced_by_an_empty_store() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("calibrations.json");
    std::fs::write(&path, TORN).expect("tear");
    let (mut s, c) = CalStore::open(&path);
    assert_eq!(c, Contents::default());
    assert!(
        s.take_damage()
            .expect("damage")
            .reason
            .ends_with("started without it")
    );
    assert!(path.exists());
    let (mut s, c) = CalStore::open(&path);
    assert_eq!(c, Contents::default());
    assert!(s.take_damage().is_none());
}

#[cfg(unix)]
fn mode(dir: &Path, m: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(m)).expect("mode");
}

/// The directory read-only; `false` when writes go through anyway (root).
#[cfg(unix)]
fn read_only(dir: &Path) -> bool {
    mode(dir, 0o555);
    if std::fs::write(dir.join("probe"), b"").is_ok() {
        mode(dir, 0o755);
        return false;
    }
    true
}

/// A start cut after the damaged copy was made, then the replacement failing: the copy
/// already there is used, the damaged file stays, and the next start is the same. A later
/// save never keeps the damaged text as the previous copy.
#[cfg(unix)]
#[test]
fn a_failed_replacement_leaves_the_damaged_file() {
    let dir = tempfile::tempdir().expect("tmp");
    let (path, prev_bytes) = torn_with_prev(dir.path());
    let copy = dir.path().join("calibrations.json.damaged-1");
    std::fs::write(&copy, TORN).expect("copy");
    if !read_only(dir.path()) {
        return;
    }
    let names = kept(dir.path());
    let mut last = None;
    for _ in 0..2 {
        let (mut s, c) = CalStore::open(&path);
        assert_eq!(c, good());
        let d = s.take_damage().expect("damage");
        assert!(
            d.reason.contains("may not have been replaced"),
            "{}",
            d.reason
        );
        assert_eq!(d.set_aside_as.as_ref(), Some(&copy));
        assert_eq!(std::fs::read(&path).expect("file"), TORN);
        assert_eq!(kept(dir.path()), names);
        last = Some(s);
    }
    mode(dir.path(), 0o755);
    let mut s = last.expect("store");
    s.persist(&Contents::default(), HashMap::new())
        .expect("write");
    assert_eq!(
        std::fs::read(crate::damage::prev_path(&path)).expect("prev"),
        prev_bytes
    );
    let (_, c) = CalStore::open(&path);
    assert_eq!(c, Contents::default());
}

/// No copy can be made: the file stays, what was recovered is in force, and the store is
/// read-only with words that say so.
#[cfg(unix)]
#[test]
fn a_damaged_file_that_cannot_be_kept_stays_and_nothing_is_stored() {
    let dir = tempfile::tempdir().expect("tmp");
    let (path, _) = torn_with_prev(dir.path());
    if !read_only(dir.path()) {
        return;
    }
    let names = kept(dir.path());
    let (mut s, c) = CalStore::open(&path);
    mode(dir.path(), 0o755);
    assert_eq!(c, good());
    let e = s.check().expect_err("read-only");
    assert!(
        e.msg
            .contains("was damaged; what was recovered is in force but cannot be stored"),
        "{}",
        e.msg
    );
    assert_eq!(e.msg.matches("free space").count(), 1, "{}", e.msg);
    s.check_readable().expect("in force");
    assert_eq!(s.take_damage().expect("damage").set_aside_as, None);
    assert_eq!(std::fs::read(&path).expect("file"), TORN);
    assert_eq!(kept(dir.path()), names);
}
