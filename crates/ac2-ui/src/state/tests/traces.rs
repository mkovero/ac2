//! Reducer tests of panes, smoothing, stored traces and slots, math traces, the palette and the toasts.

use super::*;

/// A pane shows what is dropped on it, turning into the kind that draws it; a click in a
/// pane, a focus key or a measurement row without its own panes changes no pane, and the
/// selection stays on the row chosen.
#[test]
fn panes_show_what_is_dropped_and_leave_the_selection() {
    let mut t = T::new();
    t.conn(mirror(four()));
    t.fill = false;
    let picks = |t: &T| -> Vec<Option<u32>> {
        t.st.visible_panes()
            .into_iter()
            .map(|p| t.st.pane_meas(p).map(|m| m.id.0))
            .collect()
    };
    let selected = t.st.rig.selected;

    // A click in a pane focuses it and selects nothing.
    let sp = t.pane(PaneKind::Spectrum);
    t.st.apply(Msg::FocusPane(sp), &t.keys);
    assert_eq!(t.focus_kind(), PaneKind::Spectrum);
    assert_eq!(t.st.rig.selected, selected);
    // A drop shows the row there, the selection staying on its row.
    t.drop_meas(sp, MeasId(4));
    assert_eq!(t.st.rig.selected, selected);
    assert_eq!(t.st.pane_meas(sp).map(|m| m.id.0), Some(4));
    t.drop_meas(sp, MeasId(2));
    assert_eq!(t.st.pane_meas(sp).map(|m| m.id.0), Some(2));

    // The row of a measurement without its own panes that a pane shows selects and
    // changes no pane: it is on screen.
    let before = picks(&t);
    t.st.apply(Msg::FocusPane(t.pane(PaneKind::Transfer)), &t.keys);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    assert_eq!(t.st.rig.selected, Some(MeasId(1)));
    assert_eq!(picks(&t), before, "a row click changes no pane");
    // Focus by key selects nothing either.
    t.key("Alt+2");
    t.key("Alt+3");
    assert_eq!(t.st.rig.selected, Some(MeasId(1)));
    assert_eq!(picks(&t), before);

    // A measurement the pane cannot draw turns it into the kind that does, and back.
    t.drop_meas(sp, MeasId(3));
    assert_eq!(t.st.layout.kind(sp), PaneKind::Transfer);
    assert_eq!(t.st.pane_meas(sp).map(|m| m.id.0), Some(3));
    t.drop_meas(sp, MeasId(2));
    assert_eq!(t.st.layout.kind(sp), PaneKind::Spectrum);
    assert_eq!(t.st.pane_meas(sp).map(|m| m.id.0), Some(2));

    // A pane nothing was dropped on shows nothing and says how it gets something.
    let spl = t.pane(PaneKind::Spl);
    if let Some(v) = t.st.layout.view_mut(spl) {
        v.meas = None;
    }
    assert_eq!(t.st.pane_meas(spl).map(|m| m.id.0), None);
    assert_eq!(
        crate::scenes::spl_placeholder(&t.st, spl, &t.keys),
        ac2_scene::pane_edit::NOTHING_PICKED
    );

    // A deleted measurement leaves its pane with nothing: nothing stands in for it.
    let tf = t.pane(PaneKind::Transfer);
    t.drop_meas(tf, MeasId(3));
    let mut s = four();
    s.measurements.retain(|m| m.id != MeasId(3));
    t.conn(mirror(s));
    assert_eq!(t.st.pane_meas(tf).map(|m| m.id.0), None);
}

/// The smoothing a request sets, and on what.
fn smoothing_set(r: &[Request]) -> (String, Option<Smoothing>) {
    match r {
        [
            Request::Call {
                cmd: Command::MeasUpdate { meas, config, .. },
                ..
            },
        ] => match &config.kind {
            MeasKind::Transfer { config } => (format!("m{}", meas.0), config.smoothing),
            MeasKind::Spectrum { config } => (
                format!("m{}", meas.0),
                config.smoothing.map(|fraction| Smoothing {
                    fraction,
                    mode: SmoothingMode::Magnitude,
                }),
            ),
            other => panic!("{other:?}"),
        },
        [
            Request::Call {
                cmd: Command::TraceUpdate { trace, edit },
                ..
            },
        ] => (format!("t{}", trace.0), edit.smoothing),
        other => panic!("{other:?}"),
    }
}

#[test]
fn traces_are_selected_from_the_keyboard() {
    let mut t = T::new();
    // No shown trace: V says so.
    assert!(t.key_acked("V").is_empty());
    assert!(t.last_toast().contains("no shown stored traces"));
    let mut hidden = stored(11, Some(2), 2);
    hidden.edit.visible = false;
    let mut hidden_sweep = sweep_meta(14);
    hidden_sweep.edit.visible = false;
    t.conn(with_traces(vec![
        stored(12, Some(5), 2),
        hidden,
        stored(10, Some(1), 2),
        stored(13, None, 2),
        hidden_sweep,
    ]));
    // The list's order: slotted by slot, then the rest oldest first.
    let order: Vec<u32> = t.st.trace_list().iter().map(|x| x.id.0).collect();
    assert_eq!(order, [10, 11, 12, 13, 14]);
    // V steps through the shown traces in that order, slotted or not (hidden skipped), then
    // back to the live measurement; it sends nothing.
    assert!(t.key_acked("V").is_empty());
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
    assert!(t.last_toast().contains("slot 1 (t10) selected"));
    t.key_acked("V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(12)));
    t.key_acked("V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(13)));
    assert_eq!(t.last_toast(), "t13 selected");
    t.key_acked("V");
    assert_eq!(t.st.rig.selected_trace, None);
    assert!(t.last_toast().contains("live measurement"));
    // Shift+V goes the other way, from live to the last shown trace.
    t.key_acked("Shift+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(13)));
    // An imported trace is on no pane: selected, it leaves K with the pane's measurement.
    assert_eq!(smoothing_set(&t.key_acked("K")).0, "m1");
    t.key_acked("Shift+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(12)));
    // Alt+V reaches the hidden ones too.
    t.key_acked("Alt+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(13)));
    t.key_acked("Alt+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(14)));
    assert_eq!(t.last_toast(), "t14 (hidden) selected");
    t.key_acked("Alt+Shift+V");
    t.key_acked("Alt+Shift+V");
    t.key_acked("Alt+Shift+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(11)));
    // From a hidden trace, V and Shift+V go to the shown ones beside it.
    t.key_acked("V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(12)));
    t.st.apply(Msg::SelectTrace(TraceId(11)), &t.keys);
    t.key_acked("Shift+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
    // The palette entry deselects.
    t.st.apply(Msg::Command(CommandId::SelectLive), &t.keys);
    assert_eq!(t.st.rig.selected_trace, None);
    // Esc with a dialog open only closes it; with nothing open it only stops: End hands
    // the keys back to the live measurement.
    t.key_acked("V");
    t.key_acked("H");
    assert!(t.key_acked("Esc").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
    t.key_acked("Esc");
    assert_eq!(
        t.st.rig.selected_trace,
        Some(TraceId(10)),
        "Esc keeps the selection"
    );
    t.key_acked("End");
    assert_eq!(t.st.rig.selected_trace, None);
    assert_eq!(smoothing_set(&t.key_acked("K")).0, "m1");
    // Tab steps to the next row of the list, a hidden trace's too (a click selects it).
    t.key_acked("V");
    t.key_acked("Tab");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(11)));
}

#[test]
fn a_shows_and_hides_the_selected_trace_and_the_eye_any_trace() {
    let mut t = T::new();
    t.conn(with_traces(vec![
        stored(10, Some(1), 2),
        stored(13, None, 2),
    ]));
    // Nothing selected: A says how to select.
    t.conn(mirror(empty_state()));
    assert!(t.key("A").is_empty());
    assert_eq!(
        t.last_toast(),
        "select a measurement or a stored trace first (click it in the list, Tab, V)"
    );
    t.conn(with_traces(vec![
        stored(10, Some(1), 2),
        stored(13, None, 2),
    ]));
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    let (id, edit, what) = trace_update(&t.key("A"));
    assert_eq!(id, TraceId(13));
    assert!(!edit.visible);
    assert_eq!(edit.slot, None);
    assert_eq!(what, "t13 hidden");
    // The eye in the list toggles any trace, selected or not, and selects nothing.
    let (id, edit, what) = trace_update(&t.st.apply(Msg::ToggleShown(TraceId(10)), &t.keys));
    assert_eq!(id, TraceId(10));
    assert!(!edit.visible);
    assert_eq!(what, "slot 1 (t10) hidden");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(13)));
    // The list says what each one is and which is selected.
    let rows = t.st.trace_rows();
    assert_eq!(
        rows.iter()
            .map(|r| (r.name.as_str(), r.details[0].as_str(), r.selected))
            .collect::<Vec<_>>(),
        [
            ("t10", "capture · slot 1 · no data yet", false),
            ("t13", "capture · no data yet", true),
        ]
    );
}

#[test]
fn the_selected_trace_moves_to_a_slot() {
    let mut t = T::new();
    t.conn(with_traces(vec![
        stored(10, Some(1), 2),
        stored(13, None, 2),
    ]));
    t.st.apply(Msg::Command(CommandId::TraceSlot), &t.keys);
    assert_eq!(t.st.overlay, Overlay::None, "nothing selected");
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    t.st.apply(Msg::Command(CommandId::TraceSlot), &t.keys);
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceSlot(TraceId(13)) && p.text.is_empty()
    ));
    t.text("1");
    // The daemon takes slot 1 from its holder.
    let (id, edit, what) = trace_update(&t.key("Enter"));
    assert_eq!((id, edit.slot, edit.visible), (TraceId(13), Some(1), true));
    assert_eq!(what, "t13 in slot 1");
    let r = prompt_text(&mut t, CommandId::TraceSlot, "none");
    let (_, edit, what) = trace_update(&r);
    assert_eq!(edit.slot, None);
    assert_eq!(what, "t13: slot freed");
    let r = prompt_text(&mut t, CommandId::TraceSlot, "10");
    assert!(r.is_empty());
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.error.as_deref().is_some_and(|e| e.contains("1 … 9"))
    ));
    assert_eq!(parse_slot("slot 3"), Ok(Some(3)));
    assert_eq!(parse_slot(" "), Ok(None));
    assert!(parse_slot("0").is_err());
}

/// F2 (or the palette) renames the selected trace; a double click on a row in the list
/// selects it and asks for the name in one go.
#[test]
fn the_selected_trace_is_renamed() {
    let mut t = T::new();
    t.conn(with_traces(vec![
        stored(10, Some(1), 2),
        stored(13, None, 2),
    ]));
    t.st.apply(Msg::Command(CommandId::TraceRename), &t.keys);
    assert_eq!(t.st.overlay, Overlay::None, "nothing selected");
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    t.key("F2");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Form(f) if f.trace_edit() == Some(TraceId(13)) && f.text(crate::forms::FieldId::Name) == "t13"
    ));
    // Typing replaces the name it opened with.
    t.text("  1083 on axis ");
    let r = t.key("Enter");
    let (id, edit, what) = trace_update(&r);
    assert_eq!((id, edit.name.as_str()), (TraceId(13), "1083 on axis"));
    assert_eq!(what, "t13 renamed to 1083 on axis");
    // An empty name is refused in the dialog.
    t.key("F2");
    t.text("   ");
    let r = t.key("Enter");
    assert!(r.is_empty());
    assert!(matches!(
        &t.st.overlay,
        Overlay::Form(f) if f.error.as_deref() == Some("type a name")
    ));
    t.key("Escape");
    // Double click on another row: selected, and its name asked for.
    t.st.apply(Msg::RenameTrace(TraceId(10)), &t.keys);
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
    assert!(matches!(
        &t.st.overlay,
        Overlay::Form(f) if f.trace_edit() == Some(TraceId(10)) && f.text(crate::forms::FieldId::Name) == "t10"
    ));
}

#[test]
fn trace_keys_act_on_the_selected_trace() {
    let mut t = T::new();
    let mut locked = captured(12, None, 2);
    locked.edit.locked = true;
    let mut target = stored(15, None, 2);
    target.kind = TraceKind::Target;
    // Main L's target: the transfer pane draws it, so its title names it.
    target.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(1) };
    let mut spec = stored(16, None, 2);
    spec.kind = TraceKind::Spectrum {
        scale: LevelScale::Dbfs,
        level: ac2_proto::model::SpecLevel::Tone,
    };
    // A sweep run moved under Main L: the transfer pane draws it with the captures.
    let mut sweep = sweep_meta(14);
    sweep.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(1) };
    t.conn(with_traces(vec![
        captured(13, None, 2),
        locked,
        target,
        spec,
        sweep,
    ]));
    // An unslotted capture: U, J, , . and E change it, not the live measurement.
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    let (id, edit, what) = trace_update(&t.key("U"));
    assert_eq!((id, edit.polarity), (TraceId(13), Polarity::Inverted));
    assert_eq!(what, "t13: polarity inverted");
    t.type_key("J", "j");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceOffset(TraceId(13)) && p.text.is_empty()
    ));
    t.text("-3,5 dB");
    let (_, edit, what) = trace_update(&t.key("Enter"));
    assert_eq!(edit.offset, Db(-3.5));
    assert_eq!(what, "t13: offset −3.5 dB");
    let (_, edit, what) = trace_update(&t.key("."));
    assert!((edit.delay_nudge.0 - 0.000_1).abs() < 1e-15);
    assert_eq!(what, "t13: delay +0.1 ms → +0.10 ms from arrival");
    // The mirror is still at the arrival (no reply here): the step from there.
    let (_, edit, what) = trace_update(&t.key(","));
    assert!((edit.delay_nudge.0 + 0.000_1).abs() < 1e-15);
    assert_eq!(what, "t13: delay −0.1 ms → −0.10 ms from arrival");
    let r = t.key("E");
    t.answer(&r);
    assert_eq!(
        t.st.meas(MeasId(1)).expect("TF").phase_reference,
        Some(ac2_proto::model::CurveRef::Trace { trace: TraceId(13) })
    );
    assert_eq!(t.last_toast(), "Main L: phase reference t13");
    assert_eq!(
        t.st.meas(MeasId(1)).map(|m| m.polarity),
        Some(Polarity::Normal),
        "live untouched"
    );
    // A sweep result too.
    t.st.apply(Msg::SelectTrace(TraceId(14)), &t.keys);
    assert_eq!(trace_update(&t.key("U")).0, TraceId(14));
    // A locked trace says so and sends nothing.
    t.st.apply(Msg::SelectTrace(TraceId(12)), &t.keys);
    assert!(t.key("U").is_empty());
    assert!(t.last_toast().contains("t12 is locked"));
    // A target curve has an offset but no phase.
    t.st.apply(Msg::SelectTrace(TraceId(15)), &t.keys);
    assert!(t.key("U").is_empty());
    assert!(t.last_toast().contains("no phase"));
    assert!(t.key("E").is_empty());
    assert!(t.last_toast().contains("no phase"));
    t.type_key("J", "j");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceOffset(TraceId(15))
    ));
    t.key("Esc");
    // The caption names a selected target.
    t.st.apply(Msg::SelectTrace(TraceId(15)), &t.keys);
    t.st.apply(Msg::SelectTrace(TraceId(15)), &t.keys);
    assert_eq!(
        t.st.pane_caption(t.pane(PaneKind::Transfer)).as_deref(),
        Some("t15")
    );
    // A spectrum trace's row moves no pane: the focused transfer pane does not draw it, so
    // the keys act on the live measurement.
    t.st.apply(Msg::SelectTrace(TraceId(16)), &t.keys);
    assert_eq!(t.st.layout.focus_kind(), PaneKind::Transfer);
    let r = t.key("U");
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call {
                cmd: Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
                    meas: MeasId(1),
                    ..
                }),
                ..
            }]
        ),
        "{r:?}"
    );
}

/// One selection: a sweep selected in the transfer pane is what the sweep pane shows, and
/// N on the sweep pane selects the sweep it steps to.
#[test]
fn the_sweep_pane_follows_the_selection_and_selects() {
    let mut t = T::new();
    // The capture is Main L's: the tree (and V) list it before the sweep's runs.
    let mut capture = stored(10, Some(1), 2);
    capture.edit.owner = TraceOwner::Meas { meas: MeasId(1) };
    t.conn(with_sweeps(vec![capture, sweep_meta(14), sweep_meta(15)]));
    for id in [14, 15] {
        let (d, g) = sweep_data(id);
        t.conn(ConnEvent::Trace(d, g));
    }
    let shown = |t: &T| t.st.kind_sweep().map(|(d, _)| d.meta.id.0);
    // No sweep pane and no sweep measurement selected: no sweep to show.
    assert_eq!(shown(&t), None);
    // A sweep pane given the sweep measurement, no run chosen: the newest.
    t.go(PaneKind::Distortion);
    t.go(PaneKind::Transfer);
    assert_eq!(shown(&t), Some(15));
    // V in the transfer pane: slot 1, then the first sweep, which the sweep pane shows.
    t.key("V");
    assert_eq!(
        shown(&t),
        Some(15),
        "a capture selected: the sweep pane keeps its sweep"
    );
    t.key("V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(14)));
    assert_eq!(shown(&t), Some(14));
    // The transfer pane draws Main L's group, not Sweep 1's: its title does not name t14.
    assert_eq!(
        t.st.pane_caption(t.pane(PaneKind::Transfer)).as_deref(),
        Some("smoothing off")
    );
    // Back to live: the sweep pane keeps the sweep selected last.
    t.key("End");
    assert_eq!(t.st.rig.selected_trace, None);
    assert_eq!(shown(&t), Some(14));
    // V on the sweep pane steps the sweep runs and selects them for the transfer pane.
    t.go(PaneKind::Distortion);
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    t.key("V");
    assert_eq!(shown(&t), Some(15));
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(15)));
    assert_eq!(t.last_toast(), "t15 selected");
    t.key("Shift+V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(14)));
    // U is no key of the sweep pane. The transfer pane shows Main L and does not draw the
    // selected run: U there inverts what it shows, the live curve.
    assert!(t.key("U").is_empty());
    t.key("Alt+1");
    let r = t.key("U");
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call {
                cmd: Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
                    meas: MeasId(1),
                    polarity: Polarity::Inverted
                }),
                ..
            }]
        ),
        "{r:?}"
    );
    // Showing the sweep, the transfer pane draws its runs: U inverts the selected one.
    let pane = t.st.layout.focus;
    t.drop_meas(pane, MeasId(5));
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(14)));
    assert_eq!(trace_update(&t.key("U")).0, TraceId(14));
    // A click on a sweep in the list does the same.
    t.st.apply(Msg::SelectTrace(TraceId(15)), &t.keys);
    assert_eq!(shown(&t), Some(15));
}

#[test]
fn escape_stops_the_stimulus_and_keeps_the_selected_slot() {
    let mut t = T::new();
    t.conn(with_traces(vec![stored(10, Some(1), 2)]));
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("V");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
    let r = t.key("Esc");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(10)));
}

#[test]
fn resmoothed_trace_data_keeps_its_smoothing_until_refetched() {
    let mut t = T::new();
    let meta = stored(10, Some(3), 2);
    t.conn(with_traces(vec![meta.clone()]));
    let data = Arc::new(TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        dynamics: None,
        level_steps: None,
        meta: meta.clone(),
        mag_db: vec![0.0; 4],
        phase_deg: None,
        coherence: None,
        group_delay_s: None,
        sweep: None,
        ir: None,
    });
    let grid = Arc::new(GridDef::Log {
        ppo: 1,
        k_min: 0,
        k_max: 3,
    });
    t.conn(ConnEvent::Trace(data, grid.clone()));
    // The mirror says 1/6 now; the columns held were served unsmoothed, so the drawn
    // trace keeps saying so (other edits follow at once) until the new data arrives.
    let mut m2 = meta.clone();
    m2.edit.smoothing = smoothing(SmoothingFraction::Sixth, SmoothingMode::Magnitude);
    m2.edit.name = "renamed".into();
    t.conn(with_traces(vec![m2.clone()]));
    let held = &t.st.rig.traces[&TraceId(10)].0.meta;
    assert_eq!(held.edit.smoothing, None);
    assert_eq!(held.edit.name, "renamed");
    let fresh = Arc::new(TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        dynamics: None,
        level_steps: None,
        meta: m2.clone(),
        mag_db: vec![1.0; 4],
        phase_deg: None,
        coherence: None,
        group_delay_s: None,
        sweep: None,
        ir: None,
    });
    t.conn(ConnEvent::Trace(fresh, grid));
    assert_eq!(t.st.rig.traces[&TraceId(10)].0.meta, m2);
}

#[test]
fn mic_curve_goes_on_the_selected_trace_from_the_palette() {
    let mut t = T::new();
    let mut a = stored(10, Some(3), 2);
    a.mic = Some(MicState {
        name: "MM1 34804".into(),
        curve: None,
    });
    let mut s = daemon_state();
    s.traces = vec![a];
    s.mics = vec![mm1()];
    t.conn(mirror(s));
    // Nothing selected: refused with the way to select.
    t.st.apply(Msg::Command(CommandId::TraceMicCurve), &t.keys);
    assert!(!matches!(&t.st.overlay, Overlay::Prompt(_)));
    t.st.apply(Msg::SelectTrace(TraceId(10)), &t.keys);
    // Prefilled with the mic the trace was captured with.
    t.st.apply(Msg::Command(CommandId::TraceMicCurve), &t.keys);
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceMicCurve(TraceId(10))
            && p.text == "MM1 34804 "
    ));
    let call = |r: &[Request]| {
        r.iter().find_map(|r| match r {
            Request::Call {
                cmd:
                    Command::TraceMicCurve {
                        trace,
                        input: None,
                        curve,
                    },
                ..
            } => Some((*trace, curve.clone())),
            _ => None,
        })
    };
    // Two curves: the label is required, and the prompt says which there are.
    let r = t.key("Enter");
    assert!(call(&r).is_none());
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.error.as_deref().is_some_and(|e| e.contains("0°, 90°"))
    ));
    t.text("90°");
    let r = t.key("Enter");
    assert_eq!(
        call(&r),
        Some((
            TraceId(10),
            Some(MicCurveId {
                mic: "MM1 34804".into(),
                label: "90°".into()
            })
        ))
    );
    let r = prompt_text(&mut t, CommandId::TraceMicCurve, "MM1 34804 45°");
    assert!(call(&r).is_none());
    let r = prompt_text(&mut t, CommandId::TraceMicCurve, "none");
    assert_eq!(call(&r), Some((TraceId(10), None)));
    let r = prompt_text(&mut t, CommandId::TraceMicCurve, " ");
    assert!(call(&r).is_none());
    assert!(matches!(&t.st.overlay, Overlay::Prompt(p) if p.error.is_some()));
}

/// `6=…` or a crosstalk input's name puts the curve on that input of the sweep; the curve
/// alone is the driven input's.
#[test]
fn a_crosstalk_inputs_mic_curve_is_typed_after_its_input() {
    use crate::state::types::trace_mic_request;
    let mut data = ac2_proto::samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ac2_proto::ReplyBody::TraceData(d)) if d.sweep.is_some() => Some(d),
            _ => None,
        })
        .expect("asked");
    let x = &mut data.sweep.as_mut().expect("asked").crosstalk;
    x.truncate(1);
    (x[0].input, x[0].name) = (5, "pupu in 6".into());
    let mics = [mm1()];
    let ask = |data: Option<&_>, text: &str| match trace_mic_request(&mics, TraceId(8), data, text)
    {
        Ok(Request::Call {
            cmd: Command::TraceMicCurve { input, curve, .. },
            what,
        }) => Ok((input, curve.map(|c| c.label), what)),
        Ok(r) => panic!("{r:?}"),
        Err(e) => Err(e),
    };
    let (input, label, what) = ask(Some(&data), "6=MM1 34804 90°").expect("asked");
    assert_eq!((input, label.as_deref()), (Some(5), Some("90°")));
    assert!(what.contains("crosstalk input 6"), "{what}");
    let (input, label, _) = ask(Some(&data), "pupu in 6 = none").expect("asked");
    assert_eq!((input, label), (Some(5), None));
    let (input, ..) = ask(Some(&data), "MM1 34804 90°").expect("asked");
    assert_eq!(input, None);
    assert!(
        ask(Some(&data), "2=none")
            .expect_err("refused")
            .contains("pupu in 6")
    );
    assert!(
        ask(None, "6=none")
            .expect_err("refused")
            .contains("loading")
    );
}

mod smoothing;

mod math;

mod import;

mod toast;

mod target;

mod drop_math;
