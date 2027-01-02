use super::*;

pub(crate) fn with_kind(id: u32, name: &str, kind: MeasKind, running: bool) -> Measurement {
    Measurement {
        id: MeasId(id),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.into(),
            kind,
            stimulus: None,
        },
        running,
        ..tf(id, name)
    }
}

pub(crate) fn sweep_config() -> SweepConfig {
    SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-50.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
        resolution: ac2_proto::model::Resolution::FortyEighth,
    }
}

pub(crate) fn trace(id: u32, name: &str, owner: TraceOwner, source: TraceSource) -> TraceMeta {
    TraceMeta {
        id: TraceId(id),
        edit: TraceEdit {
            name: name.into(),
            colour: Rgb { r: 1, g: 2, b: 3 },
            visible: true,
            locked: false,
            order: id,
            offset: Db(0.0),
            polarity: Polarity::Normal,
            delay_nudge: Seconds(0.0),
            slot: None,
            smoothing: None,
            owner,
        },
        kind: if matches!(source, TraceSource::Sweep { .. }) {
            TraceKind::Sweep
        } else {
            TraceKind::Transfer
        },
        source,
        grid_id: ac2_proto::GridId(1),
        delay: Seconds(0.0),
        depth: None,
        lf_window: None,
        spectrum: None,
        cal: CalState::Uncalibrated,
        mic: None,
        mic_curve: None,
        created_at: WallNs(0),
        eq_in: Vec::new(),
        position: None,
        captured_unsettled: false,
        stale: None,
        superseded: false,
        crosstalk_mic_rev: 0,
        clocks_lost: Vec::new(),
    }
}

pub(crate) fn captured() -> TraceSource {
    TraceSource::Captured {
        meas: MeasId(1),
        meas_name: "Main L".into(),
        epoch: StreamEpoch(1),
        at_sample: SampleIndex(0),
    }
}

pub(crate) fn run(number: u32) -> TraceSource {
    TraceSource::Sweep {
        meas: MeasId(2),
        meas_name: "Genelec 1 m".into(),
        run: SweepId(number),
        number,
        epoch: StreamEpoch(1),
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
        level: Dbfs(-50.0),
        repeats: 1,
        lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
        reference_input: 0,
        measurement_input: 1,
        input_name: "Input 1".into(),
        input_kind: ac2_proto::model::SweepInputKind::Mic,
    }
}

/// The operator's example: a transfer function with two captures and math made on it, a
/// sweep measurement with two runs, an SPL meter, an imported file.
pub(crate) struct Rig {
    meas: Vec<Measurement>,
    traces: Vec<TraceMeta>,
}

pub(crate) fn rig() -> Rig {
    let main = TraceOwner::Meas { meas: MeasId(1) };
    let math = MathConfig::of(
        main,
        MathDomain::Transfer,
        MathExpr::Binary {
            a: Operand::Trace { trace: TraceId(1) },
            op: MathOp::Divide,
            b: Operand::Trace { trace: TraceId(2) },
        },
    );
    Rig {
        meas: vec![
            tf(1, "Main L"),
            with_kind(
                2,
                "Genelec 1 m",
                MeasKind::Sweep {
                    config: sweep_config(),
                },
                false,
            ),
            with_kind(
                3,
                "FOH SPL",
                MeasKind::Spl {
                    config: SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast),
                },
                true,
            ),
            with_kind(4, "pre ÷ post", MeasKind::Math { config: math }, true),
        ],
        traces: vec![
            trace(1, "pre-EQ", main, captured()),
            trace(2, "post-EQ", main, captured()),
            trace(3, "Run 1", TraceOwner::Meas { meas: MeasId(2) }, run(1)),
            trace(4, "Run 2", TraceOwner::Meas { meas: MeasId(2) }, run(2)),
            trace(
                5,
                "1083 94cm",
                TraceOwner::Imported,
                TraceSource::Imported {
                    file_name: "1083 94cm.txt".into(),
                    format: ImportFormat::AnalyzerText,
                    notes: vec![],
                    ir_file: None,
                    level_difference: false,
                },
            ),
        ],
    }
}

pub(crate) fn rows(
    r: &Rig,
    collapsed: &BTreeSet<TraceOwner>,
    selected: Option<MeasId>,
    trace: Option<TraceId>,
) -> Vec<TreeRow> {
    tree_rows(&TreeInput {
        meas: r.meas.iter().map(item).collect(),
        traces: r
            .traces
            .iter()
            .map(|meta| TraceItem {
                meta,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            })
            .collect(),
        collapsed,
        selected,
        selected_trace: trace,
        keys_on_trace: trace.is_some(),
        live_selected: false,
        sweep: None,
        compared: Vec::new(),
        rig: None,
    })
}

/// A compared row says `cmp` as the legend tags its curve; others are unchanged.
#[test]
fn compared_rows_are_marked() {
    let r = rig();
    let none = BTreeSet::new();
    let plain = rows(&r, &none, None, None);
    let marked = tree_rows(&TreeInput {
        meas: r.meas.iter().map(item).collect(),
        traces: r
            .traces
            .iter()
            .map(|meta| TraceItem {
                meta,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            })
            .collect(),
        collapsed: &none,
        selected: None,
        selected_trace: None,
        keys_on_trace: false,
        live_selected: false,
        sweep: None,
        compared: vec![TreeKey::Trace(TraceId(5)), TreeKey::Live(MeasId(1))],
        rig: None,
    });
    for (a, b) in plain.iter().zip(&marked) {
        if matches!(b.key, TreeKey::Trace(TraceId(5)) | TreeKey::Live(MeasId(1))) {
            assert!(b.details.iter().all(|d| d.ends_with(" · cmp")), "{b:?}");
            assert!(b.describe.ends_with("compared (cmp)"));
        } else {
            assert_eq!(a, b);
        }
    }
}

#[test]
fn the_tree_lists_each_measurement_with_what_it_owns() {
    let r = rig();
    let none = BTreeSet::new();
    let t = rows(&r, &none, Some(MeasId(1)), None);
    let lines: Vec<String> = t
        .iter()
        .map(|row| {
            let lead = match (row.depth, row.last) {
                (0, _) => "",
                (_, false) => "  ├ ",
                (_, true) => "  └ ",
            };
            format!("{lead}{} · {}", row.name, row.details[0])
        })
        .collect();
    assert_eq!(
        lines,
        [
            "TF  Main L · running",
            "  ├ Main L (live) · live",
            "  ├ pre-EQ · capture",
            "  ├ post-EQ · capture",
            "  └ pre ÷ post · math (live)",
            "SWEEP  Genelec 1 m · 2 runs",
            "  ├ Run 1 · sweep run · 3 s −50.0 dBFS",
            "  └ Run 2 · sweep run · 3 s −50.0 dBFS",
            "SPL  FOH SPL · running",
            "Imported · 1 trace",
            "  └ 1083 94cm · imported",
        ]
    );
    assert_eq!(t[0].mark, Mark::Active);
    assert_eq!(t[0].collapsed, Some(false));
    assert_eq!(t[1].key, TreeKey::Live(MeasId(1)));
    assert_eq!(t[4].key, TreeKey::Math(MeasId(4)));
    // Every row with a curve has a dot in its curve's colour, filled while shown; a
    // header stands for a group and has none.
    let colour = |id: u32| item(r.meas.iter().find(|m| m.id == MeasId(id)).expect("m")).color;
    assert_eq!(t[1].dot, Some((colour(1), true)), "the live curve");
    assert_eq!(t[2].dot, Some((Color::from_rgba8([1, 2, 3, 255]), true)));
    assert_eq!(t[4].dot, Some((colour(4), true)), "the math result");
    for row in &t {
        assert_eq!(row.dot.is_none(), row.depth == 0, "{row:?}");
    }
    // The order V steps through: group by group.
    let metas: Vec<&TraceMeta> = r.traces.iter().rev().collect();
    let ms: Vec<&Measurement> = r.meas.iter().collect();
    let order: Vec<u32> = trace_order(&ms, &metas).iter().map(|t| t.id.0).collect();
    assert_eq!(order, [1, 2, 3, 4, 5]);
}

#[test]
fn a_trace_selected_after_the_measurement_has_the_keys() {
    let r = rig();
    let none = BTreeSet::new();
    let t = rows(&r, &none, Some(MeasId(1)), Some(TraceId(3)));
    assert_eq!(t[0].mark, Mark::Selected, "outlined: a trace has the keys");
    let run1 = t
        .iter()
        .find(|x| x.key == TreeKey::Trace(TraceId(3)))
        .expect("row");
    assert_eq!(run1.mark, Mark::Active);
    // A math trace selected is marked like a measurement.
    let t = rows(&r, &none, Some(MeasId(4)), None);
    let m = t
        .iter()
        .find(|x| x.key == TreeKey::Math(MeasId(4)))
        .expect("row");
    assert_eq!(m.mark, Mark::Active);
    assert_eq!(t[0].mark, Mark::None);
}

/// The live-curve row picked (Tab, a click): it is marked, its header outlined as when
/// a stored trace has the keys; a stored trace selected after it takes the mark.
#[test]
fn a_live_row_selected_is_marked_and_its_header_outlined() {
    let r = rig();
    let none = BTreeSet::new();
    let input = |trace: Option<TraceId>| TreeInput {
        meas: r.meas.iter().map(item).collect(),
        traces: r
            .traces
            .iter()
            .map(|meta| TraceItem {
                meta,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            })
            .collect(),
        collapsed: &none,
        selected: Some(MeasId(1)),
        selected_trace: trace,
        keys_on_trace: trace.is_some(),
        live_selected: true,
        sweep: None,
        compared: Vec::new(),
        rig: None,
    };
    let mark = |t: &[TreeRow], k: TreeKey| t.iter().find(|x| x.key == k).expect("row").mark;
    let t = tree_rows(&input(None));
    assert_eq!(mark(&t, TreeKey::Meas(MeasId(1))), Mark::Selected);
    assert_eq!(mark(&t, TreeKey::Live(MeasId(1))), Mark::Active);
    let t = tree_rows(&input(Some(TraceId(3))));
    assert_eq!(mark(&t, TreeKey::Live(MeasId(1))), Mark::None);
    assert_eq!(mark(&t, TreeKey::Trace(TraceId(3))), Mark::Active);
    // Not picked: the header has the mark, the live row none.
    let t = rows(&r, &none, Some(MeasId(1)), None);
    assert_eq!(mark(&t, TreeKey::Meas(MeasId(1))), Mark::Active);
    assert_eq!(mark(&t, TreeKey::Live(MeasId(1))), Mark::None);
}

#[test]
fn folded_groups_hide_their_rows_and_say_how_many() {
    let r = rig();
    let folded: BTreeSet<TraceOwner> =
        [TraceOwner::Meas { meas: MeasId(1) }, TraceOwner::Imported].into();
    let t = rows(&r, &folded, None, None);
    let names: Vec<(&str, &str)> = t
        .iter()
        .map(|x| (x.name.as_str(), x.details[0].as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("TF  Main L", "running · 4 folded"),
            ("SWEEP  Genelec 1 m", "2 runs"),
            ("Run 1", "sweep run · 3 s −50.0 dBFS"),
            ("Run 2", "sweep run · 3 s −50.0 dBFS"),
            ("SPL  FOH SPL", "running"),
            ("Imported", "1 trace · folded"),
        ]
    );
    assert_eq!(t[0].collapsed, Some(true));
}

#[test]
fn hidden_curves_read_hidden_and_a_sweep_says_it_plays() {
    let mut r = rig();
    for t in &mut r.traces {
        if t.edit.owner == (TraceOwner::Meas { meas: MeasId(2) }) {
            t.edit.visible = false;
        }
    }
    let none = BTreeSet::new();
    let items: Vec<MeasItem<'_>> = r
        .meas
        .iter()
        .map(|m| MeasItem {
            hidden: m.id == MeasId(1),
            ..item(m)
        })
        .collect();
    let playing = SweepRun {
        id: SweepId(9),
        meas: MeasId(2),
        owner: ClientId("ui".into()),
        name: "Run 3".into(),
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-50.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
        sweep_duration: Seconds(3.0),
        post_roll: Seconds(1.0),
        repeats: 2,
        gate: None,
        resolution: ac2_proto::model::Resolution::FortyEighth,
        lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
        status: SweepStatus::Playing {
            level: 1,
            repeat: 1,
        },
        started_at: WallNs(0),
        clocks_lost: Vec::new(),
    };
    let t = tree_rows(&TreeInput {
        meas: items,
        traces: r
            .traces
            .iter()
            .map(|meta| TraceItem {
                meta,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            })
            .collect(),
        collapsed: &none,
        selected: None,
        selected_trace: None,
        keys_on_trace: false,
        live_selected: false,
        sweep: Some(&playing),
        compared: Vec::new(),
        rig: None,
    });
    assert_eq!(t[0].details[0], "running · hidden");
    assert!(t[0].hidden && t[1].hidden);
    assert_eq!(t[1].details[0], "live · hidden");
    assert_eq!(t[1].dot, Some((item(&r.meas[0]).color, false)), "a ring");
    let sweep = t
        .iter()
        .find(|x| x.key == TreeKey::Meas(MeasId(2)))
        .expect("row");
    assert_eq!(sweep.details[0], "playing 1/2");
    assert!(sweep.hidden, "every run of it is hidden");
}

#[test]
fn deleting_a_measurement_with_traces_asks_keep_delete_or_cancel() {
    let m = tf(1, "Main L");
    let c = delete_choices(&m, None, 3, 0, &[], &[]);
    assert_eq!(c.title, "Delete measurement Main L?");
    assert_eq!(
        c.lines,
        [
            "transfer function · running · it has 3 stored traces.",
            "Keep: they stay, listed under Imported. Delete: they go with Main L; it cannot be \
             undone."
        ]
    );
    let labels: Vec<&str> = c.choices.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Keep them (move to Imported)", "Delete them too", "Cancel"]
    );
    assert_eq!(c.default, KEEP);
    assert_eq!(c.hint, "←/→ choose · Enter confirms · Esc cancels");
    let c = delete_choices(&m, None, 1, 1, &["pre ÷ Main L".into()], &[]);
    assert_eq!(
        c.lines[0],
        "transfer function · running · it has 1 stored trace and 1 math trace."
    );
    assert_eq!(
        c.choices[KEEP].blocked.as_deref(),
        Some("the math trace pre ÷ Main L would lose an operand")
    );
    let out = Some(Freshness::AudioStopped { age_s: 0.0 });
    assert_eq!(
        delete_choices(&m, out, 1, 0, &[], &[]).lines[0],
        "transfer function · audio stopped · it has 1 stored trace."
    );
    assert_eq!(c.default, CANCEL, "Keep is refused: Enter cancels");
    assert_eq!(owned_words(0, 2), "2 math traces");
}

/// A meter kept by the rig is listed first, under a Rig header that says where cues go;
/// the session's measurements follow under their own header; a cued meter's row carries
/// its chip and says the state.
#[test]
fn rig_meters_lead_the_tree_with_their_cue_chip() {
    let mut r = rig();
    let foh = r
        .meas
        .iter_mut()
        .find(|m| m.id == MeasId(3))
        .expect("test value");
    foh.config.scope = MeasScope::Rig;
    let mut osc = ac2_proto::model::Rig {
        osc_target: Some("10.0.0.5:9000".parse().expect("test value")),
        ..Default::default()
    };
    osc.cues.push(RigCue {
        meas: MeasId(3),
        subject: CueSubject::Meter,
        state: CueState::Over,
    });
    let none = BTreeSet::new();
    let rows = tree_rows(&TreeInput {
        meas: r.meas.iter().map(item).collect(),
        traces: Vec::new(),
        collapsed: &none,
        selected: None,
        selected_trace: None,
        keys_on_trace: false,
        live_selected: false,
        sweep: None,
        compared: Vec::new(),
        rig: Some(&osc),
    });
    let names: Vec<&str> = rows
        .iter()
        .filter(|r| r.depth == 0)
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Rig",
            "SPL  FOH SPL",
            "Session",
            "TF  Main L",
            "SWEEP  Genelec 1 m"
        ]
    );
    assert_eq!(rows[0].key, TreeKey::Rig);
    assert_eq!(rows[0].details[0], "1 meter · OSC to 10.0.0.5:9000");
    let foh = rows
        .iter()
        .find(|r| r.key == TreeKey::Meas(MeasId(3)))
        .expect("test value");
    assert_eq!(foh.chip, Some(CueState::Over));
    assert!(foh.describe.ends_with("OSC cue OVER"), "{}", foh.describe);
    assert!(
        rows.iter()
            .filter(|r| r.key != TreeKey::Meas(MeasId(3)))
            .all(|r| r.chip.is_none())
    );
    // V steps through the rig's groups first, as listed.
    let all: Vec<&Measurement> = r.meas.iter().collect();
    assert_eq!(group_order(&all)[0], TraceOwner::Meas { meas: MeasId(3) });
    // With no rig meter, no headers: the tree reads as before.
    r.meas
        .iter_mut()
        .for_each(|m| m.config.scope = MeasScope::Session);
    let plain = rows_of(&r, &osc);
    assert!(
        plain
            .iter()
            .all(|r| !matches!(r.key, TreeKey::Rig | TreeKey::Session))
    );
}

fn rows_of(r: &Rig, osc: &ac2_proto::model::Rig) -> Vec<TreeRow> {
    let none = BTreeSet::new();
    tree_rows(&TreeInput {
        meas: r.meas.iter().map(item).collect(),
        traces: Vec::new(),
        collapsed: &none,
        selected: None,
        selected_trace: None,
        keys_on_trace: false,
        live_selected: false,
        sweep: None,
        compared: Vec::new(),
        rig: Some(osc),
    })
}

/// A run of several mics stores a trace per mic: the measurement counts runs, not traces,
/// and the toast says how many traces the run stored.
#[test]
fn a_run_of_two_mics_counts_once() {
    let mut r = rig();
    let mut far = run(2);
    if let TraceSource::Sweep {
        measurement_input, ..
    } = &mut far
    {
        *measurement_input = 2;
    }
    r.traces.push(trace(
        6,
        "Run 2 · MM1 right",
        TraceOwner::Meas { meas: MeasId(2) },
        far,
    ));
    let none = BTreeSet::new();
    let t = rows(&r, &none, None, None);
    let header = t
        .iter()
        .find(|x| x.name == "SWEEP  Genelec 1 m")
        .expect("sweep header");
    assert_eq!(header.details[0], "2 runs");
    assert_eq!(
        sweep_stored("Run 2 of Genelec 1 m", 1, 1),
        "Run 2 of Genelec 1 m stored"
    );
    assert_eq!(
        sweep_stored("Run 2 of Genelec 1 m", 1, 2),
        "Run 2 of Genelec 1 m stored (2 traces, one per mic)"
    );
    assert_eq!(
        sweep_stored("Run 1 of Rack L", 4, 4),
        "Run 1 of Rack L stored (4 levels)"
    );
    assert_eq!(
        sweep_stored("Run 1 of Rack L", 4, 8),
        "Run 1 of Rack L stored (4 levels, 8 traces)"
    );
    assert_eq!(
        sweep_incomplete("Run 1 of Rack L", 2, 4, "the stimulus was stopped"),
        "Run 1 of Rack L incomplete, 2 of 4 levels stored: the stimulus was stopped"
    );
}

/// C's list names each measurement with what it brings, the lead first and so marked.
#[test]
fn the_tick_list_reads_as_the_tree_with_the_lead_first() {
    let rows = [
        TickRow {
            name: "TF 1".into(),
            brings: brings_words(true, 3),
            on: true,
            lead: true,
        },
        TickRow {
            name: "TF 2".into(),
            brings: brings_words(true, 1),
            on: false,
            lead: false,
        },
        TickRow {
            name: "Sweep 1".into(),
            brings: brings_words(false, 2),
            on: true,
            lead: false,
        },
    ];
    let l = tick_list("pane 1", &rows);
    assert_eq!(l.title, "Draw in pane 1");
    let labels: Vec<&str> = l.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "\u{2713} TF 1 \u{b7} live + 3 traces \u{b7} lead",
            "  TF 2 \u{b7} live + 1 trace",
            "\u{2713} Sweep 1 \u{b7} 2 traces",
        ]
    );
    assert_eq!(
        l.hint,
        "\u{2191}/\u{2193} \u{b7} wheel \u{b7} Enter ticks \u{b7} Esc closes"
    );
    assert_eq!(
        tick_toast("TF 2", true, true),
        "TF 2 drawn in this pane (cmp)"
    );
    assert_eq!(
        tick_toast("TF 2", false, true),
        "TF 2: no longer drawn in this pane"
    );
}

/// The rows that are edited as a measurement and the ones with the edit button, and what
/// they say.
#[test]
fn measurement_rows_are_edited_and_say_how() {
    let m = MeasId(1);
    for (key, edits, button) in [
        (TreeKey::Meas(m), Some(m), true),
        (TreeKey::Math(m), Some(m), true),
        (TreeKey::Live(m), Some(m), false),
        (TreeKey::Trace(TraceId(1)), None, false),
        (TreeKey::Imported, None, false),
        (TreeKey::Rig, None, false),
        (TreeKey::Session, None, false),
        (TreeKey::RigName(RigId(0)), None, false),
    ] {
        assert_eq!(
            (key.edits(), key.has_edit_button()),
            (edits, button),
            "{key:?}"
        );
    }
    assert_eq!(edit_tip(Some("F2")), "Edit measurement… (F2)");
    assert_eq!(edit_tip(None), "Edit measurement…");
    assert_eq!(edit_hint(Some("F2")), "F2 edits");
    assert_eq!(edit_hint(None), "the pencil edits");
}

/// Each group lists what asking every trace and every math trace for its group gives, in
/// the same order: over measurements and traces out of order, owners that are gone and
/// owners that are math traces.
#[test]
fn the_groups_members_are_those_each_trace_and_math_names() {
    let owner = |k: u32| match k % 9 {
        0 => TraceOwner::Imported,
        k => TraceOwner::Meas {
            meas: MeasId(k * 3),
        },
    };
    // Ids 1 to 20, 9 and every fourth of them math. The owners are 3, 6 … 24: 21 and 24 are
    // gone, 9 and 12 are math.
    let meas: Vec<Measurement> = (0..20u32)
        .map(|i| i * 7 % 20 + 1)
        .map(|id| {
            let kind = if id % 4 == 0 || id == 9 {
                MeasKind::Math {
                    config: MathConfig::of(
                        owner(id * 5),
                        MathDomain::Transfer,
                        MathExpr::Average {
                            of: vec![Operand::Meas { meas: MeasId(1) }],
                            method: AverageMethod::Power,
                        },
                    ),
                }
            } else {
                tf(id, "x").config.kind
            };
            with_kind(id, "x", kind, true)
        })
        .collect();
    let traces: Vec<TraceMeta> = (0..101u32)
        .map(|i| i * 37 % 101)
        .map(|id| {
            let mut t = trace(id, "t", owner(id * 11), captured());
            t.edit.order = id * 13 % 17;
            t.edit.slot = (id % 10 == 0).then_some((id / 10) as u8);
            t
        })
        .collect();
    let ms: Vec<&Measurement> = meas.iter().collect();
    let ts: Vec<&TraceMeta> = traces.iter().collect();
    let members = Members::of(&ms, &ts);
    let mut all = Vec::new();
    for g in group_order(&ms) {
        let mut want: Vec<&TraceMeta> = ts
            .iter()
            .copied()
            .filter(|t| group_of(t, &ms) == g)
            .collect();
        want.sort_by_key(|t| trace_list::sort_key(t));
        assert_eq!(members.traces(g), want, "{g:?}");
        all.extend(want);
        let mut want: Vec<MeasId> = ms
            .iter()
            .filter(|m| math_group(m, &ms) == Some(g))
            .map(|m| m.id)
            .collect();
        want.sort();
        assert_eq!(members.maths(g), want, "{g:?}");
    }
    assert_eq!(trace_order(&ms, &ts), all);
    assert!(
        all.len() < ts.len(),
        "a trace under a math trace is not listed"
    );
}

/// A stopped measurement's curve is not called live, in its name or its state; a math trace
/// says which of its operands are missing, in its banner's words.
#[test]
fn rows_that_are_not_current_say_so() {
    use crate::math::MathStatus;
    let mut r = rig();
    r.meas[0].running = false;
    let tree = |r: &Rig, change: &dyn Fn(&mut MeasItem<'_>)| {
        let mut meas: Vec<MeasItem<'_>> = r.meas.iter().map(item).collect();
        meas.iter_mut().for_each(change);
        tree_rows(&TreeInput {
            meas,
            traces: vec![],
            collapsed: &BTreeSet::new(),
            selected: None,
            selected_trace: None,
            keys_on_trace: false,
            live_selected: false,
            sweep: None,
            compared: Vec::new(),
            rig: None,
        })
    };
    let t = tree(&r, &|i| i.hidden = true);
    assert_eq!(t[0].details[0], "stopped · hidden");
    assert_eq!(
        (t[1].name.as_str(), t[1].details[0].as_str()),
        ("Main L", "stopped · hidden")
    );
    assert_eq!(t[1].describe, "curve · stopped · hidden");

    let math = |included, method| {
        let t = tree(&r, &|i| {
            i.math = Some(MathStatus {
                expression: "average of 4".into(),
                method,
                included,
                operands: 4,
                left_out: (included < 4)
                    .then(|| "Seat 3: stopped".into())
                    .into_iter()
                    .collect(),
                notes: vec![],
                arrival: None,
                align: None,
                unsettled: 0,
            });
        });
        let m = t.iter().find(|x| x.key == TreeKey::Math(MeasId(4)));
        m.expect("row").details[0].clone()
    };
    let power = Some(ac2_proto::model::AverageMethod::Power);
    assert_eq!(math(4, power), "math (live)");
    assert_eq!(math(3, power), "math (live) · average · 3 of 4 positions");
    assert_eq!(math(1, power), "math · no average · 1 of 4 positions");
    assert_eq!(math(3, None), "math · no result · 3 of 4 operands");
}
