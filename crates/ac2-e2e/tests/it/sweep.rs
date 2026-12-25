//! Sweep measurements from the app: runs, room parameters, choosing sweeps, the measurement tree.

use super::harness::{
    Driver, R, arm_new_sweep, connected, measure_from_empty, measuring, sweep_count,
    sweep_from_the_dialog,
};
use ac2_proto::model::MeasKind;
use ac2_proto::samples::OneGen;
use ac2_proto::topic::Topic;
use ac2_scene::theme::Theme;
use ac2_ui::forms::FormKind;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{AppState, Msg, Overlay, StimPhase};
use std::time::{Duration, Instant};

/// From an empty daemon to a stored sweep using only the app, on the simulated rig whose
/// "speaker" distorts (H2 −40 dB, H3 −50 dB at −20 dBFS): the stream from the dialog,
/// Shift+S, a typed level, Enter arms, Enter plays, the result opens the distortion pane
/// with the rig's harmonics, and the stimulus is off again: nothing re-arms after a sweep.
#[test]
fn empty_simulated_rig_sweeps_from_the_app() -> R {
    use ac2_scene::distortion::{Reading, reading_at};
    use ac2_ui::forms::FieldId;
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = measuring()?;

    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        assert_eq!(f.channel(FieldId::Reference), Some(0));
        assert_eq!(f.channel(FieldId::Measurement), Some(1));
        // A short sweep over the band the rig's harmonics stay below Nyquist in.
        f.set_text(FieldId::Level, "-20");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "5 kHz");
        f.focus = f
            .fields
            .iter()
            .position(|x| x.id == FieldId::Duration)
            .ok_or("duration")?;
        f.cycle(-1);
        assert_eq!(f.fields[f.focus].display(), "1 s (quick look)");
    }
    d.key("Enter");
    arm_new_sweep(&mut d, sweeps_before)?;
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
            && s.daemon().is_some_and(|x| {
                x.generator.armed()
                    && x.generator
                        .one()
                        .is_some_and(|g| matches!(g.kind, ac2_proto::model::GenKind::Run { .. }))
            })
    })?;
    d.key("Enter");
    d.until("the sweep stored and shown", |s| {
        s.rig.sweep.run.is_none()
            && s.layout.focus_kind() == PaneKind::Distortion
            && s.kind_sweep().is_some()
    })?;
    let (data, grid) = d.st.kind_sweep().ok_or("no sweep")?;
    let freqs = grid.centres();
    let s = data.sweep.as_ref().ok_or("no sweep data")?;
    let m = s.info.floor_margin.0;
    for (order, want) in [(2u8, -40.0), (3, -50.0)] {
        let h = s
            .harmonics
            .iter()
            .find(|h| h.order == order)
            .ok_or("order")?;
        match reading_at(&h.curve, &freqs, 1000.0, m) {
            Reading::Level(v) => assert!((v - want).abs() < 1.0, "H{order} at 1 kHz: {v}"),
            other => return Err(format!("H{order} at 1 kHz: {other:?}").into()),
        }
    }
    // The cursor at 1 kHz (a click in the pane) reads every order there, in dB and in %;
    // the IR view (G) keeps its own time cursor.
    d.send(Msg::CursorAt(Some(1000.0)));
    let rows = |d: &Driver| -> R<Vec<(String, String)>> {
        let now = ac2_ui::scenes::Now {
            instant: Instant::now(),
            wall: ac2_proto::units::WallNs(0),
        };
        let size = ac2_scene::primitives::Viewport::new(1100.0, 600.0);
        match ac2_ui::scenes::sweep(
            &d.st,
            crate::common::pane(&d.st, ac2_ui::state::PaneKind::Distortion),
            &Theme::dark(),
            size,
            now,
        ) {
            ac2_ui::scenes::SweepPane::Distortion(s) => {
                Ok(s.cursor.ok_or("no distortion cursor")?.rows)
            }
            _ => Err("not the distortion view".into()),
        }
    };
    let value = |rows: &[(String, String)], n: &str| {
        rows.iter()
            .find(|r| r.0 == n)
            .map(|r| r.1.clone())
            .unwrap_or_default()
    };
    let db = rows(&d)?;
    let h2: f64 = value(&db, "H2")
        .trim_end_matches(" dB")
        .replace('\u{2212}', "-")
        .parse()?;
    assert!((h2 + 40.0).abs() < 1.0, "{db:?}");
    assert!(value(&db, "THD").ends_with(" dB"), "{db:?}");
    // The reference input's own orders read beside the measurement's, as `ac2 ir` names
    // them; E hides them in the pane (and their readouts), E again shows them.
    assert!(!value(&db, "reference H2").is_empty(), "{db:?}");
    d.key("E");
    let hidden = rows(&d)?;
    assert!(
        !hidden.iter().any(|r| r.0.starts_with("reference")),
        "{hidden:?}"
    );
    d.key("E");
    assert_eq!(rows(&d)?, db);
    // The pane's dB | % toggle.
    let pane = d.st.layout.focus;
    d.send(Msg::DistortionUnit {
        pane,
        unit: ac2_scene::view::DistortionUnit::Percent,
    });
    let pc = rows(&d)?;
    let h2: f64 = value(&pc, "H2").trim_end_matches(" %").parse()?;
    assert!((h2 - 1.0).abs() < 0.15, "{pc:?}");
    d.send(Msg::DistortionUnit {
        pane,
        unit: ac2_scene::view::DistortionUnit::Db,
    });
    d.key("G");
    assert_eq!(
        d.st.ir_target(),
        Some(ac2_scene::view::IrPane::Sweep),
        "the sweep's IR view"
    );
    d.send(Msg::Command(CommandId::ToggleCursor));
    assert!(d.st.modes().ir.cursor_ms.is_some());
    assert_eq!(
        d.st.view.cursor_hz,
        Some(1000.0),
        "the frequency cursor stays"
    );
    // Shift+G: back to the response.
    d.key("Shift+G");
    // The lease stays: it says only that this app is alive.
    d.until("the stimulus off", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })?;
    assert!(!d.st.stimulus_live(), "STIM OFF");
    assert!(d.st.rig.armed_run.is_none());
    Ok(())
}

/// Room parameters from the app: from an empty daemon on the simulated rig, the stream
/// dialog takes the rig's hall mic (in 3) as a second mic, a sweep plays to it with 2 s of
/// silence after it, and the sweep's impulse response (Shift+I) carries the octave table
/// with the hall's reverberation time (0.8 s), every string from `ac2_scene::room`.
#[test]
fn slow_room_parameters_of_a_sweep_from_the_app() -> R {
    use ac2_ui::forms::FieldId;
    use ac2_ui::state::PaneKind;
    use ac2_ui::stream_dialog::Row;
    let (_daemon, mut d) = connected()?;
    d.synced()?;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the meters of the device", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
            && s.input_meters().len() == 4
    })?;
    d.send(Msg::Stream(ac2_ui::state::StreamMsg::Focus(Row::Input(2))));
    d.key("M");
    d.key("Enter");
    d.until("the stream", |s| s.open_stream().is_some())?;
    let open = d.st.open_stream().cloned().ok_or("stream")?;
    assert_eq!(
        open.config.input_channels,
        vec![0, 1, 2, crate::harness::OUT_1]
    );
    assert_eq!(d.st.overlay, Overlay::None);

    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        assert!(f.set_channel(FieldId::Measurement, 2), "the hall mic");
        f.set_text(FieldId::Level, "-20");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "10 kHz");
        let at = |f: &ac2_ui::forms::Form, id| f.fields.iter().position(|x| x.id == id);
        f.focus = at(f, FieldId::Duration).ok_or("duration")?;
        f.cycle(-1);
        f.focus = at(f, FieldId::Tail).ok_or("tail")?;
        assert_eq!(f.fields[f.focus].display(), "1 s (small rooms)");
        f.cycle(1);
        assert_eq!(f.fields[f.focus].display(), "2 s");
    }
    d.key("Enter");
    arm_new_sweep(&mut d, sweeps_before)?;
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed && s.daemon().is_some_and(|x| x.generator.armed())
    })?;
    d.key("Enter");
    d.until("the sweep stored and shown", |s| {
        s.rig.sweep.run.is_none()
            && s.layout.focus_kind() == PaneKind::Distortion
            && s.kind_sweep().is_some()
    })?;
    d.key("Shift+I");
    assert_eq!(
        d.st.kind_modes(ac2_ui::state::PaneKind::Distortion).sweep,
        ac2_scene::view::SweepMode::Ir(ac2_scene::view::IrMode::Linear)
    );
    let theme = Theme::dark();
    let size = ac2_scene::primitives::Viewport::new(1100.0, 600.0);
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let ac2_ui::scenes::SweepPane::Ir(ir) = ac2_ui::scenes::sweep(
        &d.st,
        crate::common::pane(&d.st, ac2_ui::state::PaneKind::Distortion),
        &theme,
        size,
        now,
    ) else {
        return Err("the sweep pane does not show the impulse response".into());
    };
    let t = ir.room.as_ref().ok_or("no room table")?;
    assert!(
        t.caption
            .starts_with("Room (ISO 3382-1) · octave bands · decay to "),
        "{}",
        t.caption
    );
    assert_eq!(t.bands, ["250", "500", "1000", "2000", "4000", "All"]);
    let row = |p| t.rows.iter().find(|r| r.param == p).ok_or("row");
    for p in [ac2_scene::room::Param::T20, ac2_scene::room::Param::T30] {
        for c in &row(p)?.cells {
            let v: f64 = c.text.trim_end_matches('*').parse()?;
            assert!((v / 0.8 - 1.0).abs() < 0.1, "{} {}: {v}", p.name(), c.text);
        }
    }
    // The table is drawn: its strings are in the scene.
    let labels: Vec<&str> = ir
        .scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|x| x.text.as_str()))
        .collect();
    assert!(labels.contains(&"T30 (s)") && labels.contains(&t.caption.as_str()));

    // G past the log and ETC displays: the room parameters alone, the whole pane, every
    // band at a larger size.
    for _ in 0..3 {
        d.key("G");
    }
    assert_eq!(
        d.st.kind_modes(ac2_ui::state::PaneKind::Distortion).sweep,
        ac2_scene::view::SweepMode::Room
    );
    let ac2_ui::scenes::SweepPane::Room(room) = ac2_ui::scenes::sweep(
        &d.st,
        crate::common::pane(&d.st, ac2_ui::state::PaneKind::Distortion),
        &theme,
        size,
        now,
    ) else {
        return Err("the sweep pane does not show the room parameters".into());
    };
    let rt = room.table.as_ref().ok_or("no room table")?;
    assert_eq!(rt.bands, t.bands);
    assert_eq!(rt.rows, t.rows);
    assert!(room.font_size > theme.font_size, "{}", room.font_size);
    let labels: Vec<&str> = room
        .scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|x| x.text.as_str()))
        .collect();
    assert!(labels.contains(&"T30 (s)") && labels.contains(&"250"));
    assert!(!labels.iter().any(|x| x.contains("hidden")), "{labels:?}");
    Ok(())
}

/// From an empty daemon, using only the app: the stream's inputs metered by name and role
/// in the sidebar, then a set of two sweeps followed on the progress strip, sweep 1 of 2
/// then 2 of 2, stopped from it: the output stops, the generator is disarmed and the run
/// is discarded.
#[test]
fn input_meters_and_a_stopped_sweep_set_from_the_app() -> R {
    use ac2_proto::model::{SweepFailure, SweepStatus};
    use ac2_scene::meter::{InputUse, MeterState};
    use ac2_ui::forms::FieldId;
    let (_daemon, mut d) = measuring()?;

    // Every captured input, named with its role, metering the rig's signal.
    d.until("the input meters with names", |s| {
        let rows = s.stream_inputs();
        rows.len() == 3
            && s.rig.devices.is_some()
            && rows.iter().all(|r| r.reading.state != MeterState::NoData)
    })?;
    let rows = d.st.stream_inputs();
    assert!(
        rows[0].label.contains("reference") && rows[0].label.contains("(in 1)"),
        "{}",
        rows[0].label
    );
    assert!(
        rows[1].label.starts_with("Room mic · mic"),
        "{}",
        rows[1].label
    );
    // The selected transfer measurement's inputs are the marked ones.
    assert_eq!(rows[0].used, Some(InputUse::Reference));
    assert_eq!(rows[1].used, Some(InputUse::Measurement));
    assert_eq!(d.st.operation(), None);

    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        f.set_text(FieldId::Level, "-20");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "5 kHz");
        for (id, step, want) in [
            (FieldId::Duration, -1, "1 s (quick look)"),
            (FieldId::Repeats, 1, "2"),
        ] {
            f.focus = f.fields.iter().position(|x| x.id == id).ok_or("field")?;
            f.cycle(step);
            assert_eq!(f.fields[f.focus].display(), want);
        }
    }
    d.key("Enter");
    arm_new_sweep(&mut d, sweeps_before)?;
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed && s.daemon().is_some_and(|x| x.generator.armed())
    })?;
    d.key("Enter");
    let step = |s: &AppState| s.operation().map(|p| p.step);
    d.until("sweep 1 of 2", |s| {
        step(s).as_deref() == Some("sweep 1 of 2")
    })?;
    let p = d.st.operation().ok_or("progress")?;
    assert_eq!(p.title, "sweep \"Run 1\"");
    assert!(
        p.remaining
            .is_some_and(|r| r.ends_with("left") || r == "finishing")
    );
    // The meters keep running during the sweep.
    let seq = |s: &AppState| {
        s.rig
            .data
            .as_ref()
            .and_then(|x| x.latest.get(&Topic::StreamLevels))
            .map_or(0, |f| f.frame.stamp.seq)
    };
    let before = seq(&d.st);
    d.until("meter frames during the sweep", |s| seq(s) > before)?;
    d.until("sweep 2 of 2", |s| {
        step(s).as_deref() == Some("sweep 2 of 2")
    })?;

    // The strip's Stop button (the same command as Esc).
    d.send(Msg::Command(CommandId::StimulusStop));
    // The app ends its sweep mode once it has seen the stop, which can be a step after the
    // daemon's state says so: wait for both.
    d.until("stopped and disarmed, the run discarded", |s| {
        s.rig.armed_run.is_none()
            && s.operation().is_none()
            && s.daemon().is_some_and(|x| {
                !x.generator.firing()
                    && !x.generator.armed()
                    && x.sweep.as_ref().is_some_and(|r| {
                        matches!(
                            r.status,
                            SweepStatus::Failed {
                                reason: SweepFailure::Stopped,
                                ..
                            }
                        )
                    })
            })
    })?;
    assert_eq!(d.st.operation(), None);
    assert!(d.st.rig.armed_run.is_none());
    Ok(())
}

/// The selected sweep measurement run again (Space, Enter): its second run, selected.
fn run_again(d: &mut Driver) -> R<ac2_proto::units::TraceId> {
    let before = d.st.sweep_traces().len();
    d.key("Space");
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
    })?;
    d.key("Enter");
    d.until("the run stored, the stimulus off", |s| {
        s.rig.sweep.run.is_none()
            && s.sweep_traces().len() == before + 1
            && s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })?;
    d.st.rig
        .selected_trace
        .ok_or_else(|| "the new run is not selected".into())
}

/// From an empty daemon, two sweeps, then the transfer pane chooses between them: V selects
/// each in turn and the sweep pane follows; A hides one, V skips it; N on the sweep pane
/// selects for the transfer pane too.
#[test]
fn slow_two_sweeps_chosen_between_in_the_transfer_pane() -> R {
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = connected()?;
    // The dialog's sweep opens on a screen of its own, its one pane focused; the transfer
    // measurement's grid stays its own, with a sweep pane at Alt+5.
    d.st.set_prefs(crate::common::grid_with_sweep_ui_prefs());
    measure_from_empty(&mut d)?;
    let tf_meas = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let first = sweep_from_the_dialog(&mut d)?;
    assert_eq!(
        crate::common::visible(&d.st),
        [PaneKind::Distortion],
        "the sweep's own screen"
    );
    let second = run_again(&mut d)?;
    assert_ne!(first, second);
    let shown = |s: &AppState| s.kind_sweep().map(|(t, _)| t.meta.id);
    let name = |s: &AppState, id| {
        s.trace_list()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.edit.name.clone())
            .unwrap_or_default()
    };
    assert_eq!(shown(&d.st), Some(second));
    let (n1, n2) = (name(&d.st, first), name(&d.st, second));
    assert_ne!(n1, n2);

    // Both in the list, by name, as sweeps; the newest selected.
    let rows = d.st.trace_rows();
    let listed: Vec<(&str, &str, bool, bool)> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.kind, r.shown, r.selected))
        .collect();
    assert_eq!(
        listed,
        [
            (n1.as_str(), "sweep run", true, false),
            (n2.as_str(), "sweep run", true, true)
        ]
    );

    // Live again on the transfer measurement's grid (its row brings it back), the sweep
    // dropped on its sweep pane and on the transfer pane, which is focused (V only
    // selects): V selects the first sweep, then the second; the sweep pane shows whichever
    // is selected.
    let sweep_meas =
        d.st.trace_meta(first)
            .ok()
            .and_then(|t| t.edit.owner.meas())
            .ok_or("the run's sweep")?;
    d.key("End");
    d.send(Msg::SelectMeas(tf_meas));
    let sweep_pane = crate::common::pane(&d.st, PaneKind::Distortion);
    d.drop_meas(sweep_pane, sweep_meas);
    d.key("Alt+1");
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Transfer);
    assert_eq!(d.st.rig.selected_trace, None);
    let tf = crate::common::pane(&d.st, PaneKind::Transfer);
    d.drop_meas(tf, sweep_meas);
    assert_eq!(d.st.rig.selected_trace, None);
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, Some(first));
    assert_eq!(shown(&d.st), Some(first));
    assert_eq!(
        d.st.pane_caption(crate::common::pane(&d.st, PaneKind::Transfer)),
        Some(format!("{n1}: smoothing off"))
    );
    let theme = Theme::dark();
    let size = ac2_scene::primitives::Viewport::new(1200.0, 500.0);
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    // The legend's first row names the run the sweep pane shows; its caption says how the
    // sweep was measured, never which one it is.
    let named = |s: &AppState| match ac2_ui::scenes::sweep(
        s,
        crate::common::pane(s, ac2_ui::state::PaneKind::Distortion),
        &theme,
        size,
        now,
    ) {
        ac2_ui::scenes::SweepPane::Distortion(x) => {
            x.legend.first().map(|e| e.name.clone()).unwrap_or_default()
        }
        ac2_ui::scenes::SweepPane::Ir(_) | ac2_ui::scenes::SweepPane::Room(_) => String::new(),
    };
    assert!(named(&d.st).starts_with(&n1), "{}", named(&d.st));
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, Some(second));
    assert_eq!(shown(&d.st), Some(second));
    assert!(named(&d.st).starts_with(&n2), "{}", named(&d.st));

    // A hides the selected sweep: the transfer pane stops drawing it, V skips it.
    d.key("A");
    d.until("the second sweep hidden", |s| {
        s.trace_rows()
            .iter()
            .any(|r| r.id == second && !r.shown && r.details[0].contains("hidden"))
            && s.rig
                .traces
                .get(&second)
                .is_some_and(|(t, _)| !t.meta.edit.visible)
    })?;
    let legend: Vec<String> = ac2_ui::scenes::transfer(
        &d.st,
        crate::common::pane(&d.st, ac2_ui::state::PaneKind::Transfer),
        &theme,
        size,
        now,
    )
    .legend
    .iter()
    .map(|e| e.name.clone())
    .collect();
    assert!(legend.contains(&n1), "{legend:?}");
    assert!(!legend.contains(&n2), "{legend:?}");
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, None, "past the last shown: live");
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, Some(first));
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, None);
    // Alt+V reaches it hidden; the sweep pane still shows what is selected.
    d.key("Alt+Shift+V");
    assert_eq!(d.st.rig.selected_trace, Some(second));
    assert_eq!(shown(&d.st), Some(second));

    // V on the sweep pane steps the sweep runs and selects them.
    let n =
        d.st.layout
            .panes()
            .iter()
            .position(|p| *p == sweep_pane)
            .ok_or("the sweep's pane")?;
    d.key(&format!("Alt+{}", n + 1));
    assert_eq!(d.st.layout.focus, sweep_pane);
    d.key("V");
    assert_eq!(d.st.rig.selected_trace, Some(first));
    assert_eq!(shown(&d.st), Some(first));
    d.key("Alt+1");
    assert_eq!(
        d.st.rig.selected_trace,
        Some(first),
        "kept on the way to the transfer pane"
    );

    // Shown again from the list's eye.
    d.send(Msg::ToggleShown(second));
    d.until("the second sweep shown again", |s| {
        s.trace_rows().iter().all(|r| r.shown)
    })?;
    Ok(())
}

/// The measurement tree from an empty daemon, keyboard only: a transfer measurement, two
/// captures filed under it, a math trace made on it; a sweep measurement that plays
/// nothing until Space and Enter, two runs under it; the transfer measurement deleted with
/// its traces kept, which then list under Imported.
#[test]
fn slow_the_measurement_tree_from_an_empty_daemon() -> R {
    use ac2_proto::model::{MathOp, Operand, TraceOwner};
    use ac2_scene::meas_list::TreeKey;
    use ac2_ui::forms::FieldId;
    let (_daemon, mut d) = measuring()?;
    let tf = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let under_tf = TraceOwner::Meas { meas: tf };

    // Two captures, filed under the measurement they came from.
    d.key("Ctrl+1");
    d.until("slot 1", |s| crate::common::slots(s)[0].is_some())?;
    d.key("Ctrl+2");
    d.until("slot 2", |s| crate::common::slots(s)[1].is_some())?;
    let (a, b) = (
        crate::common::slots(&d.st)[0]
            .map(|t| t.id)
            .ok_or("slot 1")?,
        crate::common::slots(&d.st)[1]
            .map(|t| t.id)
            .ok_or("slot 2")?,
    );
    for id in [a, b] {
        assert_eq!(d.st.trace_meta(id)?.edit.owner, under_tf);
    }

    // A math trace made with the measurement selected lives under it.
    d.send(Msg::SelectMeas(tf));
    d.key("Shift+M");
    d.send(Msg::Text("M".into()));
    d.until(
        "the math dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.math.is_some()),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        assert!(f.pick_operand(FieldId::OperandA, Operand::Trace { trace: a }));
        assert!(f.pick_operand(FieldId::OperandB, Operand::Trace { trace: b }));
    }
    d.key("Enter");
    let math = |s: &AppState| {
        s.measurements()
            .into_iter()
            .find(
                |m| matches!(&m.config.kind, MeasKind::Math { config } if config.owner == under_tf),
            )
            .map(|m| m.id)
    };
    d.until("the math trace under the measurement", |s| {
        math(s).is_some()
    })?;
    let math_id = math(&d.st).ok_or("math")?;
    if let Some(MeasKind::Math { config }) = d.st.meas(math_id).map(|m| &m.config.kind) {
        assert!(matches!(
            config.expr,
            ac2_proto::model::MathExpr::Binary {
                op: MathOp::Divide,
                ..
            }
        ));
    }
    let keys: Vec<TreeKey> = d.st.tree_rows().iter().map(|r| r.key).collect();
    assert_eq!(
        &keys[..5],
        &[
            TreeKey::Meas(tf),
            TreeKey::Live(tf),
            TreeKey::Trace(a),
            TreeKey::Trace(b),
            TreeKey::Math(math_id)
        ]
    );

    // A sweep measurement: made by the dialog, it waits; nothing plays.
    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        f.set_text(FieldId::Level, "-20");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "5 kHz");
        f.focus = f
            .fields
            .iter()
            .position(|x| x.id == FieldId::Duration)
            .ok_or("duration")?;
        f.cycle(-1);
    }
    d.key("Enter");
    d.until("the sweep measurement listed", |s| {
        sweep_count(s) > sweeps_before
            && s.sweep_meas().is_some_and(|m| Some(m.id) == s.rig.selected)
    })?;
    let sweep = d.st.sweep_meas().map(|m| m.id).ok_or("sweep measurement")?;
    std::thread::sleep(Duration::from_millis(300));
    d.pump();
    let st = d.st.daemon().ok_or("state")?;
    assert!(
        !st.generator.armed() && !st.generator.firing(),
        "nothing armed"
    );
    assert!(st.sweep.is_none(), "nothing played");
    // Space arms its run, Enter plays it; twice.
    for n in 1..=2 {
        d.key("Space");
        d.until("armed with the sweep", |s| {
            s.rig.stimulus.phase == StimPhase::Armed
        })?;
        d.key("Enter");
        d.until("the run stored, the stimulus off", |s| {
            runs_of(s, sweep).len() == n
                && s.rig.sweep.run.is_none()
                && s.rig.stimulus.phase == StimPhase::Idle
                && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
        })?;
    }
    assert_eq!(runs_of(&d.st, sweep), ["Run 1", "Run 2"]);

    // Delete the transfer measurement, keeping what it owns: under Imported now.
    d.send(Msg::SelectMeas(tf));
    d.key("Delete");
    let Overlay::Choose(c) = &d.st.overlay else {
        return Err(format!("{:?}", d.st.overlay).into());
    };
    assert_eq!(
        c.lines[0],
        "transfer function · stopped · it has 2 stored traces and 1 math trace."
    );
    assert_eq!(c.index, ac2_scene::meas_list::KEEP);
    d.key("Enter");
    d.until("the measurement gone, its traces under Imported", |s| {
        s.meas(tf).is_none()
            && [a, b].iter().all(|t| {
                s.trace_meta(*t)
                    .is_ok_and(|m| m.edit.owner == TraceOwner::Imported)
            })
            && matches!(s.meas(math_id).map(|m| &m.config.kind),
                Some(MeasKind::Math { config }) if config.owner == TraceOwner::Imported)
    })?;
    d.send(Msg::ToggleGroup(TraceOwner::Imported));
    let names: Vec<String> = d.st.tree_rows().iter().map(|r| r.name.clone()).collect();
    let at = names
        .iter()
        .position(|n| n == "Imported")
        .ok_or("Imported")?;
    assert_eq!(names.len(), at + 4, "{names:?}");
    Ok(())
}

/// The names of sweep measurement `meas`'s runs, oldest first.
fn runs_of(s: &AppState, meas: ac2_proto::units::MeasId) -> Vec<String> {
    let owner = ac2_proto::model::TraceOwner::Meas { meas };
    s.daemon().map_or(Vec::new(), |x| {
        x.traces
            .iter()
            .filter(|t| t.edit.owner == owner && t.kind == ac2_proto::model::TraceKind::Sweep)
            .map(|t| t.edit.name.clone())
            .collect()
    })
}

/// A new sweep from the dialog opens on a screen of its own, its one pane focused. The
/// transfer measurement's own panes are not rewritten by it, and its row brings them back.
#[test]
fn a_new_sweep_opens_its_own_pane() -> R {
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = connected()?;
    d.st.set_prefs(crate::common::grid_ui_prefs());
    measure_from_empty(&mut d)?;
    let tf = d.st.rig.selected.ok_or("the transfer measurement")?;
    // The transfer measurement given its own panes: the transfer pane grown a little.
    d.key("Alt+1");
    d.key("Alt+Right");
    let own = d.st.pane_layout();
    d.until("the transfer measurement's own panes", |s| {
        s.meas(tf).and_then(|m| m.layout.as_ref()) == Some(&own)
    })?;
    let kinds = crate::common::visible(&d.st);
    assert!(!kinds.contains(&PaneKind::Distortion), "{kinds:?}");

    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    d.key("Enter");
    d.until("the sweep measurement made and selected", |s| {
        sweep_count(s) > sweeps_before
            && s.sweep_meas().is_some_and(|m| Some(m.id) == s.rig.selected)
    })?;
    let sweep = d.st.rig.selected.ok_or("the sweep")?;
    // The sweep's own screen: one pane, the sweep's, focused.
    assert_eq!(crate::common::visible(&d.st), [PaneKind::Distortion]);
    assert_eq!(d.st.pane_meas(d.st.layout.focus).map(|m| m.id), Some(sweep));
    // The transfer measurement's own panes are as they were, on the daemon too, and its
    // row brings them back.
    d.synced()?;
    assert_eq!(d.st.meas(tf).and_then(|m| m.layout.as_ref()), Some(&own));
    d.send(Msg::SelectMeas(tf));
    assert_eq!(crate::common::visible(&d.st), kinds);
    assert_eq!(d.st.pane_layout(), own);
    Ok(())
}

/// A sweep armed with settings changed before its arm could go: they are its measurement's
/// first, so its generator is armed at the level shown, and the edit rev they were stored at
/// is said before the arm; refused, nothing is armed.
#[test]
fn a_sweeps_changed_settings_are_stored_before_it_arms_or_it_does_not() -> R {
    use crate::harness::arm_a_dialog_sweep;
    use ac2_proto::units::Dbfs;
    use ac2_ui::conn::{ConnEvent, Request, StimCall, StimEvent, StimRefusal};
    let (_daemon, mut d) = connected()?;
    measure_from_empty(&mut d)?;
    arm_a_dialog_sweep(&mut d)?;
    d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    d.key("Escape");
    d.until("disarmed", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })?;
    let m = d.st.sweep_meas().cloned().ok_or("a sweep")?;
    let mut config = m.config.clone();
    let MeasKind::Sweep { config: c } = &mut config.kind else {
        return Err("no sweep".into());
    };
    c.levels = vec![Dbfs(-33.0)];
    let arm = |d: &mut Driver| {
        d.conn.send(Request::StimArm {
            settings: d.st.rig.stimulus.settings(),
            meas: Some(m.id),
            store: Some(Box::new(ac2_proto::Command::MeasUpdate {
                meas: m.id,
                base: m.edit_rev,
                config: config.clone(),
            })),
        });
        let (t0, mut stored) = (std::time::Instant::now(), None);
        while t0.elapsed() < Duration::from_secs(10) {
            for e in d.conn.drain() {
                match e {
                    ConnEvent::Stimulus(StimEvent::SweepStored { meas, edit_rev }) => {
                        assert_eq!(meas, m.id);
                        stored = Some(edit_rev);
                    }
                    ConnEvent::StimFor { ev, .. } => return Ok((stored, ev)),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err("no answer to the arm")
    };
    let (stored, ev) = arm(&mut d)?;
    assert!(stored.is_some_and(|r| r > m.edit_rev), "{stored:?}");
    let StimEvent::Armed(g) = ev else {
        return Err(format!("{ev:?}").into());
    };
    let levels: Vec<Dbfs> = (g.generators.iter().filter(|g| g.armed))
        .filter_map(|g| match g.kind {
            ac2_proto::model::GenKind::Run { level } => Some(level),
            _ => None,
        })
        .collect();
    assert_eq!(levels, [Dbfs(-33.0)]);
    // The same again is made on settings no longer the measurement's.
    d.conn.send(Request::StimStop);
    let (stored, ev) = arm(&mut d)?;
    assert_eq!(stored, None);
    assert!(
        matches!(
            ev,
            StimEvent::Failed {
                call: StimCall::Arm,
                why: StimRefusal::MeasChanged,
                ..
            }
        ),
        "{ev:?}"
    );
    Ok(())
}
