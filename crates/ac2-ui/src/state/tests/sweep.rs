//! Reducer tests of sweeps: the dialog, the sweep panes and Space on each view.

use super::*;
use crate::conn::GenRef;
use ac2_proto::samples::OneGen;

/// The daemon's state with the sweep measurement, the lease this client's.
pub(super) fn sweep_state() -> State {
    let mut s = daemon_state();
    s.measurements.push(sweep_measurement());
    s.generator.set_owner(Some(ClientId("c1".into())));
    s
}

/// The dialog makes the sweep measurement (−50 dBFS, 3 s, out 1); the mirror lists it;
/// Space on the sweep pane arms its run.
pub(super) fn sweep_armed(t: &mut T) {
    // A sweep pane beside the grid, the transfer pane focused: the dialog goes there.
    if !t.shown(PaneKind::Distortion) {
        t.go(PaneKind::Distortion);
        t.key("Alt+1");
    }
    t.type_key("Shift+S", "S");
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no dialog");
    };
    f.set_text(crate::forms::FieldId::Level, "-50");
    assert!(f.set_channel(crate::forms::FieldId::Reference, 0));
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::CreateMeas { .. })),
        "{r:?}"
    );
    t.conn(creation(Box::new(sweep_measurement())));
    t.conn(mirror(sweep_state()));
    assert!(t.st.sweep_view());
    let r = t.key("Space");
    assert!(
        r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
}

/// The sweep from the palette's dialog to the distortion pane, keyboard only: the dialog
/// creates a sweep measurement and arms nothing, Space on the sweep pane arms its run,
/// Enter plays it, the stored result opens the pane.
#[test]
fn sweep_from_the_dialog_to_the_distortion_pane() {
    let mut t = T::new();
    assert!(!t.shown(PaneKind::Distortion), "hidden until a sweep");
    t.type_key("Shift+S", "S");
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("no dialog: {:?}", t.st.overlay);
    };
    assert_eq!(f.kind, FormKind::Sweep);
    // Inputs by name, the mic as the measurement, the speaker output. The stream declares
    // no loopback: the reference is not guessed.
    assert_eq!(f.channel(crate::forms::FieldId::Reference), None);
    assert_eq!(f.channel(crate::forms::FieldId::Measurement), Some(1));
    assert_eq!(f.channel(crate::forms::FieldId::Output), Some(0));
    assert_eq!(f.text(crate::forms::FieldId::Name), "Sweep 1");
    // No reference, no sweep: the dialog asks for it and stays.
    assert!(t.key("Enter").is_empty());
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("dialog closed");
    };
    assert!(
        f.error
            .as_deref()
            .is_some_and(|e| e.contains("choose the reference")),
        "{:?}",
        f.error
    );
    // The reference field has the focus: → picks the first input.
    t.key("Right");
    // No level, no sweep: the dialog says so and stays.
    assert!(t.key("Enter").is_empty());
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("dialog closed");
    };
    assert!(
        f.error.as_deref().is_some_and(|e| e.contains("level")),
        "{:?}",
        f.error
    );
    let at = f
        .fields
        .iter()
        .position(|x| x.id == crate::forms::FieldId::Level)
        .expect("level field");
    for _ in 0..at {
        t.key("Down");
    }
    t.text("-50");
    let r = t.key("Enter");
    let c = r
        .iter()
        .find_map(|x| match x {
            Request::CreateMeas { config } => Some(config.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no measurement made: {r:?}"));
    let MeasKind::Sweep { config: sc } = &c.kind else {
        panic!("{c:?}");
    };
    assert_eq!(c.name, "Sweep 1");
    assert_eq!(sc.levels, [Dbfs(-50.0)]);
    assert_eq!(sc.outputs, vec![0]);
    assert_eq!(
        (sc.reference_input, sc.measurement_inputs.clone()),
        (0, vec![1])
    );
    assert_eq!(sc.repeats, 1);
    assert!(
        !r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "creating it arms nothing: {r:?}"
    );
    assert_eq!(t.st.overlay, Overlay::None);
    // Its pane comes with it, once made: a screen of its own, the one sweep pane.
    assert_eq!(t.focus_kind(), PaneKind::Transfer);
    // Listed, it waits; Space on the sweep pane arms its run.
    assert_eq!(c.kind, sweep_measurement().config.kind);
    t.conn(creation(Box::new(sweep_measurement())));
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    assert_eq!(t.st.layout.panes().len(), 1);
    t.conn(mirror(sweep_state()));
    assert_eq!(t.st.sweep_meas().map(|m| m.id), Some(MeasId(5)));
    let r = t.key("Space");
    let settings = r
        .iter()
        .find_map(|x| match x {
            Request::StimArm { settings, meas, .. } => {
                assert_eq!(*meas, Some(MeasId(5)), "the sweep's own generator");
                Some(settings.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no arm: {r:?}"));
    assert_eq!(settings.level, Dbfs(-50.0));
    assert_eq!(settings.outputs, vec![0]);
    assert_eq!(t.st.overlay, Overlay::None);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let bar = t.st.stim_bar();
    assert_eq!(
        (bar.badge.as_str(), bar.hint.as_deref(), bar.fire),
        (
            "ARMED",
            Some("Space disarms"),
            Some(ac2_scene::stim_bar::FIRE)
        )
    );
    // What is armed is the sweep, not the noise.
    assert_eq!(bar.signal.text, "Sweep");
    assert_eq!(bar.source_short.as_deref(), Some("Sweep 1"));
    assert!(
        matches!(bar.second, Some((ac2_scene::stim_bar::Second::Sweep, _))),
        "{:?}",
        bar.second
    );

    // Enter plays it: `sweep.run` of the measurement under the held lease, its settings
    // as stored (nothing changed while armed).
    let r = t.key("Enter");
    match r.as_slice() {
        [
            Request::Sweep {
                meas,
                label,
                update,
                ..
            },
        ] => {
            assert_eq!(*meas, MeasId(5));
            assert_eq!(label, "Sweep 1");
            assert!(update.is_none());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);

    // Recorded: the daemon has disarmed; the stimulus is off while the analysis runs.
    let mut s = sweep_state();
    s.sweep = Some(sweep_run(SweepStatus::Analysing));
    let r = t.conn(mirror(s.clone()));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(!t.st.stimulus_live(), "STIM OFF while analysing");
    assert!(
        !r.iter().any(|x| matches!(x, Request::StimStop)),
        "a stop now would abort the analysis: {r:?}"
    );
    // Stored: the pane appears with it, focused. Nothing is armed again: the lease is given
    // back quietly and sweep mode ends; Shift+S sets up the next one.
    s.traces = vec![sweep_meta(7)];
    s.sweep = Some(sweep_run(SweepStatus::Done {
        traces: vec![TraceId(7)],
    }));
    let r = t.conn(mirror(s));
    assert!(
        matches!(r.as_slice(), [Request::StimStopGen(g)] if *g == GenRef::meas(MeasId(5))),
        "{r:?}"
    );
    assert!(t.shown(PaneKind::Distortion));
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    assert!(t.st.rig.sweep.plan.is_none());
    assert_eq!(t.st.rig.stimulus.signal, Signal::Pink);
    assert!(
        t.last_toast().contains("Space runs it again"),
        "{}",
        t.last_toast()
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(!t.st.stimulus_live(), "STIM OFF after the sweep");
    assert!(
        t.last_toast().contains("Run 1 of Sweep 1 stored"),
        "{}",
        t.last_toast()
    );
    // Enter does not play anything: nothing is armed.
    let r = t.key("Enter");
    assert!(
        !r.iter().any(|x| matches!(
            x,
            Request::Sweep { .. } | Request::StimSettings(_) | Request::StimFire(_)
        )),
        "{r:?}"
    );
    assert_eq!(t.st.rig.sweep.shown, Some(TraceId(7)));
    let (d, g) = sweep_data(7);
    t.conn(ConnEvent::Trace(d, g));
    assert_eq!(t.st.kind_sweep().map(|(d, _)| d.meta.id), Some(TraceId(7)));
    // The sweep is drawn like a transfer function in the transfer pane too.
    let unit = |t: &T| t.st.modes().distortion_unit;
    assert_eq!(unit(&t), DistortionUnit::Db);
    t.st.prefs_dirty = false;
    t.st.apply(Msg::Command(CommandId::DistortionUnit), &t.keys);
    assert_eq!(unit(&t), DistortionUnit::Percent);
    // Remembered for the next start.
    assert!(t.st.prefs_dirty);
    // The pane's dB | % toggle: a click on either sets that unit (again: stays).
    let pane = t.st.layout.focus;
    for u in [
        DistortionUnit::Db,
        DistortionUnit::Db,
        DistortionUnit::Percent,
    ] {
        let r = t.st.apply(Msg::DistortionUnit { pane, unit: u }, &t.keys);
        assert!(r.is_empty(), "display only: {r:?}");
        assert_eq!(unit(&t), u);
    }
    // G steps the views: the impulse response linear, log, ETC, the room parameters, back
    // to the response; Shift+G the same chain back; Shift+I goes to the IR and back.
    use ac2_scene::view::SweepMode;
    let sweep = |t: &T| t.st.kind_modes(PaneKind::Distortion).sweep;
    assert_eq!(sweep(&t), SweepMode::Response);
    for want in [
        SweepMode::Ir(IrMode::Linear),
        SweepMode::Ir(IrMode::Log),
        SweepMode::Ir(IrMode::Etc),
        SweepMode::Room,
        SweepMode::Response,
    ] {
        t.key("G");
        assert_eq!(sweep(&t), want);
    }
    for want in SweepMode::ALL.iter().rev() {
        t.key("Shift+G");
        assert_eq!(sweep(&t), *want);
    }
    t.key("Shift+G");
    assert_eq!(sweep(&t), SweepMode::Room);
    let prefs = t.st.layout_prefs().panes.expect("a layout");
    assert!(
        prefs
            .views
            .iter()
            .any(|v| v.kind == PaneKind::Distortion && v.modes.sweep == SweepMode::Room)
    );
    t.key("G");
    assert_eq!(sweep(&t), SweepMode::Response);
    t.key("Shift+I");
    assert_eq!(sweep(&t), SweepMode::Ir(IrMode::Linear));
    t.key("G");
    assert_eq!(sweep(&t), SweepMode::Ir(IrMode::Log));
    t.key("Shift+I");
    assert_eq!(sweep(&t), SweepMode::Response);
    // Measured through line inputs (an electrical path) the room parameters are not
    // offered: Shift+G from the response goes to the ETC, G from the ETC back.
    t.remirror(|s| {
        s.inputs = (0..16)
            .map(|channel| InputSetup {
                channel,
                kind: InputKind::Line,
                pair: None,
            })
            .collect();
    });
    t.key("Shift+G");
    assert_eq!(sweep(&t), SweepMode::Ir(IrMode::Etc));
    t.key("G");
    assert_eq!(sweep(&t), SweepMode::Response);
    // One measurement input left undeclared: it may be a mic, so the room parameters are
    // offered again.
    let first =
        t.st.daemon()
            .and_then(|s| {
                s.measurements.iter().find_map(|m| match &m.config.kind {
                    MeasKind::Sweep { config } => config.measurement_inputs.first().copied(),
                    _ => None,
                })
            })
            .expect("a sweep measurement input");
    t.remirror(|s| s.inputs.retain(|i| i.channel != first));
    t.key("Shift+G");
    assert_eq!(sweep(&t), SweepMode::Room);
    t.key("G");
    assert_eq!(sweep(&t), SweepMode::Response);

    // E hides the reference input's own harmonics in this pane, and shows them again; the
    // layout keeps the choice.
    let reference = |t: &T| t.st.kind_modes(PaneKind::Distortion).sweep_reference;
    let pane = t.st.layout.focus;
    assert!(reference(&t), "shown by default");
    assert!(t.st.view_for(pane).distortion.reference);
    let r = t.key("E");
    assert!(r.is_empty(), "display only: {r:?}");
    assert!(!reference(&t));
    assert!(!t.st.view_for(pane).distortion.reference);
    assert!(
        t.last_toast().ends_with(": reference harmonics hidden"),
        "{}",
        t.last_toast()
    );
    let prefs = t.st.layout_prefs().panes.expect("a layout");
    assert!(
        prefs
            .views
            .iter()
            .any(|v| v.kind == PaneKind::Distortion && !v.modes.sweep_reference)
    );
    t.key("E");
    assert!(reference(&t));
    assert!(t.last_toast().ends_with(": reference harmonics shown"));

    // P marks the response's peaks and dips, as on the transfer pane: tracking or off (a
    // stored run holds nothing), kept with the pane; the response view only.
    let peaks = |t: &T| t.st.kind_modes(PaneKind::Distortion).sweep_peaks;
    assert!(!peaks(&t), "off by default");
    t.key("P");
    assert!(peaks(&t) && t.st.view_for(pane).distortion.peaks);
    assert!(
        t.last_toast().ends_with(": peaks: tracking"),
        "{}",
        t.last_toast()
    );
    t.key("Shift+I");
    t.key("P");
    assert!(peaks(&t), "the IR view leaves it");
    t.key("Shift+I");
    t.key("P");
    assert!(!peaks(&t));
    assert!(t.last_toast().ends_with(": peaks off"));

    // The dialog turned the focused transfer pane into the sweep pane; its list turns it
    // back.
    t.show(PaneKind::Transfer);
    assert!(!t.shown(PaneKind::Distortion));
    assert_eq!(t.focus_kind(), PaneKind::Transfer);
}

/// A sweep submitted right after Esc, while that stop is still on its way, arms once the
/// stop has landed instead of being dropped with it.
#[test]
fn the_sweep_dialog_offers_fine_lf_harmonics() {
    use crate::forms::FieldId;
    let mut t = T::new();
    t.type_key("Shift+S", "S");
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("no dialog: {:?}", t.st.overlay);
    };
    let lf = f
        .fields
        .iter()
        .find(|x| x.id == FieldId::LfHarmonics)
        .expect("LF harmonics field");
    assert_eq!(lf.label, "LF harmonics");
    assert_eq!(
        lf.hint,
        "fine: finer low-frequency harmonics, higher floor there, longer silence after the sweep"
    );
    let crate::forms::Value::Choice { options, index } = &lf.value else {
        panic!("{:?}", lf.value);
    };
    assert_eq!(
        (options.as_slice(), *index),
        (&["standard".to_owned(), "fine".to_owned()][..], 0)
    );
    let pos = |f: &crate::forms::Form, id| f.fields.iter().position(|x| x.id == id).expect("field");
    // The reference has the focus: → picks the first input (the measurement rows follow:
    // an input taken as the reference is not offered as a further mic).
    t.key("Right");
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("no dialog: {:?}", t.st.overlay);
    };
    let (level, lf) = (pos(f, FieldId::Level), pos(f, FieldId::LfHarmonics));
    for _ in 0..level {
        t.key("Down");
    }
    t.text("-50");
    for _ in level..lf {
        t.key("Down");
    }
    t.key("Right");
    let r = t.key("Enter");
    let c = r
        .iter()
        .find_map(|x| match x {
            Request::CreateMeas { config } => Some(config.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no measurement made: {r:?}"));
    let MeasKind::Sweep { config: sc } = &c.kind else {
        panic!("{c:?}");
    };
    assert_eq!(sc.lf_harmonics, ac2_proto::model::LfHarmonics::Fine);
    // Editing it shows the setting it was made with.
    let m = Measurement {
        config: c.clone(),
        ..sweep_measurement()
    };
    let (inputs, outputs) = (t.st.stream_input_names(), t.st.stream_output_names());
    let e = crate::forms::Form::edit_sweep(&m, t.st.open_stream(), &inputs, &outputs)
        .expect("edit dialog");
    assert_eq!(
        e.fields
            .iter()
            .find(|x| x.id == FieldId::LfHarmonics)
            .map(|x| &x.value),
        Some(&crate::forms::Value::Choice {
            options: vec!["standard".into(), "fine".into()],
            index: 1
        })
    );
}

#[test]
fn space_on_the_sweep_view_during_a_stop_waits_for_it() {
    let mut t = T::new();
    t.pink_at(-30.0);
    let r = t.key("Space");
    assert!(matches!(r.as_slice(), [Request::StimArm { .. }]), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = t.key("Esc");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping);

    t.conn(mirror(sweep_state()));
    t.go(PaneKind::Distortion);
    // Nothing armed into the lease being released, nor queued behind its stop.
    assert!(t.key("Space").is_empty());
    assert!(t.st.rig.sweep.plan.is_none());
    assert!(
        t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)))
            .is_empty()
    );
    let r = t.key("Space");
    let settings = r
        .iter()
        .find_map(|x| match x {
            Request::StimArm {
                settings,
                meas: Some(_),
                ..
            } => Some(settings.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no arm once stopped: {r:?}"));
    assert_eq!(settings.level, Dbfs(-50.0));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let bar = t.st.stim_bar();
    assert_eq!(
        (bar.badge.as_str(), bar.hint.as_deref(), bar.fire),
        (
            "ARMED",
            Some("Space disarms"),
            Some(ac2_scene::stim_bar::FIRE)
        )
    );
    // What is armed is the sweep, not the noise.
    assert_eq!(bar.signal.text, "Sweep");
    assert_eq!(bar.source_short.as_deref(), Some("Sweep 1"));
    assert!(
        matches!(bar.second, Some((ac2_scene::stim_bar::Second::Sweep, _))),
        "{:?}",
        bar.second
    );
}

#[test]
fn a_failed_sweep_says_why_and_disarms() {
    let mut t = T::new();
    sweep_armed(&mut t);
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
    let mut s = sweep_state();
    s.sweep = Some(sweep_run(SweepStatus::Failed {
        reason: SweepFailure::NoReference,
        msg: "the reference input carries no sweep".into(),
        traces: Vec::new(),
    }));
    let r = t.conn(mirror(s));
    assert!(
        matches!(r.as_slice(), [Request::StimStopGen(g)] if *g == GenRef::meas(MeasId(5))),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert!(
        t.last_toast().contains("carries no sweep"),
        "{}",
        t.last_toast()
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(!t.st.stimulus_live());
    // The sweep measurement stays, waiting for the next Space.
    assert_eq!(t.st.sweep_meas().map(|m| m.id), Some(MeasId(5)));
}

/// The top bar's autosave indicator follows the daemon's `autosave` entity: nothing when the
/// daemon does not autosave, its age once saved, `saving…` while a change waits, the
/// failure as a warning.
#[test]
fn autosave_indicator_follows_the_daemon() {
    use ac2_scene::autosave::AutosaveTone;
    const S: u64 = 1_000_000_000;
    let now = WallNs(1_000 * S);
    assert_eq!(T::disconnected().st.autosave_label(now), None);
    let mut t = T::new();
    assert_eq!(
        t.st.autosave_label(now),
        None,
        "the daemon does not autosave"
    );

    let mut st = daemon_state();
    st.autosave = Autosave {
        state: AutosaveState::Saved,
        saved_at: Some(WallNs(1_000 * S - 3 * S)),
        log_failures: Vec::new(),
        rig_logs_held: false,
    };
    t.conn(mirror(st.clone()));
    let l = t.st.autosave_label(now).expect("label");
    assert_eq!(
        (l.text.as_str(), l.tone),
        ("autosaved just now", AutosaveTone::Quiet)
    );

    st.autosave.state = AutosaveState::Pending;
    t.conn(mirror(st.clone()));
    assert_eq!(t.st.autosave_label(now).expect("label").text, "saving…");

    st.autosave.state = AutosaveState::Failed {
        reason: "disk full".into(),
    };
    t.conn(mirror(st));
    let l = t.st.autosave_label(now).expect("label");
    assert_eq!(
        (l.text.as_str(), l.tone),
        ("autosave failed: disk full", AutosaveTone::Warning)
    );
}

/// The top bar's hint for the stimulus keys, as the scene words it.
pub(super) fn next_hint(t: &T) -> Option<String> {
    t.st.stimulus_next()
        .map(|(n, w)| ac2_scene::stimulus::hint(n, &w).0)
}

/// The sweep measurement from the dialog (−50 dBFS, 3 s, out 1), run once and stored as
/// trace 7: its settings.
pub(super) fn sweep_once(t: &mut T) -> SweepConfig {
    sweep_stored_as(t, 7)
}

/// The sweep measurement from the dialog, run and stored as trace `id`: its settings.
fn sweep_stored_as(t: &mut T, id: u32) -> SweepConfig {
    if t.st.sweep_meas().is_none() {
        sweep_armed(t);
    } else {
        t.key("Space");
        t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    }
    assert_eq!(
        next_hint(t).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 3 s −50 dBFS")
    );
    let r = t.key("Enter");
    let [Request::Sweep { meas, update, .. }] = r.as_slice() else {
        panic!("{r:?}");
    };
    assert_eq!((*meas, update.is_none()), (MeasId(5), true));
    let MeasKind::Sweep { config: request } = sweep_measurement().config.kind else {
        unreachable!()
    };
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
    let mut s = sweep_state();
    s.traces = (7..=id).map(sweep_meta).collect();
    s.sweep = Some(sweep_run(SweepStatus::Done {
        traces: vec![TraceId(id)],
    }));
    t.conn(mirror(s));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    request
}

/// A finished sweep frames the sweep pane's level axis once its data is in, as Shift+Home
/// would (frequency untouched); a zoom after that stays until the next result, and a
/// result fetched again does not refit.
#[test]
fn a_finished_sweep_fits_the_sweep_panes_level_axis() {
    let mut t = T::new();
    let start = t.level(PaneKind::Distortion);
    let freq = t.st.view.freq;
    sweep_once(&mut t);
    // Not before its data: there is nothing to fit yet.
    assert_eq!(t.level(PaneKind::Distortion), start);
    let (d, g) = sweep_data(7);
    t.conn(ConnEvent::Trace(d.clone(), g.clone()));
    let fitted = t.level(PaneKind::Distortion);
    assert_ne!(fitted, start);
    // Harmonics at −40 dB over floors at −80 dB, framed with a margin.
    assert!(fitted.lo < -80.0 && fitted.lo > -100.0, "{fitted:?}");
    assert!(fitted.hi > -40.0 && fitted.hi < -20.0, "{fitted:?}");
    assert_eq!(t.st.view.freq, freq);
    // The operator zooms; the same result fetched again keeps the zoom.
    t.key("Ctrl+I");
    let zoomed = t.level(PaneKind::Distortion);
    assert_ne!(zoomed, fitted);
    t.conn(ConnEvent::Trace(d, g));
    assert_eq!(t.level(PaneKind::Distortion), zoomed);
    // The next sweep's result is framed again.
    sweep_stored_as(&mut t, 8);
    let (d, g) = sweep_data(8);
    t.conn(ConnEvent::Trace(d, g));
    assert_eq!(t.level(PaneKind::Distortion), fitted);
}

/// On the sweep view Space arms a run of the sweep measurement with its settings and Enter
/// plays it, without the dialog; the top bar names it before it plays.
#[test]
fn space_on_the_sweep_view_re_sweeps_with_the_same_parameters() {
    let mut t = T::new();
    let first = sweep_once(&mut t);
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    assert!(t.st.sweep_view());
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: sweep Sweep 1 · 3 s −50 dBFS")
    );
    let r = t.key("Space");
    assert_eq!(t.st.overlay, Overlay::None, "no dialog");
    let settings = match r.as_slice() {
        [
            Request::StimArm {
                settings,
                meas: Some(_),
                ..
            },
        ] => settings.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(settings.level, Dbfs(-50.0));
    assert_eq!(settings.outputs, first.outputs);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 3 s −50 dBFS")
    );
    // A level changed while armed is the measurement's from now on: stored before the run.
    t.key("Down");
    let r = t.key("Enter");
    match r.as_slice() {
        [
            Request::Sweep {
                meas,
                label,
                update,
                ..
            },
        ] => {
            assert_eq!((*meas, label.as_str()), (MeasId(5), "Sweep 1"));
            let Some(MeasKind::Sweep { config }) = update.as_ref().map(|u| &u.kind) else {
                panic!("{update:?}");
            };
            assert_eq!(config.levels, [Dbfs(-51.0)]);
            assert_eq!(config.sweep, first.sweep, "the same sweep");
        }
        other => panic!("{other:?}"),
    }
    // Its usual flow: stored, selected, the lease given back, nothing armed again. The
    // daemon numbers each run anew: the first one's end in the mirror is not this one's.
    let second = |status| SweepRun {
        id: SweepId(5),
        ..sweep_run(status)
    };
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        second(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
    let mut s = sweep_state();
    s.traces = vec![sweep_meta(7), sweep_meta(8)];
    s.sweep = Some(second(SweepStatus::Done {
        traces: vec![TraceId(8)],
    }));
    let r = t.conn(mirror(s));
    assert!(
        matches!(r.as_slice(), [Request::StimStopGen(g)] if *g == GenRef::meas(MeasId(5))),
        "{r:?}"
    );
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(8)));
    // Space while that stop is on its way does nothing; once it has landed, it re-sweeps.
    assert!(t.key("Space").is_empty());
    assert!(
        t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)))
            .is_empty()
    );
    let r = t.key("Space");
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimArm { meas: Some(_), .. })),
        "{r:?}"
    );
}

/// On the sweep view with no sweep yet, Space opens the sweep dialog.
#[test]
fn space_on_the_sweep_view_without_a_sweep_opens_the_dialog() {
    let mut t = T::new();
    t.pink_at(-40.0);
    t.go(PaneKind::Distortion);
    assert!(t.st.sweep_view(), "{:?}", t.st.layout.focus);
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space sets up a sweep measurement")
    );
    let r = t.key("Space");
    assert!(
        !r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "{r:?}"
    );
    assert!(
        matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
        "{:?}",
        t.st.overlay
    );
}

/// On the transfer, spectrum and spectrograph views Space/Enter drive the generator (pink
/// at the operator's level), never the sweep; armed, Space disarms on every view.
#[test]
fn space_on_the_live_views_drives_the_generator() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Pink;
    sweep_once(&mut t);
    for pane in [PaneKind::Transfer, PaneKind::Spectrum] {
        t.go(pane);
        assert_eq!(t.focus_kind(), pane);
        assert_eq!(
            next_hint(&t).as_deref(),
            Some("Space arms: pink −50 dBFS → out 1"),
            "{pane:?}"
        );
    }
    // The spectrograph is the spectrum pane's: the same rule.
    t.key("G");
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: pink −50 dBFS → out 1")
    );
    t.go(PaneKind::Transfer);
    let r = t.key("Space");
    match r.as_slice() {
        [Request::StimArm { settings, .. }] => {
            assert_eq!(settings.signal, Signal::Pink);
            assert_eq!(settings.level, Dbfs(-50.0));
        }
        other => panic!("{other:?}"),
    }
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Enter fires: pink −50 dBFS → out 1")
    );
    // Over to the sweep view while armed and silent: the bar there is the sweep's, and
    // Space arms the re-sweep beside the armed noise.
    t.go(PaneKind::Distortion);
    let r = t.key("Space");
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimArm { meas: Some(_), .. })),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 3 s −50 dBFS")
    );
    // And back: Space on the transfer view disarms the re-sweep, the next arms the noise;
    // Enter fires the noise.
    t.go(PaneKind::Transfer);
    assert!(matches!(
        t.key("Space").as_slice(),
        [Request::StimStopGen(_)]
    ));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert!(t.st.rig.sweep.plan.is_none());
    let r = t.key("Space");
    assert!(
        r.iter().any(|x| matches!(
            x,
            Request::StimArm { settings, .. } if settings.signal == Signal::Pink
        )),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = t.key("Enter");
    assert!(r.iter().any(|x| matches!(x, Request::StimFire(_))), "{r:?}");
    assert!(!r.iter().any(|x| matches!(x, Request::Sweep { .. })));
}

/// G in the spectrum pane steps its views, one at a time: spectrum → spectrograph → 3D
/// spectrograph → spectrum. The history is kept from the flat spectrograph to the 3D one and
/// dropped with them; the view is remembered.
#[test]
fn g_steps_the_spectrum_panes_views() {
    use ac2_scene::view::SpectrumMode;
    let mut t = T::new();
    t.key("Alt+2");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrum
    );
    t.key("G");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph
    );
    t.st.rig.folded.spectrographs.insert(
        MeasId(2),
        ac2_scene::spectrograph::SpectrographHistory::new(30),
    );
    t.key("W");
    assert_eq!(t.visible(), [PaneKind::Spectrum]);
    let prefs = t.st.layout_prefs().panes.expect("a layout");
    assert_eq!(
        prefs
            .views
            .iter()
            .find(|v| v.kind == PaneKind::Spectrum)
            .map(|v| v.modes.spectrum),
        Some(SpectrumMode::Spectrograph)
    );
    let saved = t.st.prefs.clone();
    t.key("W");
    t.key("G");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph3d
    );
    assert!(
        !t.st.rig.folded.spectrographs.is_empty(),
        "the history stays"
    );
    t.key("G");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrum
    );
    assert!(
        t.st.rig.folded.spectrographs.is_empty(),
        "nothing kept for a hidden one"
    );
    // Shift+G walks the same chain back, wrapping at the spectrum.
    for want in [
        SpectrumMode::Spectrograph3d,
        SpectrumMode::Spectrograph,
        SpectrumMode::Spectrum,
    ] {
        t.key("Shift+G");
        assert_eq!(t.st.kind_modes(PaneKind::Spectrum).spectrum, want);
    }
    assert!(
        t.st.rig.folded.spectrographs.is_empty(),
        "hidden again: dropped"
    );

    // Remembered: a new app on these preferences opens on the spectrograph.
    let mut u = T::new();
    u.st.set_prefs(saved);
    assert_eq!(
        u.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph
    );
}

/// Shift+B in the spectrum pane steps its measurement's spectrograph history length (10 →
/// 30 → 60 → 120 s → 10 s), which the daemon keeps with the measurement; the view stays.
#[test]
fn shift_b_steps_the_spectrograph_span() {
    use ac2_scene::view::SpectrumMode;
    let mut t = T::new();
    t.key("Alt+2");
    assert_eq!(t.focus_kind(), PaneKind::Spectrum);
    let span = |t: &T| {
        let m = t.st.meas(MeasId(2)).expect("Sub");
        t.st.display_of(m).spectrograph_span_s
    };
    let before = span(&t);
    let mut spans = vec![];
    for _ in 0..4 {
        t.key_answered("Shift+B");
        spans.push(span(&t));
    }
    assert_eq!(spans.last(), Some(&before), "{spans:?}");
    let mut sorted = spans.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, SpectrumDisplay::SPANS_S);
    assert_eq!(
        t.last_toast(),
        format!("Sub: spectrograph: last {before} s")
    );
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrum
    );
}

/// A sweep run, fire requested or playing: Space and Enter leave it alone (a double-tapped
/// Enter never discards it); Esc stops and discards it and stops no transfer.
#[test]
fn space_and_enter_leave_a_sweep_run_alone() {
    let mut t = T::new();
    sweep_armed(&mut t);
    let r = t.key("Enter");
    assert!(matches!(r.as_slice(), [Request::Sweep { .. }]), "{r:?}");
    assert_eq!(t.st.own_stim(), crate::state::OwnStim::Run);
    for key in ["Enter", "Space"] {
        assert!(t.key(key).is_empty(), "fire requested: {key}");
    }
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
    for key in ["Enter", "Space"] {
        assert!(t.key(key).is_empty(), "playing: {key}");
    }
    let r = t.key("Escape");
    assert!(r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
    assert!(!t.st.rig.stimulus.stop_transfers);
    let r = t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert!(
        !r.iter().any(|x| matches!(
            x,
            Request::Act {
                cmd: Command::MeasStop { .. },
                ..
            }
        )),
        "{r:?}"
    );
}
