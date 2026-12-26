//! The I marks of Settings › Audio I/O: the inputs a new measurement starts on, and nothing
//! else.

use super::*;
use crate::forms::{FieldId, Form};
use crate::prefs::UiPrefs;
use ac2_scene::new_meas::NewKind;

const SINGLE: [NewKind; 4] = [
    NewKind::Transfer,
    NewKind::Spectrum,
    NewKind::Rta,
    NewKind::Spl,
];
const ROWS: [NewKind; 3] = [NewKind::Sweep, NewKind::Dynamics, NewKind::LevelSteps];

/// The simulated rig open with inputs `0..n`, the first its loopback.
fn stream(n: u16) -> T {
    let mut t = T::new();
    t.remirror(|s| {
        let o = s.stream.open.as_mut().expect("open");
        o.backend = BackendKind::Fake;
        o.config.input_channels = (0..n).collect();
        o.config.loopback = Some(LoopbackRoute {
            output: 0,
            input: 0,
        });
    });
    t
}

fn mark(t: &mut T, inputs: &[u16]) {
    let key = (t.st.rig.id, "fake:loop".to_owned());
    t.st.prefs.default_inputs.insert(key, inputs.to_vec());
}

fn open(t: &mut T, kind: NewKind) {
    let i = NewKind::ALL.iter().position(|k| *k == kind).expect("kind");
    t.st.apply(Msg::Command(CommandId::NewMeasurement), &t.keys);
    t.st.apply(Msg::Choose(Some(i)), &t.keys);
}

fn form_mut(t: &mut T) -> &mut Form {
    match &mut t.st.overlay {
        Overlay::Form(f) => f,
        o => panic!("no dialog: {o:?}"),
    }
}

/// The inputs a new dialog of `kind` measures; it is closed again.
fn measured(t: &mut T, kind: NewKind) -> Vec<u16> {
    open(t, kind);
    let f = form(t);
    let v = match f.channel(FieldId::Input) {
        Some(c) => vec![c],
        None => f.sweep_inputs(),
    };
    t.key("Escape");
    v
}

/// None marked, one and several, in every kind; the reference, and an input the stream does
/// not capture, are passed over.
#[test]
fn new_dialogs_start_on_the_marked_inputs() {
    for kind in SINGLE.into_iter().chain(ROWS) {
        let mut t = stream(6);
        let reads_reference = matches!(kind, NewKind::Spectrum | NewKind::Rta | NewKind::Spl);
        let one = |c: u16| vec![c];
        let auto = measured(&mut t, kind);
        assert_eq!(auto.len(), 1, "{kind:?}");
        mark(&mut t, &[3]);
        assert_eq!(measured(&mut t, kind), [3], "{kind:?}");
        mark(&mut t, &[2, 3, 5]);
        let want = if ROWS.contains(&kind) {
            vec![2, 3, 5]
        } else {
            one(2)
        };
        assert_eq!(measured(&mut t, kind), want, "{kind:?}");
        // Input 1 is the reference of the dialogs that have one.
        mark(&mut t, &[0, 4]);
        let want = one(if reads_reference { 0 } else { 4 });
        assert_eq!(measured(&mut t, kind), want, "{kind:?}");
        mark(&mut t, &[0]);
        let want = if reads_reference {
            one(0)
        } else {
            auto.clone()
        };
        assert_eq!(measured(&mut t, kind), want, "{kind:?}");
        mark(&mut t, &[4, 9]);
        assert_eq!(measured(&mut t, kind), [4], "{kind:?}");
        mark(&mut t, &[9]);
        assert_eq!(measured(&mut t, kind), auto, "{kind:?}");
        // Another device's marks, and another rig's, are not this one's.
        mark(&mut t, &[3]);
        t.remirror(|s| {
            s.stream.open.as_mut().expect("open").input_device = DeviceId("card B".into());
        });
        assert_eq!(measured(&mut t, kind), auto, "{kind:?}");
        t.remirror(|s| {
            s.stream.open.as_mut().expect("open").input_device = DeviceId("fake:loop".into());
        });
        assert_eq!(measured(&mut t, kind), [3], "{kind:?}");
        t.st.rig.id = RigId(0xb0b);
        assert_eq!(measured(&mut t, kind), auto, "{kind:?}");
    }
}

/// A run takes no more marked inputs than it records.
#[test]
fn a_run_takes_as_many_marks_as_it_records() {
    let mut t = stream(20);
    mark(&mut t, &(1..20).collect::<Vec<_>>());
    for (kind, n) in [
        (NewKind::Sweep, 16),
        (NewKind::Dynamics, 8),
        (NewKind::LevelSteps, 8),
    ] {
        let want: Vec<u16> = (1..=n).collect();
        assert_eq!(measured(&mut t, kind), want, "{kind:?}");
    }
}

/// The marks stand over the inputs last used; the reference last used stays, and crosstalk
/// stays while it can be read.
#[test]
fn marks_stand_over_the_inputs_last_used() {
    for kind in ROWS.into_iter().chain([NewKind::Transfer]) {
        let mut t = stream(6);
        open(&mut t, kind);
        let f = form_mut(&mut t);
        assert!(f.set_channel(FieldId::Reference, 5));
        assert!(f.set_channel(FieldId::Measurement, 4));
        if kind == NewKind::Sweep {
            f.set_sweep_crosstalk(&[1, 2]);
        }
        for id in [FieldId::Level, FieldId::Pilot, FieldId::Bursts] {
            f.set_text(
                id,
                if id == FieldId::Pilot {
                    "-40"
                } else {
                    "-20, -10"
                },
            );
        }
        f.set_sweep_outputs(&[0]);
        let r = t.key("Enter");
        let Some(c) = created(&r).cloned() else {
            panic!("{kind:?}: {:?}", form(&t).error);
        };
        t.created(&c);
        assert_eq!(measured(&mut t, kind), [4], "{kind:?}");
        for (marks, want, crosstalk) in [
            (vec![3], vec![3], vec![1, 2]),
            (vec![1], vec![1], vec![2]),
            (vec![3, 5], vec![3], vec![1, 2]),
            (vec![1, 3], vec![1, 3], vec![]),
        ] {
            mark(&mut t, &marks);
            open(&mut t, kind);
            let f = form(&t);
            assert_eq!(f.channel(FieldId::Reference), Some(5), "{kind:?}");
            if kind == NewKind::Transfer {
                assert_eq!(f.sweep_inputs(), want[..1], "{kind:?}");
            } else {
                assert_eq!(f.sweep_inputs(), want, "{kind:?} {marks:?}");
            }
            if kind == NewKind::Sweep {
                assert_eq!(f.sweep_crosstalk(), crosstalk, "{marks:?}");
            }
            t.key("Escape");
        }
    }
}

/// I on input rows marks them at once: nothing is sent, no measurement changes, and the page
/// and the file keep them.
#[test]
fn i_marks_an_input_at_once_and_changes_nothing_else() {
    let mut t = stream(2);
    let before = format!("{:?}", t.st.measurements());
    let stimulus = t.st.rig.stimulus.clone();
    t.st.prefs_dirty = false;
    open_outputs_row(&mut t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert!(dialog(&t).default_inputs.is_empty());
    let marks = |t: &T| dialog(t).default_inputs.iter().copied().collect::<Vec<_>>();
    let kept = |t: &T| {
        t.st.prefs
            .default_inputs_for(RIG, "fake:loop")
            .map(<[u16]>::to_vec)
    };
    focus(&mut t, Row::Input(1));
    assert!(t.key("I").is_empty());
    assert!(t.st.prefs_dirty);
    assert_eq!((marks(&t), kept(&t)), (vec![1], Some(vec![1])));
    assert_eq!(
        dialog(&t).notice.as_deref(),
        Some("new measurements start on 2 · Room mic")
    );
    // One the stream does not capture is ticked, and says what it waits for.
    let role = StreamMsg::Role(Row::Input(2), crate::stream_dialog::RoleKey::DefaultInput);
    assert!(t.st.apply(Msg::Stream(role), &t.keys).is_empty());
    assert_eq!(kept(&t), Some(vec![1, 2]));
    assert!(dialog(&t).inputs[2].in_stream);
    assert_eq!(
        dialog(&t).notice.as_deref(),
        Some(
            "new measurements start on 2 · Room mic · not captured until the audio I/O opens \
             with it: 3 · Line 3"
        )
    );
    assert_eq!(format!("{:?}", t.st.measurements()), before);
    assert_eq!(t.st.rig.stimulus, stimulus);
    t.key("Escape");

    let file = t.st.prefs.to_toml();
    assert_eq!(
        UiPrefs::from_toml(&file).expect("loads").default_inputs,
        t.st.prefs.default_inputs
    );
    open_outputs_row(&mut t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(marks(&t), [1, 2]);
    for i in [1, 2] {
        focus(&mut t, Row::Input(i));
        t.key("I");
    }
    assert_eq!((marks(&t), kept(&t)), (vec![], None));
    assert_eq!(
        dialog(&t).notice.as_deref(),
        Some("no default input: new measurements start on the inputs last used")
    );
    // On an output row I marks nothing.
    focus(&mut t, Row::Output(0));
    t.key("I");
    assert_eq!(kept(&t), None);
    assert!(
        crate::settings::Page::AudioIo
            .keys()
            .contains("I default input")
    );
}
