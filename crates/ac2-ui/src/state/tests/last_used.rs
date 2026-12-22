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

/// The dialog's rows but the name, as drawn.
fn rows(t: &mut T) -> Vec<(String, String)> {
    form(t)
        .fields
        .iter()
        .filter(|f| f.id != FieldId::Name)
        .map(|f| (f.label.clone(), f.display()))
        .collect()
}

/// Enter; the measurement made, the only thing sent.
fn made(t: &mut T) -> MeasConfig {
    let r = t.key("Enter");
    match r.as_slice() {
        [Request::CreateMeas { config }] => config.clone(),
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
    match kind {
        NewKind::Transfer => {
            assert!(f.set_channel(FieldId::Reference, 3));
            assert!(f.set_channel(FieldId::Measurement, 2));
        }
        NewKind::Sweep => {
            f.set_sweep_crosstalk(&[1]);
            f.set_text(FieldId::Level, "-40.0, -30.0");
            f.set_text(FieldId::From, "50.5 Hz");
            f.set_text(FieldId::To, "18.05 kHz");
        }
        NewKind::Dynamics => {
            f.set_text(FieldId::Pilot, "-40.0");
            f.set_text(FieldId::Bursts, "-14.0, -8.25");
            f.set_text(FieldId::Durations, "1.5ms, 1s");
        }
        NewKind::LevelSteps => {
            f.set_text(FieldId::Frequencies, "100, 997.5");
            f.set_text(FieldId::Level, "-40.0, -30.0");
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
    fill(form(&mut t), NewKind::LevelSteps);
    made(&mut t);
    open(&mut t, NewKind::Dynamics);
    assert_eq!(rows(&mut t), fresh);
    t.key("Escape");
    t.st.rig.id = RigId(0xb0b);
    open(&mut t, NewKind::LevelSteps);
    assert_eq!(form(&mut t).text(FieldId::Level), "");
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
        assert!(t.key("Enter").is_empty(), "{kind:?}");
        let e = form(&mut t).error.clone().unwrap_or_default();
        assert!(e.contains("out 4 is not open"), "{kind:?}: {e}");
    }
}
