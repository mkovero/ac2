//! Reducer tests of outputs opened as sources: O on an output row of the Audio I/O page marks
//! it, Enter opens the stream capturing it as input `out N`, and the measurement dialogs offer
//! it (and another rig's output taken as a remote input) by that name.

use super::*;
use crate::forms::FieldId;
use ac2_proto::model::{OUT_BASE, REMOTE_BASE, RemoteInput};

#[test]
fn o_marks_an_output_as_a_source_and_enter_opens_it() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    focus(&mut t, Row::Output(1));
    t.type_key("O", "o");
    let d = dialog(&t);
    assert!(d.outputs[1].source && !d.outputs[0].source);
    assert_eq!(d.out_count, 2, "a source is an output of the stream");
    assert!(crate::stream_dialog::source_tip(1).contains("as input out 2"));
    assert!(
        crate::settings::Page::AudioIo
            .keys()
            .contains("O output as a source")
    );

    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    assert!(c.input_channels.contains(&(OUT_BASE + 1)), "{c:?}");
    assert!(c.output_channels >= 2);
}

#[test]
fn a_source_leaves_with_its_output_and_o_on_an_input_says_what_it_marks() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    focus(&mut t, Row::Output(1));
    t.type_key("O", "o");
    // Space on the row takes the output, and so its source, out of the stream.
    t.type_key("Space", " ");
    let d = dialog(&t);
    assert_eq!(d.out_count, 1);
    assert!(!d.outputs[1].source);
    focus(&mut t, Row::Input(0));
    t.type_key("O", "o");
    let d = dialog(&t);
    assert!(
        d.notice
            .as_deref()
            .is_some_and(|n| n.starts_with("O marks an output as a source")),
        "{:?}",
        d.notice
    );
    assert!(d.outputs.iter().all(|o| !o.source));
}

/// A stream with this rig's output 2 and ketunkolo's output 5 as sources.
fn with_sources() -> State {
    let mut s = daemon_state();
    let open = s.stream.open.as_mut().expect("stream");
    open.backend = BackendKind::Fake;
    open.config.input_channels = vec![0, 1, OUT_BASE + 1, REMOTE_BASE];
    open.config.remote_inputs = vec![RemoteInput {
        slot: 0,
        rig: ac2_proto::units::RigId(7),
        rig_name: "ketunkolo".into(),
        channel: OUT_BASE + 4,
    }];
    s
}

#[test]
fn the_dialog_over_the_stream_shows_its_sources() {
    let mut t = T::new();
    t.conn(mirror(with_sources()));
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let d = dialog(&t);
    assert!(
        d.outputs[1].source && !d.outputs[0].source,
        "{:?}",
        d.outputs
    );
    // Enter keeps it, after the device inputs and before the remote input.
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    assert_eq!(
        &c.input_channels[c.input_channels.len() - 2..],
        [OUT_BASE + 1, REMOTE_BASE]
    );
}

#[test]
fn an_output_source_is_named_by_its_output_and_picked_as_a_reference() {
    let mut t = T::fresh();
    t.connect(with_sources());
    let names: Vec<(u16, String)> = t.st.stream_input_names();
    assert!(names.contains(&(OUT_BASE + 1, "out 2".into())), "{names:?}");
    assert!(
        names.contains(&(REMOTE_BASE, "ketunkolo out 5".into())),
        "{names:?}"
    );
    let rows = t.st.stream_inputs();
    let row = rows
        .iter()
        .find(|r| r.channel == OUT_BASE + 1)
        .expect("out 2 in the Inputs list");
    assert_eq!(row.label, "out 2 · digital");

    t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    let at = form(&t)
        .fields
        .iter()
        .position(|x| x.id == FieldId::Reference)
        .expect("reference field");
    t.st.apply(Msg::Form(FormMsg::List(at)), &t.keys);
    let listed: Vec<String> = form(&t)
        .list
        .as_ref()
        .expect("list")
        .rows
        .iter()
        .map(|r| r.name.clone())
        .collect();
    assert!(listed.iter().any(|r| r == "ketunkolo out 5"), "{listed:?}");
    let pick = form(&t)
        .list
        .as_ref()
        .and_then(|l| l.rows.iter().position(|r| r.channel == Some(OUT_BASE + 1)))
        .expect("out 2 listed");
    assert_eq!(listed[pick], "out 2");
    t.st.apply(Msg::Form(FormMsg::ListPick(pick)), &t.keys);
    assert_eq!(form(&t).channel(FieldId::Reference), Some(OUT_BASE + 1));
    let r = t.key("Enter");
    match created(&r).map(|c| &c.kind) {
        Some(MeasKind::Transfer { config }) => {
            assert_eq!(config.reference_input, OUT_BASE + 1);
        }
        other => panic!("no transfer created: {other:?}"),
    }
}
