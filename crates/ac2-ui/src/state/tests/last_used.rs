//! Reducer tests of what the measurement dialogs keep: the settings each kind was last made
//! with, shown the next time its dialog opens, and nothing done with them until Enter.

use super::*;
use crate::forms::{FieldId, Form};
use crate::prefs::UiPrefs;
use ac2_scene::new_meas::NewKind;

fn form(t: &mut T) -> &mut Form {
    match &mut t.st.overlay {
        Overlay::Form(f) => f,
        o => panic!("no dialog: {o:?}"),
    }
}

/// A stream of four inputs and four outputs.
fn four(t: &mut T) {
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.input_channels = (0..4).collect();
        c.output_channels = 4;
    });
}

fn open(t: &mut T, kind: NewKind) {
    let i = NewKind::ALL.iter().position(|k| *k == kind).expect("kind");
    t.st.apply(Msg::Command(CommandId::NewMeasurement), &t.keys);
    let r = t.st.apply(Msg::Choose(Some(i)), &t.keys);
    let sent = r.iter().any(|x| !matches!(x, Request::Devices));
    assert!(!sent, "opening {kind:?} sends nothing: {r:?}");
}

/// The dialog's rows but the name and the levels, as drawn.
fn rows(t: &mut T) -> Vec<(String, String)> {
    form(t)
        .fields
        .iter()
        .filter(|f| f.id != FieldId::Name && !f.id.is_level())
        .map(|f| (f.label.clone(), f.display()))
        .collect()
}

/// What each level field of the dialog says.
fn levels(t: &mut T) -> Vec<(FieldId, String)> {
    form(t)
        .fields
        .iter()
        .filter(|f| f.id.is_level())
        .map(|f| (f.id, f.display()))
        .collect()
}

/// Every level field typed, whichever dialog it is in.
fn type_levels(f: &mut Form) {
    for id in f.fields.iter().map(|f| f.id).collect::<Vec<_>>() {
        if id.is_level() {
            let pilot = id == FieldId::Pilot;
            f.set_text(id, if pilot { "-21.5" } else { "-20.5, -19.5" });
        }
    }
}

/// Enter; the measurement made, the only thing sent.
fn made(t: &mut T) -> MeasConfig {
    let r = t.key("Enter");
    match r.as_slice() {
        [Request::CreateMeas { config }] => {
            t.created(config);
            config.clone()
        }
        _ => panic!("{r:?}, {:?}", form(t).error),
    }
}

/// The app started again: its preferences as the file keeps them.
fn restarted(t: &T) -> T {
    let mut n = T::new();
    four(&mut n);
    n.st.prefs = UiPrefs::from_toml(&t.st.prefs.to_toml()).expect("ui.toml");
    n
}

fn fill_levels(f: &mut Form, kind: NewKind) {
    match kind {
        NewKind::Sweep | NewKind::LevelSteps => f.set_text(FieldId::Level, "-40.0, -30.0"),
        NewKind::Dynamics => {
            f.set_text(FieldId::Pilot, "-40.0");
            f.set_text(FieldId::Bursts, "-14.0, -8.25");
        }
        _ => {}
    }
}

/// Fills the dialog of `kind` with values none of which is a default.
fn fill(f: &mut Form, kind: NewKind) {
    let plays = matches!(
        kind,
        NewKind::Sweep | NewKind::Dynamics | NewKind::LevelSteps
    );
    if plays {
        assert!(f.set_channel(FieldId::Reference, 3));
        f.set_sweep_inputs(&[2]);
        f.set_sweep_outputs(&[2, 3]);
    }
    fill_levels(f, kind);
    match kind {
        NewKind::Transfer => {
            assert!(f.set_channel(FieldId::Reference, 3));
            assert!(f.set_channel(FieldId::Measurement, 2));
        }
        NewKind::Sweep => {
            f.set_sweep_crosstalk(&[1]);
            f.set_text(FieldId::From, "50.5 Hz");
            f.set_text(FieldId::To, "18.05 kHz");
        }
        NewKind::Dynamics => {
            f.set_text(FieldId::Durations, "3.5ms, 1s");
        }
        NewKind::LevelSteps => {
            f.set_text(FieldId::Frequencies, "100, 997.5");
        }
        _ => assert!(f.set_channel(FieldId::Input, 2)),
    }
    // Every choice on a value that is not its default.
    for i in 0..f.fields.len() {
        if matches!(f.fields[i].value, crate::forms::Value::Choice { .. }) {
            f.focus_field(i);
            let was = f.fields[i].display();
            f.cycle(1);
            if f.fields[i].display() == was {
                f.cycle(-1);
            }
        }
    }
}

const KINDS: [NewKind; 7] = [
    NewKind::Transfer,
    NewKind::Spectrum,
    NewKind::Rta,
    NewKind::Spl,
    NewKind::Sweep,
    NewKind::Dynamics,
    NewKind::LevelSteps,
];

/// Each kind's dialog opens on what the last one of the kind was made with, also after a
/// restart: every value in its row, the name a new one. Making it is all that is sent.
#[test]
fn a_dialog_opens_on_the_settings_last_used_for_its_kind() {
    for kind in KINDS {
        let mut t = T::new();
        four(&mut t);
        open(&mut t, kind);
        let fresh = rows(&mut t);
        fill(form(&mut t), kind);
        let set = rows(&mut t);
        let first = made(&mut t);
        assert_ne!(fresh, set, "{kind:?}");
        assert!(t.st.prefs_dirty, "{kind:?}");

        open(&mut t, kind);
        assert_eq!(rows(&mut t), set, "{kind:?}");
        t.key("Escape");
        let mut t = restarted(&t);
        open(&mut t, kind);
        assert_eq!(rows(&mut t), set, "{kind:?} after a restart");
        fill_levels(form(&mut t), kind);
        assert_eq!(made(&mut t).kind, first.kind, "{kind:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{kind:?}");
    }
}

/// Another kind's dialog, and another rig's, keep their own.
#[test]
fn what_one_kind_or_rig_used_is_not_anothers() {
    let mut t = T::new();
    four(&mut t);
    open(&mut t, NewKind::Dynamics);
    let fresh = rows(&mut t);
    t.key("Escape");
    open(&mut t, NewKind::LevelSteps);
    let fresh_steps = rows(&mut t);
    fill(form(&mut t), NewKind::LevelSteps);
    made(&mut t);
    open(&mut t, NewKind::Dynamics);
    assert_eq!(rows(&mut t), fresh);
    t.key("Escape");
    t.st.rig.id = RigId(0xb0b);
    open(&mut t, NewKind::LevelSteps);
    assert_eq!(rows(&mut t), fresh_steps);
}

/// No dialog of any kind opens on a level it was made with, nor does the preferences file
/// hold one: a sweep opens on the generator bar's level as it is now, the others empty.
#[test]
fn no_dialog_remembers_a_level() {
    let mut with_levels = Vec::new();
    for kind in NewKind::ALL {
        if !KINDS.contains(&kind) {
            // These make no measurement that plays: math is not remembered at all, and a
            // Programme pane is no measurement.
            continue;
        }
        let mut t = T::new();
        four(&mut t);
        t.st.rig.stimulus.level = Dbfs(-20.0);
        t.st.rig.stimulus.level_set = true;
        open(&mut t, kind);
        if !levels(&mut t).is_empty() {
            with_levels.push(kind);
        }
        fill(form(&mut t), kind);
        type_levels(form(&mut t));
        let first = made(&mut t);
        let file = t.st.prefs.to_toml();
        for level in ["21.5", "20.5", "19.5"] {
            assert!(!file.contains(level), "{kind:?}: {file}");
        }
        for key in ["level =", "levels", "pilot", "bursts"] {
            let dialogs = &file[file.find("[[dialogs.").expect("remembered")..];
            let plays = !levels_of(&first.kind).is_empty();
            assert!(!plays || !dialogs.contains(key), "{kind:?}: {dialogs}");
        }

        for mut t in [restarted(&t), t] {
            for (bar, set) in [(-50.0, true), (-50.0, false)] {
                t.st.rig.stimulus.level = Dbfs(bar);
                t.st.rig.stimulus.level_set = set;
                open(&mut t, kind);
                for (id, text) in levels(&mut t) {
                    let want = match (kind, set) {
                        (NewKind::Sweep, true) => "-50.0",
                        _ => "",
                    };
                    assert_eq!(text, want, "{kind:?} {id:?}, the bar set: {set}");
                }
                t.key("Escape");
            }
        }
    }
    assert_eq!(
        with_levels,
        [NewKind::Sweep, NewKind::Dynamics, NewKind::LevelSteps]
    );
}

/// The levels `kind` plays at.
fn levels_of(kind: &MeasKind) -> Vec<Dbfs> {
    match kind {
        MeasKind::Sweep { config } => config.levels.clone(),
        MeasKind::Dynamics { config } => {
            let mut v = config.bursts.clone();
            v.push(config.pilot);
            v
        }
        MeasKind::LevelSteps { config } => config.levels.clone(),
        _ => Vec::new(),
    }
}

/// The stream opened again on `input` and `output`, its own outputs the operator's there.
fn reopened(t: &mut T, input: &str, output: &str) {
    t.remirror(|s| {
        let o = s.stream.open.as_mut().expect("open");
        o.input_device = DeviceId(input.into());
        o.output_device = DeviceId(output.into());
    });
}

/// A dialog opens on the outputs, Output 2 and the inputs that were picked on the devices
/// open now; on another device it has that device's own, the rest of its settings kept.
#[test]
fn channels_are_remembered_with_their_device() {
    for kind in KINDS {
        let mut t = T::new();
        four(&mut t);
        // Card B plays its stimulus on output 2.
        let key = (t.st.rig.id, "card B".to_owned());
        t.st.prefs.outputs.insert(key, vec![1]);
        reopened(&mut t, "card B", "card B");
        open(&mut t, kind);
        let (fresh_in, fresh_out) = (inputs(&mut t), form(&mut t).sweep_outputs());
        t.key("Escape");
        reopened(&mut t, "card A", "card A");
        open(&mut t, kind);
        fill(form(&mut t), kind);
        let picked = (inputs(&mut t), form(&mut t).sweep_outputs());
        let set = settings(&mut t);
        made(&mut t);
        assert_ne!(fresh_in, picked.0, "{kind:?}");

        let mut t = restarted(&t);
        for (i, o, ins, outs) in [
            ("card A", "card A", &picked.0, &picked.1),
            ("card B", "card B", &fresh_in, &fresh_out),
            ("card A", "card B", &picked.0, &fresh_out),
            ("card B", "card A", &fresh_in, &picked.1),
        ] {
            reopened(&mut t, i, o);
            open(&mut t, kind);
            assert_eq!(inputs(&mut t), *ins, "{kind:?} on {i}, {o}");
            assert_eq!(form(&mut t).sweep_outputs(), *outs, "{kind:?} on {i}, {o}");
            assert_eq!(settings(&mut t), set, "{kind:?} on {i}, {o}");
            t.key("Escape");
        }
        if !fresh_out.is_empty() {
            assert_eq!((picked.1, fresh_out), (vec![2, 3], vec![1]), "{kind:?}");
        }
    }
}

/// Every input the dialog names, by its row.
fn inputs(t: &mut T) -> Vec<(FieldId, Option<u16>)> {
    form(t)
        .fields
        .iter()
        .filter(|f| is_channel(f) && !matches!(f.id, FieldId::Output | FieldId::MoreOutput(_)))
        .map(|f| (f.id, f.channel_value()))
        .collect()
}

/// The dialog's rows that are no channel.
fn settings(t: &mut T) -> Vec<(FieldId, String)> {
    form(t)
        .fields
        .iter()
        .filter(|f| !is_channel(f) && f.id != FieldId::Name && !f.id.is_level())
        .map(|f| (f.id, f.display()))
        .collect()
}

fn is_channel(f: &crate::forms::Field) -> bool {
    matches!(f.value, crate::forms::Value::Channel { .. })
}

/// An input or output the stream does not have now stays on its row as missing, no other in
/// its place, and Enter says which until another is picked.
#[test]
fn a_channel_the_stream_lacks_is_shown_missing_and_refused() {
    for kind in KINDS {
        let mut t = T::new();
        four(&mut t);
        open(&mut t, kind);
        fill(form(&mut t), kind);
        made(&mut t);
        t.remirror(|s| {
            let c = &mut s.stream.open.as_mut().expect("open").config;
            c.input_channels = vec![0, 1, 3];
        });
        open(&mut t, kind);
        let measured = form(&mut t)
            .channel(FieldId::Measurement)
            .or(form(&mut t).channel(FieldId::Input));
        assert_eq!(measured, Some(2), "{kind:?}");
        let shown = rows(&mut t);
        assert!(
            shown.iter().any(|(_, v)| v == "In 3 (not captured)"),
            "{kind:?}: {shown:?}"
        );
        type_levels(form(&mut t));
        let r = t.key("Enter");
        assert!(r.is_empty(), "{kind:?}: {r:?}");
        let e = form(&mut t).error.clone().unwrap_or_default();
        assert!(e.contains("3 is not captured"), "{kind:?}: {e}");
    }
    for kind in [NewKind::Sweep, NewKind::Dynamics, NewKind::LevelSteps] {
        let mut t = T::new();
        four(&mut t);
        open(&mut t, kind);
        fill(form(&mut t), kind);
        made(&mut t);
        t.remirror(|s| {
            s.stream.open.as_mut().expect("open").config.output_channels = 3;
        });
        open(&mut t, kind);
        assert_eq!(form(&mut t).sweep_outputs(), [2, 3], "{kind:?}");
        assert!(
            rows(&mut t).contains(&("Output 2".into(), "Out 4 (not open)".into())),
            "{kind:?}"
        );
        type_levels(form(&mut t));
        assert!(t.key("Enter").is_empty(), "{kind:?}");
        let e = form(&mut t).error.clone().unwrap_or_default();
        assert!(e.contains("out 4 is not open"), "{kind:?}: {e}");
    }
}
