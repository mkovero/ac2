//! The default stimulus rows and S marks of Settings › Audio I/O: what a new measurement
//! starts from, and nothing else.

use super::run_lock::{Kind, Phase, run};
use super::stim_meas::{keeps, pink, source, stored};
use super::stim_meas_live::live_from;
use super::*;
use crate::forms::FieldId;
use crate::prefs::{StimPrefs, UiPrefs};
use ac2_proto::model::OUT_BASE;
use ac2_scene::new_meas::NewKind;

/// The ad-hoc generator armed with pink at −20 dBFS, playing when `firing`.
fn adhoc(firing: bool) -> T {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    if firing {
        t.key("Enter");
        t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    }
    t
}

/// The four choices made on the page as the operator makes them: a sine, 2 kHz, −25 dBFS,
/// output 2. Returns what they sent.
fn choose(t: &mut T) -> Vec<Request> {
    let mut sent = Vec::new();
    open_signal_row(t);
    sent.extend(t.key("ArrowLeft"));
    t.key("ArrowDown");
    t.text("2k");
    sent.extend(t.key("Enter"));
    t.key("ArrowDown");
    t.key("ArrowDown");
    t.text("-25");
    sent.extend(t.key("Enter"));
    t.key("Escape");
    open_outputs_row(t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    // Whatever is marked now, output 2 alone is.
    for output in [0, 1] {
        focus(t, Row::Output(output));
        if dialog(t).outputs[output].stimulus != (output == 1) {
            sent.extend(t.key("S"));
        }
    }
    t.key("Escape");
    sent
}

/// The open stream on the simulated rig the page lists, so an S mark counts at once.
fn on_fake(t: &mut T) {
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.backend = BackendKind::Fake;
        }
    });
}

fn chosen() -> StimPrefs {
    let mut p = StimPrefs {
        level: Dbfs(-25.0),
        signal: SignalKind::Sine,
        ..StimPrefs::default()
    };
    p.sine.freq = Hz(2000.0);
    p
}

/// Chosen while anything is armed or plays, never refused, the defaults change and nothing
/// else does: nothing is sent, and the bar, the generators, the run and every measurement
/// stay as they were.
#[test]
fn choosing_the_defaults_changes_nothing_else() {
    let mut rigs = vec![
        ("ad-hoc armed".to_owned(), adhoc(false)),
        ("ad-hoc playing".to_owned(), adhoc(true)),
        (
            "measurement armed".to_owned(),
            live_from(pink(-30.0, &[0]), false),
        ),
        (
            "measurement playing".to_owned(),
            live_from(pink(-30.0, &[0]), true),
        ),
    ];
    for kind in Kind::ALL {
        for phase in [Phase::Armed, Phase::Playing] {
            rigs.push((format!("{kind:?} {phase:?}"), run(kind, phase)));
        }
    }
    for (what, mut t) in rigs {
        on_fake(&mut t);
        let before = (
            t.st.rig.stimulus.clone(),
            t.st.rig.armed_run.clone(),
            format!("{:?}", t.st.measurements()),
            t.st.stim_bar(),
            t.st.prefs.stimulus.clone(),
            t.st.prefs.outputs.clone(),
        );
        let toasts = t.st.toasts.list.len();
        let sent = choose(&mut t);
        assert!(sent.is_empty(), "{what}: {sent:?}");
        assert_eq!(t.st.toasts.list.len(), toasts, "{what}: nothing refused");
        assert_eq!(t.st.stimulus_default(), chosen(), "{what}");
        assert_eq!(t.st.default_outputs(), [1], "{what}");
        let after = (
            t.st.rig.stimulus.clone(),
            t.st.rig.armed_run.clone(),
            format!("{:?}", t.st.measurements()),
            t.st.stim_bar(),
            t.st.prefs.stimulus.clone(),
            t.st.prefs.outputs.clone(),
        );
        assert_eq!(after, before, "{what}");
    }
}

/// A measurement that keeps no stimulus shows the defaults as they are now, one that keeps
/// its own shows that. The first edit in the bar is stored with that measurement alone: the
/// defaults, and the other one still showing them, stay.
#[test]
fn a_measurement_starts_from_the_defaults_and_its_edits_are_its_own() {
    let mut t = T::new();
    on_fake(&mut t);
    keeps(&mut t, 2, Some(pink(-35.0, &[0])));
    assert_eq!(source(&t).as_deref(), Some("Main L · defaults"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    assert!(choose(&mut t).is_empty());
    let s = &t.st.rig.stimulus;
    assert_eq!(
        (s.level, s.generator, s.sine.freq, s.outputs.as_slice()),
        (Dbfs(-25.0), SignalKind::Sine, Hz(2000.0), &[1][..])
    );

    let r = t.key("Up");
    let stores = stored(&r);
    let [(MeasId(1), Some(st))] = stores.as_slice() else {
        panic!("{r:?}");
    };
    assert_eq!(st.signal.level(), Dbfs(-24.0));
    assert_eq!(st.outputs(), [1]);
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    assert_eq!(t.st.stimulus_default(), chosen());
    assert_eq!(t.st.default_outputs(), [1]);
    assert!(t.st.prefs.stimulus.is_empty(), "nor the generator's own");

    t.go_and(PaneKind::Spectrum);
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys.clone());
    t.tick(0.1);
    assert_eq!(source(&t).as_deref(), Some("Sub"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-35.0));
    keeps(&mut t, 2, None);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-25.0));
}

/// Space right after the first edit of a measurement that keeps no stimulus: its generator
/// arms once the daemon has the stimulus, never before (there is nothing to arm); a refused
/// store arms nothing, and neither does one answered after Esc.
#[test]
fn space_after_the_first_edit_arms_once_it_is_stored() {
    let armed = |r: &[Request]| {
        r.iter()
            .filter(|r| matches!(r, Request::StimArm { .. }))
            .count()
    };
    let refused = Err(crate::conn::MeasRefusal::Failed("no".into()));
    for (what, esc, ok, want) in [
        ("stored", false, true, 1),
        ("refused", false, false, 0),
        ("stopped meanwhile", true, true, 0),
    ] {
        let mut t = T::new();
        let r = t.key("Up");
        let (cmd, name) = calls(&r)[0];
        let ac2_proto::Command::MeasUpdate { meas, config, .. } = cmd else {
            panic!("{r:?}");
        };
        let mut m = t.st.meas(*meas).cloned().expect("measurement");
        m.config = config.clone();
        m.rev = ac2_proto::units::Rev(m.rev.0 + 1);
        assert_eq!(armed(&t.key("Space")), 0, "{what}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{what}");
        if esc {
            t.key("Escape");
        }
        let result = if ok {
            Ok(Some(Box::new(m)))
        } else {
            refused.clone()
        };
        let r = t.conn(ConnEvent::MeasEdited {
            meas: *meas,
            what: name.to_owned(),
            link: t.st.rig.meas_edits.link(),
            result,
        });
        assert_eq!(armed(&r), want, "{what}: {r:?}");
        assert_eq!(t.st.rig.stimulus.arm_waits, None, "{what}");
    }
}

/// The generator with no measurement keeps its own settings: choosing the defaults does not
/// change them, and an edit of them does not change the defaults.
#[test]
fn the_generator_with_no_measurement_keeps_its_own() {
    let mut t = T::new();
    t.adhoc();
    on_fake(&mut t);
    choose(&mut t);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Pink);
    assert_eq!(t.st.rig.stimulus.outputs, [0]);
    t.key("Up");
    assert_eq!(t.st.prefs.stimulus[&RIG].level, Dbfs(-49.0));
    assert_eq!(t.st.stimulus_default(), chosen());
}

/// The dialog of every kind starts from the defaults where it has one such value: a sweep's
/// level and output, the output of the others that play; levels that are lists stay the
/// operator's to type. A transfer against an own output is made with them on that output.
#[test]
fn every_dialog_starts_from_the_defaults() {
    let open = |t: &mut T, kind: NewKind| {
        let i = NewKind::ALL.iter().position(|k| *k == kind).expect("kind");
        t.st.apply(Msg::Command(CommandId::NewMeasurement), &t.keys);
        t.st.apply(Msg::Choose(Some(i)), &t.keys);
    };
    let mut t = T::new();
    on_fake(&mut t);
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.input_channels = vec![0, 1, OUT_BASE];
    });
    choose(&mut t);
    for kind in [NewKind::Sweep, NewKind::Dynamics, NewKind::LevelSteps] {
        open(&mut t, kind);
        assert_eq!(form(&t).sweep_outputs(), [1], "{kind:?}");
        let level = match kind {
            NewKind::Sweep => Some("-25.0"),
            NewKind::LevelSteps => Some(""),
            _ => None,
        };
        if let Some(level) = level {
            assert_eq!(form(&t).text(FieldId::Level), level, "{kind:?}");
        }
        t.key("Escape");
    }
    open(&mut t, NewKind::Transfer);
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no dialog");
    };
    assert!(f.set_channel(FieldId::Reference, OUT_BASE));
    let r = t.key("Enter");
    let made = created(&r).and_then(|c| c.stimulus.clone()).expect("one");
    assert_eq!(made.signal, chosen().signal());
    assert_eq!(made.outputs(), [0]);
}

/// A default level above the max level is refused; one the max was lowered under is kept,
/// used at the max meanwhile, and used as chosen once the max allows it.
#[test]
fn a_default_above_the_max_is_used_at_the_max() {
    let mut t = T::new();
    choose(&mut t);
    t.remirror(|s| s.generator.max_level = Dbfs(-40.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
    assert_eq!(t.st.stimulus_default().level, Dbfs(-25.0));
    open_signal_row(&mut t);
    for _ in 0..3 {
        t.key("ArrowDown");
    }
    t.text("-30");
    t.key("Enter");
    let s = t.st.overlay.settings().expect("Settings");
    assert_eq!(
        s.signal.error.as_deref(),
        Some("above the max level −40.0 dBFS")
    );
    t.key("Escape");
    assert_eq!(t.st.stimulus_default().level, Dbfs(-25.0));
    t.remirror(|s| s.generator.max_level = Dbfs(-10.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-25.0));
}

/// Kept over a restart of the app, for this rig alone.
#[test]
fn the_defaults_survive_a_restart() {
    let mut t = T::new();
    on_fake(&mut t);
    choose(&mut t);
    assert!(t.st.prefs_dirty);
    let file = t.st.prefs.to_toml();
    let mut t = T::disconnected();
    t.st.prefs = UiPrefs::from_toml(&file).expect("loads");
    t.fill = true;
    t.connect(daemon_state());
    assert_eq!(t.st.stimulus_default(), chosen());
    assert_eq!(t.st.default_outputs(), [1]);
    assert_eq!(source(&t).as_deref(), Some("Main L · defaults"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-25.0));
    t.st.rig.id = RigId(0xb0b);
    assert_eq!(t.st.stimulus_default(), StimPrefs::default());
    assert_eq!(t.st.default_outputs(), [0]);
}

/// Opening the audio I/O makes its S marks the defaults; the generator with no measurement
/// keeps its own outputs while all of them are marked, and takes the marks otherwise.
#[test]
fn opening_keeps_the_generators_own_outputs_among_the_marks() {
    for (own, want) in [(vec![1], vec![1]), (vec![3], vec![0, 1])] {
        let mut t = T::new();
        t.adhoc();
        on_fake(&mut t);
        let key = (RIG, "fake:loop".to_owned());
        t.st.prefs.outputs.insert(key.clone(), own.clone());
        t.st.prefs.default_outputs.insert(key.clone(), vec![0, 1]);
        t.type_key("Shift+O", "O");
        t.conn(ConnEvent::Devices(Ok(backends(true))));
        let r = t.key("Enter");
        let (c, _) = opened(&r).expect("stream.open");
        assert_eq!(c.stimulus_outputs, [0, 1]);
        assert_eq!(t.st.prefs.default_outputs[&key], [0, 1]);
        assert_eq!(t.st.prefs.outputs[&key], want, "own {own:?}");
        assert_eq!(t.st.rig.stimulus.outputs, want, "own {own:?}");
    }
}
