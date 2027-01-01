//! Level-steps exports: the table re-imports exactly, every token of a figure survives, and
//! a session saves the trace as its one CSV.

use super::*;

pub(super) fn trace(id: u32) -> StoredTrace {
    let d = ac2_proto::samples::level_steps_data();
    let grid = ac2_traces::text::level_steps::grid(d.info.steps[0].freq);
    let source = TraceSource::LevelSteps {
        meas: MeasId(13),
        meas_name: "Rack L steps".into(),
        run: ac2_proto::units::LevelStepsId(3),
        number: 1,
        epoch: StreamEpoch(2),
    };
    StoredTrace {
        meta: meta(id, source, 0.0, TraceKind::LevelSteps, &grid),
        grid,
        columns: ac2_traces::text::level_steps::columns().into(),
        sweep: None,
        dynamics: None,
        level_steps: Some(Box::new(d)),
        ir: None,
        mic_curve: None,
        crosstalk_mics: Vec::new(),
    }
}

#[test]
fn level_steps_csv_and_session_round_trip() {
    let mut t = trace(9);
    t.meta.clocks_lost = vec!["ketunkolo".into(), "pupu, the \"old\" one".into()];
    let d = t.level_steps.as_deref().unwrap();
    let csv = export_csv(&t);
    assert!(csv.contains("# kind: level steps\n"), "{}", &csv[..600]);
    assert!(csv.contains("\n# level_steps_info: {\"sample_rate_hz\":48000.0,"));
    assert!(csv.contains("\"name\":\"pupu in 6\""), "{csv}");
    assert!(csv.contains("\n# level_steps_rows: {\"rows\":6}\ninput,step,freq_hz,level_dbfs,"));
    for token in ["<=-92", "cant_tell", ",true\n", "-71.25"] {
        assert!(csv.contains(token), "{token}");
    }
    let back = import(csv.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap();
    assert_eq!(back.clocks_lost, t.meta.clocks_lost);
    assert_eq!(back.kind, TraceKind::LevelSteps);
    assert_eq!(back.grid, t.grid);
    assert_eq!(back.level_steps.as_deref(), Some(d));
    assert!(back.level_steps.as_deref().unwrap().incomplete());
    // A level-steps export has no magnitude to be a target.
    assert!(import(csv.as_bytes(), ImportFormat::Ac2Csv, ImportRole::Target).is_err());
    // A row with an unknown token is refused, naming its line.
    let bad = csv.replacen("cant_tell", "soon", 1);
    let e = import(bad.as_bytes(), ImportFormat::Auto, ImportRole::Trace).unwrap_err();
    assert_eq!(e.problem, ImportProblem::BadNumber);
    assert!(e.line.is_some());
    // A table cut short is refused.
    let cut = &csv[..csv.rfind('\n').unwrap()];
    let cut = &cut[..cut.rfind('\n').unwrap() + 1];
    assert!(import(cut.as_bytes(), ImportFormat::Auto, ImportRole::Trace).is_err());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("steps");
    let sess = Session {
        saved_at: WallNs(1_790_000_000_000_000_001),
        measurements: vec![],
        spl_logs: vec![],
        traces: vec![t.clone()],
        walks: vec![],
        plans: vec![],
        remote_inputs: vec![],
    };
    session::save(&dir, &sess).unwrap();
    let back = session::load(&dir).unwrap();
    let b = &back.traces[0];
    assert_eq!(b.meta, t.meta);
    assert_eq!(b.level_steps.as_deref(), Some(d));
    assert!(b.data(&[]).level_steps.is_some());
}
