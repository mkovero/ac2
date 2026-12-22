//! Reducer tests of a dialog's channel list and of the outputs a new sweep plays on.

use super::*;
use crate::forms::FieldId;

fn form(t: &T) -> &crate::forms::Form {
    match &t.st.overlay {
        Overlay::Form(f) => f,
        o => panic!("no dialog: {o:?}"),
    }
}

/// Space on a channel field opens its list; ↑/↓ move in it, Enter picks and closes it; Esc
/// closes the list and leaves the dialog open, a second Esc closes the dialog.
#[test]
fn space_lists_a_channel_field_and_esc_closes_only_the_list() {
    let mut t = T::new();
    t.type_key("Shift+S", "S");
    assert_eq!(form(&t).kind, FormKind::Sweep);
    // The reference has the focus and names nothing yet.
    assert_eq!(form(&t).channel(FieldId::Reference), None);
    assert!(form(&t).keys_hint().contains("Space lists them"));
    t.type_key("Space", " ");
    let l = form(&t).list.clone().expect("list");
    assert!(l.inputs);
    assert_eq!(l.cursor, 0);
    let second = l.rows[1].channel;
    t.key("Down");
    t.key("Enter");
    assert!(form(&t).list.is_none());
    assert_eq!(form(&t).channel(FieldId::Reference), second);
    // Open again: Esc closes the list only.
    t.type_key("Space", " ");
    assert!(form(&t).list.is_some());
    t.key("Escape");
    assert!(form(&t).list.is_none());
    assert_eq!(form(&t).channel(FieldId::Reference), second);
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);
}

/// In a text field Space is a space, and the keys cue does not say Space lists them.
#[test]
fn space_in_a_text_field_types() {
    let mut t = T::new();
    t.type_key("Shift+S", "S");
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no dialog");
    };
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::Name)
        .expect("name");
    f.focus_field(i);
    // A text field has no list.
    assert!(!form(&t).keys_hint().contains("Space lists them"));
    t.text("a");
    t.type_key("Space", " ");
    t.text("b");
    assert_eq!(form(&t).text(FieldId::Name), "a b");
    assert!(form(&t).list.is_none());
}

/// A new sweep plays on the first of the app's stimulus outputs (the S roles of Inputs &
/// outputs) alone: a second would play the same sweep unseen.
#[test]
fn a_new_sweep_plays_on_the_first_stimulus_output() {
    let mut t = T::new();
    t.st.rig.stimulus.outputs = vec![1];
    t.type_key("Shift+S", "S");
    assert_eq!(form(&t).sweep_outputs(), [1]);
    t.key("Escape");
    t.st.rig.stimulus.outputs = vec![0, 1];
    t.type_key("Shift+S", "S");
    assert_eq!(form(&t).sweep_outputs(), [0]);
}

/// On JACK ←/→ on an output row steps only over the outputs connected at open (stimulus
/// and loopback); `none` stays a step, and an unconnected output stays in the list.
#[test]
fn arrows_on_an_output_row_skip_outputs_not_connected_at_open() {
    let mut t = T::new();
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.backend = ac2_proto::model::BackendKind::Jack;
            o.config.output_channels = 6;
            o.config.stimulus_outputs = vec![4, 5];
            o.config.loopback = None;
        }
    });
    t.st.rig.stimulus.outputs = vec![4, 5];
    t.type_key("Shift+S", "S");
    assert_eq!(form(&t).sweep_outputs(), [4]);
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no dialog");
    };
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::MoreOutput(2))
        .expect("Output 2");
    f.focus_field(i);
    t.key("ArrowRight");
    assert_eq!(form(&t).sweep_outputs(), [4, 5]);
    // ← from out 6 skips out 1–4 (out 5 is taken by Output) and lands on none.
    t.key("ArrowLeft");
    assert_eq!(form(&t).sweep_outputs(), [4]);
    // On Output itself ← stops at out 5: out 1–4 are not stepped onto.
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no dialog");
    };
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::Output)
        .expect("Output");
    f.focus_field(i);
    t.key("ArrowLeft");
    assert_eq!(form(&t).sweep_outputs(), [4]);
    let listed: Vec<Option<u16>> = form(&t)
        .channel_options(i)
        .expect("options")
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert!(listed.contains(&Some(0)));
}

/// The list says which outputs another row plays on, and a pick that takes one from there
/// says what moved; a pick that moves nothing says nothing.
#[test]
fn an_output_taken_from_another_row_is_marked_and_said() {
    let mut t = T::new();
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.config.output_channels = 6;
            o.config.loopback = None;
        }
    });
    t.st.rig.stimulus.outputs = vec![4];
    t.type_key("Shift+S", "S");
    let at = |t: &T, id| form(t).fields.iter().position(|x| x.id == id).expect("row");
    let pick = |t: &mut T, id, c: u16| {
        let i = at(t, id);
        t.st.apply(Msg::Form(FormMsg::List(i)), &t.keys);
        let l = form(t).list.clone().expect("list");
        let row = l
            .rows
            .iter()
            .position(|r| r.channel == Some(c))
            .expect("listed");
        t.st.apply(Msg::Form(FormMsg::ListPick(row)), &t.keys);
        l.rows.into_iter().map(|r| r.name).collect::<Vec<_>>()
    };
    let said = |t: &T| -> Vec<String> { t.st.toasts.list.iter().map(|x| x.text.clone()).collect() };
    let before = said(&t);
    pick(&mut t, FieldId::MoreOutput(2), 5);
    assert_eq!(form(&t).sweep_outputs(), [4, 5]);
    assert_eq!(said(&t), before, "nothing moved");
    let names = pick(&mut t, FieldId::Output, 5);
    assert_eq!(names[4..], ["out 5", "out 6 · on Output 2"]);
    assert_eq!(form(&t).sweep_outputs(), [5, 4]);
    assert_eq!(
        said(&t).last().map(String::as_str),
        Some("out 6 moved from Output 2 to Output; out 5 is on Output 2 now")
    );
    // Onto the empty row: it closes up behind, no row takes anything in exchange.
    pick(&mut t, FieldId::MoreOutput(3), 5);
    assert_eq!(form(&t).sweep_outputs(), [4, 5]);
    assert_eq!(
        said(&t).last().map(String::as_str),
        Some("out 6 moved from Output to Output 2")
    );
    // The last output onto the empty row under it: it stays, and the pick says why nothing
    // changed.
    pick(&mut t, FieldId::MoreOutput(3), 5);
    assert_eq!(form(&t).sweep_outputs(), [4, 5]);
    assert_eq!(
        said(&t).last().map(String::as_str),
        Some("out 6 is already on Output 2")
    );
}

/// A new transfer's proposed name follows the measurement input picked, by key or from the
/// list, until the operator types a name of their own.
#[test]
fn a_new_transfers_name_follows_its_input_until_typed() {
    let mut t = T::new();
    t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    assert_eq!(form(&t).text(FieldId::Name), "Reference → Input 2");
    let at = |t: &T, id| {
        form(t)
            .fields
            .iter()
            .position(|x| x.id == id)
            .expect("field")
    };
    let m = at(&t, FieldId::Measurement);
    t.st.apply(Msg::Form(FormMsg::Cycle(m, -1)), &t.keys);
    assert_eq!(form(&t).channel(FieldId::Measurement), Some(0));
    assert_eq!(form(&t).text(FieldId::Name), "Reference → Input 1");
    t.st.apply(Msg::Form(FormMsg::List(m)), &t.keys);
    let row = form(&t)
        .list
        .as_ref()
        .and_then(|l| l.rows.iter().position(|r| r.channel == Some(1)))
        .expect("input 2 listed");
    t.st.apply(Msg::Form(FormMsg::ListPick(row)), &t.keys);
    assert_eq!(form(&t).channel(FieldId::Measurement), Some(1));
    assert_eq!(form(&t).text(FieldId::Name), "Reference → Input 2");

    let n = at(&t, FieldId::Name);
    t.st.apply(Msg::Form(FormMsg::Focus(n)), &t.keys);
    t.text("FOH");
    t.st.apply(Msg::Form(FormMsg::Cycle(m, -1)), &t.keys);
    assert_eq!(form(&t).channel(FieldId::Measurement), Some(0));
    assert_eq!(form(&t).text(FieldId::Name), "FOH");
}

/// A dialog's lists name an input of a named pair by the pair and its side, a spare input
/// with no mic as spare, and an output as the stimulus bar does (the rig's label, else
/// `out N`), never by the backend's port.
#[test]
fn the_dialog_lists_name_pairs_spares_and_outputs_as_the_bar_does() {
    let mut t = T::fresh();
    let mut s = daemon_state();
    let open = s.stream.open.as_mut().expect("stream");
    open.config.input_channels = vec![0, 1, 2, 3, 10];
    open.config.output_channels = 6;
    open.spare_ports = vec![ac2_proto::model::SparePort {
        input: 10,
        port: "ac2:in_11".into(),
    }];
    s.pairs = vec![ac2_proto::model::Pair {
        left: 2,
        right: 3,
        name: Some("Ref".into()),
    }];
    s.outputs = vec![ac2_proto::model::OutputSetup {
        channel: 0,
        label: Some("Main L".into()),
    }];
    t.connect(s);
    let inputs: Vec<String> =
        t.st.stream_input_names()
            .into_iter()
            .map(|(_, n)| n)
            .collect();
    assert_eq!(&inputs[2..], ["3 · Ref L", "4 · Ref R", "11 · Input 11"]);
    let outputs: Vec<String> =
        t.st.stream_output_names()
            .into_iter()
            .map(|(_, n)| n)
            .collect();
    assert_eq!(outputs[0], "Main L");
    assert_eq!(outputs[5], "out 6");
    // The transfer dialog's hints: a line-level path has no mic.
    t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    let hints: Vec<&str> = form(&t)
        .fields
        .iter()
        .filter(|f| matches!(f.id, FieldId::Reference | FieldId::Measurement))
        .map(|f| f.hint.as_str())
        .collect();
    assert_eq!(hints, ["the reference", "the measured input"]);
}

/// Every dialog and list has the stream's inputs in one order, whatever order the stream was
/// opened with: the device's by number, the outputs opened as sources, then the other rigs'
/// inputs as the stream lists them, as on the Audio I/O page.
#[test]
fn every_dialog_lists_the_inputs_in_one_order() {
    use ac2_proto::model::{OUT_BASE, REMOTE_BASE, RemoteInput};
    let mut t = T::new();
    let remote = |slot: u16| RemoteInput {
        slot,
        rig: ac2_proto::units::RigId(7),
        rig_name: "pupu".into(),
        channel: slot,
    };
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.remote_inputs = vec![remote(3), remote(1)];
        c.input_channels = vec![REMOTE_BASE + 1, 1, OUT_BASE + 1, REMOTE_BASE + 3, 0];
        c.output_channels = 2;
        c.loopback = None;
    });
    let want = [0, 1, OUT_BASE + 1, REMOTE_BASE + 3, REMOTE_BASE + 1];
    let listed: Vec<u16> = t.st.stream_inputs().iter().map(|r| r.channel).collect();
    assert_eq!(listed, want, "the Inputs list");
    for (new, field) in [
        (CommandId::SweepNew, FieldId::Reference),
        (CommandId::NewTransfer, FieldId::Reference),
        (CommandId::NewSpectrum, FieldId::Input),
        (CommandId::NewSpl, FieldId::Input),
    ] {
        t.st.apply(Msg::Command(new), &t.keys);
        let Overlay::Form(f) = &t.st.overlay else {
            panic!("{new:?}: no dialog");
        };
        let i = f.fields.iter().position(|x| x.id == field).expect("field");
        let options = f.channel_options(i).expect("a channel field");
        let options: Vec<u16> = options.into_iter().filter_map(|(c, _)| c).collect();
        assert_eq!(options, want, "{new:?}");
        t.key("Escape");
    }
    let s = t.st.daemon().expect("connected");
    let cal: Vec<u16> = crate::cal_view::lines(s)
        .iter()
        .filter_map(|l| match l {
            crate::cal_view::CalLine::Input(c) => Some(*c),
            _ => None,
        })
        .collect();
    assert_eq!(
        cal,
        [0, 1, REMOTE_BASE + 3, REMOTE_BASE + 1],
        "Settings › Calibration"
    );
}
