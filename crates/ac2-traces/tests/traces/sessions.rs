//! Session directory round trips, autosave and refusals.

use super::*;

/// The sample layout with its first pane's loudness readout dragged and scaled, so the
/// round trip carries the fifth plate.
fn layout_with_a_moved_loudness_plate() -> ac2_proto::model::layout::PaneLayout {
    let mut l = ac2_proto::samples::pane_layout();
    l.panes_mut()[0].plates.loudness = ac2_proto::model::layout::LayoutPlate {
        at: Some([0.75, 0.25]),
        scale: 1.5,
    };
    l
}

pub(super) fn session_sample() -> Session {
    let mut a = delayed(4, 2, 0.0125, 0.0125, 0.95);
    a.meta.edit.slot = Some(1);
    a.columns.mag_db[200] = 9.0;
    a.meta.edit.smoothing = Some(Smoothing {
        fraction: SmoothingFraction::Third,
        mode: SmoothingMode::MagnitudePhase,
    });
    a.meta.edit.visible = false;
    let b = delayed(9, 2, 0.0100, 0.0100, 0.9);
    Session {
        saved_at: WallNs(1_790_000_000_123_456_789),
        measurements: vec![
            SavedMeasurement {
                id: MeasId(1),
                config: MeasConfig {
                    scope: ac2_proto::model::MeasScope::Session,
                    name: "main".into(),
                    kind: MeasKind::Transfer {
                        config: TransferConfig {
                            reference_input: 0,
                            measurement_input: 1,
                            averaging: TfAveraging::Fifo { blocks: 8 },
                            resolution: Resolution::FortyEighth.into(),
                            smoothing: None,
                            depth: DepthPolicy::EqualConfidence,
                            lf_window: ac2_proto::model::LfWindow::Standard,
                            peak: ac2_proto::model::PeakMode::Off,
                        },
                    },
                    stimulus: None,
                },
                running: true,
                delay: Some(SavedDelay {
                    applied: Seconds(0.0125),
                    nudged: Seconds(0.000_25),
                    tracking: false,
                }),
                colour: None,
                layout: Some(layout_with_a_moved_loudness_plate()),
                offset: ac2_proto::units::Db(0.0),
                polarity: ac2_proto::model::Polarity::Normal,
                coherence_mask: None,
                phase_reference: None,
                visible: true,
                eq: Vec::new(),
                next_run: 4,
            },
            SavedMeasurement {
                id: MeasId(2),
                config: MeasConfig {
                    scope: ac2_proto::model::MeasScope::Session,
                    name: "FOH SPL".into(),
                    kind: MeasKind::Spl {
                        config: SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast),
                    },
                    stimulus: None,
                },
                running: true,
                delay: None,
                colour: None,
                layout: None,
                offset: ac2_proto::units::Db(0.0),
                polarity: ac2_proto::model::Polarity::Normal,
                coherence_mask: None,
                phase_reference: None,
                visible: true,
                eq: Vec::new(),
                next_run: 1,
            },
        ],
        spl_logs: vec![SavedSplLog {
            info: SplLogInfo {
                meas: MeasId(2),
                name: "FOH SPL".into(),
                input: 1,
                mic: None,
                curve: ac2_proto::model::LogCurve::None,
                zone: "Europe/Helsinki".into(),
                started: WallNs(1_789_999_000_000_000_000),
            },
            rows: (0..3)
                .map(|k| SplLogRow {
                    second: k,
                    run: 0,
                    start: WallNs(1_790_000_000_000_000_000 + k * 1_000_000_000),
                    clock: ac2_proto::model::LogClock::CORRECTED,
                    gap: (k == 0).then_some(ac2_proto::model::LogGap::Known),
                    measured: Seconds(1.0),
                    laeq: Dbfs(-25.5 + k as f64),
                    lceq: Dbfs(-23.25),
                    lzeq: Dbfs(-22.0),
                    lcpeak: Dbfs(-5.5),
                    lafmax: Dbfs(-20.25),
                    sensitivity: Some(Db(120.0)),
                    position: Some(ac2_proto::model::PositionCorrection::both(3.0)),
                })
                .collect(),
            // Quarter-dB levels: the file's 0.01 dB reads them back exactly.
            bands: (0..2)
                .map(|k| ac2_traces::band_log::BandLogRow {
                    second: k,
                    run: 0,
                    start: WallNs(1_790_000_000_000_000_000 + k * 1_000_000_000),
                    clock: ac2_proto::model::LogClock::CORRECTED,
                    gap: (k == 0).then_some(ac2_proto::model::LogGap::Known),
                    measured: Seconds(1.0),
                    utc_offset_s: 7_200,
                    levels: std::array::from_fn(|i| -60.25 + i as f32 * 0.5 + k as f32),
                    correction: Db(if k == 0 { 0.0 } else { 5.0 }),
                    period: if k == 0 {
                        Some(ac2_proto::model::BandPeriod::Day)
                    } else {
                        None
                    },
                    sensitivity: Some(Db(120.0)),
                })
                .collect(),
            mark: None,
        }],
        traces: vec![a, b],
        walks: vec![ac2_proto::samples::walk()],
        plans: vec![ac2_proto::samples::plan()],
        remote_inputs: vec![ac2_proto::model::RemoteInput {
            slot: 0,
            rig: ac2_proto::units::RigId(0x0123_4567_89ab_cdef),
            rig_name: "pupu".into(),
            channel: 2,
        }],
    }
}

#[test]
fn session_round_trip_and_generations() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("show");
    let s = session_sample();
    session::save(&dir, &s).unwrap();
    let back = session::load(&dir).unwrap();
    assert_eq!(back.saved_at, s.saved_at);
    assert_eq!(back.measurements, s.measurements);
    assert_eq!(back.walks, s.walks);
    assert_eq!(back.plans, s.plans);
    assert_eq!(back.spl_logs.len(), 1);
    assert_eq!(back.spl_logs[0].info, s.spl_logs[0].info);
    assert_eq!(back.spl_logs[0].rows.len(), 3);
    for (x, y) in back.spl_logs[0].rows.iter().zip(&s.spl_logs[0].rows) {
        assert_eq!(
            (x.start, x.measured, x.sensitivity),
            (y.start, y.measured, y.sensitivity)
        );
        assert!((x.laeq.0 - y.laeq.0).abs() < 1e-9);
    }
    // The band log beside it comes back as written.
    assert_eq!(back.spl_logs[0].bands, s.spl_logs[0].bands);
    assert_eq!(back.traces.len(), 2);
    // Columns come back unsmoothed (bit for bit) with the smoothing as an edit.
    assert_eq!(
        back.traces[0].meta.edit.smoothing,
        s.traces[0].meta.edit.smoothing
    );
    assert_eq!(back.traces[0].columns.mag_db[200], 9.0);
    for (x, y) in back.traces.iter().zip(&s.traces) {
        assert_eq!(x.meta, y.meta);
        assert_eq!(x.grid, y.grid);
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&x.columns.mag_db), bits(&y.columns.mag_db));
        assert_eq!(
            bits(x.columns.phase_deg.as_ref().unwrap()),
            bits(y.columns.phase_deg.as_ref().unwrap())
        );
    }
    // A second save with one trace leaves only that generation's file behind.
    let mut s2 = s.clone();
    s2.saved_at = WallNs(s.saved_at.0 + 1);
    s2.traces.truncate(1);
    session::save(&dir, &s2).unwrap();
    let files: Vec<_> = std::fs::read_dir(dir.join("traces"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].starts_with("4-"), "{files:?}");
    let mut logs: Vec<_> = std::fs::read_dir(dir.join("spl"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    logs.sort();
    assert_eq!(
        logs,
        vec![
            format!("{}-2.bands.csv", s2.saved_at.0),
            format!("{}-2.csv", s2.saved_at.0)
        ]
    );
    assert_eq!(session::load(&dir).unwrap().traces.len(), 1);
    let listed = session::list(tmp.path(), &session::upgrade::STEPS).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, "show");
}

/// The autosave's in-place save: an unchanged trace's file is not written again, a renamed
/// trace gets a new file, the replaced manifest stays as the previous one with its files,
/// and a linked SPL log (appended to by its owner, cut short at its end) is named, kept and
/// read back up to its last whole line.
#[test]
fn autosave_in_place_writes_only_what_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("autosave");
    let mut names = session::TraceNames::default();
    let mut s = session_sample();
    let log = s.spl_logs.pop().unwrap();
    std::fs::create_dir_all(dir.join(session::SPL_DIR)).unwrap();
    let rel = format!("{}/2-live.csv", session::SPL_DIR);
    let mut text = ac2_proto::spl_log::export_csv(&log.info, &log.rows);
    let whole_len = text.len();
    text.push_str("2026-09-21T14:17:2"); // An append cut short.
    std::fs::write(dir.join(&rel), &text).unwrap();
    let linked = [session::SavedSplLogFile {
        meas: MeasId(2),
        file: rel.clone(),
        bands: None,
    }];
    let first =
        session::save_autosave(&dir, &s, &linked, &[], &session::upgrade::STEPS, &mut names)
            .unwrap();
    assert!(!dir.join(session::PREV_MANIFEST).exists());
    let stamp = |f: &str| {
        let m = std::fs::metadata(dir.join(f)).unwrap();
        (m.modified().unwrap(), m.len())
    };
    let before: Vec<_> = first.traces.iter().map(|t| stamp(&t.file)).collect();
    let log_before = stamp(&rel);

    // The same content again: the same files, untouched.
    s.saved_at = WallNs(s.saved_at.0 + 1);
    let second =
        session::save_autosave(&dir, &s, &linked, &[], &session::upgrade::STEPS, &mut names)
            .unwrap();
    assert_eq!(
        first.traces.iter().map(|t| &t.file).collect::<Vec<_>>(),
        second.traces.iter().map(|t| &t.file).collect::<Vec<_>>()
    );
    let after: Vec<_> = second.traces.iter().map(|t| stamp(&t.file)).collect();
    assert_eq!(before, after);
    assert_eq!(stamp(&rel), log_before);
    let prev = session::read_manifest_with(
        &dir,
        session::PREV_MANIFEST,
        session::upgrade::Reader::this_version(),
    )
    .unwrap();
    assert_eq!(prev.saved_at, first.saved_at);

    // A rename: that trace's file is new, the other one stays; the previous manifest's
    // files are kept for it.
    s.saved_at = WallNs(s.saved_at.0 + 1);
    s.traces[0].meta.edit.name = "renamed".into();
    let third =
        session::save_autosave(&dir, &s, &linked, &[], &session::upgrade::STEPS, &mut names)
            .unwrap();
    assert_ne!(third.traces[0].file, second.traces[0].file);
    assert_eq!(third.traces[1].file, second.traces[1].file);
    assert!(dir.join(&second.traces[0].file).exists());
    let (old, _) = session::load_named(&dir, session::PREV_MANIFEST).unwrap();
    assert_eq!(old.traces[0].meta.edit.name, first.traces[0].meta.edit.name);
    // One save later the file only the oldest manifest named is gone.
    s.saved_at = WallNs(s.saved_at.0 + 1);
    session::save_autosave(&dir, &s, &linked, &[], &session::upgrade::STEPS, &mut names).unwrap();
    assert!(!dir.join(&second.traces[0].file).exists());

    let (back, on_disk) = session::load_named(&dir, session::MANIFEST).unwrap();
    assert_eq!(back.traces[0].meta.edit.name, "renamed");
    assert_eq!(back.spl_logs[0].rows.len(), log.rows.len());
    assert_eq!(
        on_disk,
        vec![session::SplLogOnDisk {
            meas: MeasId(2),
            file: rel,
            rows: log.rows.len() as u64,
            complete_len: whole_len as u64,
            bands: None,
            mark_fault: Some("no high-water mark".into()),
        }]
    );
}

#[test]
fn session_refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("s");
    session::save(&dir, &session_sample()).unwrap();
    let m = dir.join(session::MANIFEST);
    let text = std::fs::read_to_string(&m).unwrap();
    // A session older than the floor of the upgrade is refused with its version named,
    // never read best-effort.
    let (now, before) = (session::VERSION, session::FLOOR - 1);
    std::fs::write(
        &m,
        text.replace(
            &format!("\"version\": {now}"),
            &format!("\"version\": {before}"),
        ),
    )
    .unwrap();
    let e = session::load(&dir).unwrap_err();
    assert_eq!(
        e,
        SessionError::Version {
            path: dir.clone(),
            found: before
        }
    );
    assert!(e.to_string().contains(&format!("{now} only")), "{e}");
    assert_eq!(
        session::load(&tmp.path().join("missing")),
        Err(SessionError::NotFound(tmp.path().join("missing")))
    );
    // A directory with other files is not overwritten.
    let other = tmp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("notes.txt"), "x").unwrap();
    assert_eq!(
        session::save(&other, &session_sample()),
        Err(SessionError::NotASession(other.clone()))
    );
    for good in [
        "friday show-2",
        "v1.2 final",
        "console",
        "com10",
        "nullable",
    ] {
        assert!(session::validate_name(good).is_ok(), "{good:?}");
    }
    for bad in [
        "", "..", "../x", "a/b", ".hidden", "a\\b", " x", "show.", "C:x", "CON", "nul.csv", "Com1",
        "lpt9.old", "aux ",
    ] {
        assert!(session::validate_name(bad).is_err(), "{bad:?}");
    }
}

/// A write whose replaced manifest does not read removes no file: what that manifest named
/// is not known.
#[test]
fn a_replaced_manifest_that_does_not_read_sweeps_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("autosave");
    let mut s = session_sample();
    let steps = &session::upgrade::STEPS;
    let mut names = session::TraceNames::default();
    let first = session::save_autosave(&dir, &s, &[], &[], steps, &mut names).unwrap();
    std::fs::write(dir.join(session::MANIFEST), b"{ torn").unwrap();
    s.saved_at = WallNs(s.saved_at.0 + 1);
    s.traces[0].meta.edit.name = "renamed".into();
    let second = session::save_autosave(&dir, &s, &[], &[], steps, &mut names).unwrap();
    assert_ne!(second.traces[0].file, first.traces[0].file);
    assert!(dir.join(&first.traces[0].file).exists());
}

/// A silent input's trace has no level in any column. Whatever the kind, a session holding
/// it opens with the same gaps; the same file given to an import is refused.
#[test]
fn traces_without_a_magnitude_round_trip() {
    let scale = ac2_proto::model::LevelScale::Dbfs;
    let rta = TraceKind::Rta {
        scale,
        weighting: Some(ac2_proto::model::Weighting::A),
    };
    let spectrum = TraceKind::Spectrum {
        scale,
        level: ac2_proto::model::SpecLevel::Tone,
    };
    let mut a = [
        delayed(1, 2, 0.0125, 0.0125, 0.95),
        averaging::level_trace(2, spectrum, grid()),
        averaging::level_trace(3, rta, averaging::third_octaves(-10, 10)),
        sweep::sweep_trace(4),
        // One column left: a narrow band, or a path that passes one band only.
        averaging::level_trace(5, rta, averaging::third_octaves(-10, 10)),
    ];
    for t in &mut a {
        t.columns.mag_db.fill(f32::NAN);
        if let Some(p) = &mut t.columns.phase_deg {
            p.fill(f32::NAN);
        }
    }
    a[4].columns.mag_db[3] = -20.0;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("silent");
    let s = Session {
        saved_at: WallNs(1_790_000_000_000_000_001),
        measurements: vec![],
        spl_logs: vec![],
        traces: a.to_vec(),
        walks: vec![],
        plans: vec![],
        remote_inputs: vec![],
    };
    session::save(&dir, &s).unwrap();
    let back = session::load(&dir).unwrap();
    assert_eq!(back.traces.len(), a.len());
    for (b, t) in back.traces.iter().zip(&a) {
        // As text, where a gap (NaN) equals itself.
        assert_eq!(format!("{:?}", b.columns), format!("{:?}", t.columns));
        assert_eq!((&b.meta, &b.grid), (&t.meta, &t.grid));
        for format in [ImportFormat::Ac2Csv, ImportFormat::Auto] {
            let e = import(export_csv(t).as_bytes(), format, ImportRole::Trace).unwrap_err();
            assert_eq!(e.problem, ImportProblem::NoData, "{:?}", t.meta.kind);
        }
    }
}
