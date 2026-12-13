//! Reducer tests of the enabled outputs on the Audio I/O page: Enter opens with the set the
//! daemon has now, not the one the dialog opened over; a stream on the same backend and
//! output device keeps the set, one on another enables the outputs marked S.

use super::*;

/// The daemon's state with its stream open on `backend`, device `fake:loop`, outputs
/// `enabled` of two enabled.
fn open_on(backend: BackendKind, enabled: Vec<u16>) -> State {
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.backend = backend;
        o.config.enabled_outputs = enabled;
    }
    s
}

/// The dialog over state `s`, the device list arrived.
fn dialog_over(t: &mut T, s: State) {
    t.conn(mirror(s));
    t.st.apply(Msg::Command(CommandId::OpenStream), &t.keys);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
}

fn enter_enabled(t: &mut T) -> Vec<u16> {
    let r = t.st.apply(Msg::Stream(StreamMsg::Submit), &t.keys);
    opened(&r).expect("stream.open").0.enabled_outputs.clone()
}

/// Output `output` marked S (as it may be already).
fn mark_s(t: &mut T, output: usize) {
    if dialog(t).outputs[output].stimulus {
        return;
    }
    t.st.apply(
        Msg::Stream(StreamMsg::Role(Row::Output(output), RoleKey::Stimulus)),
        &t.keys,
    );
    assert!(dialog(t).outputs[output].stimulus);
}

#[test]
fn enter_opens_with_the_set_as_e_left_it() {
    let mut t = T::new();
    dialog_over(&mut t, open_on(BackendKind::Fake, vec![0, 1]));
    focus(&mut t, Row::Output(1));
    let r = t.type_key("E", "e");
    assert!(
        r.iter().any(|x| matches!(
            x,
            Request::Call {
                cmd: Command::StreamOutputEnable {
                    output: 1,
                    enabled: false
                },
                ..
            }
        )),
        "{r:?}"
    );
    // The daemon's answer arrives as the dialog stays up.
    t.conn(mirror(open_on(BackendKind::Fake, vec![0])));
    assert_eq!(enter_enabled(&mut t), [0], "output 2 stays disabled");
}

#[test]
fn enter_opens_with_the_set_another_client_left() {
    let mut t = T::new();
    dialog_over(&mut t, open_on(BackendKind::Fake, vec![0]));
    t.conn(mirror(open_on(BackendKind::Fake, vec![0, 1])));
    assert_eq!(enter_enabled(&mut t), [0, 1]);
}

/// Same backend and output device: the set stays, and an output newly marked S is not
/// enabled by the mark, which the page says.
#[test]
fn the_same_device_keeps_its_set_and_says_a_new_s_mark_enables_nothing() {
    let mut t = T::new();
    dialog_over(&mut t, open_on(BackendKind::Fake, vec![0]));
    assert_eq!(dialog(&t).enable_note(), None);
    mark_s(&mut t, 1);
    let note = dialog(&t).enable_note().expect("a note");
    assert!(
        note.starts_with("Output 2 is marked S but stays disabled"),
        "{note}"
    );
    assert_eq!(enter_enabled(&mut t), [0]);
}

/// The loopback's output marked S is not said to stay disabled: naming the loopback enables
/// it, so the daemon enables it on Enter, and the page says so.
#[test]
fn the_loopback_output_disabled_here_is_said_to_be_enabled() {
    let mut t = T::new();
    dialog_over(&mut t, open_on(BackendKind::Fake, vec![1]));
    let reference = dialog(&t)
        .inputs
        .iter()
        .position(|r| r.in_stream)
        .expect("an input in the stream");
    t.st.apply(
        Msg::Stream(StreamMsg::Role(Row::Input(reference), RoleKey::Reference)),
        &t.keys,
    );
    assert!(dialog(&t).inputs[reference].reference);
    mark_s(&mut t, 0);
    assert_eq!(
        dialog(&t).enable_note().as_deref(),
        Some("The loopback's output 1 will be enabled: it carries the reference."),
        "output 1 is the loopback's"
    );
    let r = t.st.apply(Msg::Stream(StreamMsg::Submit), &t.keys);
    let cfg = opened(&r).expect("stream.open").0.clone();
    assert_eq!(cfg.loopback.map(|l| l.output), Some(0));
}

/// Another backend, though the device id reads the same: the outputs marked S are enabled.
#[test]
fn another_backend_enables_the_outputs_marked_s() {
    let mut t = T::new();
    dialog_over(&mut t, open_on(BackendKind::CoreAudio, vec![0]));
    mark_s(&mut t, 1);
    assert_eq!(dialog(&t).enable_note(), None);
    let want: Vec<u16> = dialog(&t)
        .outputs
        .iter()
        .filter(|o| o.stimulus)
        .map(|o| o.channel)
        .collect();
    assert!(want.contains(&1));
    assert_eq!(enter_enabled(&mut t), want);
}

/// No stream open: the rig's stored stream decides as the open one would; with none
/// stored, the outputs marked S are enabled.
#[test]
fn with_no_stream_open_the_stored_stream_decides() {
    let stored = |backend| {
        let mut s = no_stream_state();
        s.rig.resume_stream = Some(StreamConfig {
            backend: Some(backend),
            output_device: DeviceSelector::Id {
                id: DeviceId("fake:loop".into()),
            },
            output_channels: 2,
            enabled_outputs: vec![1],
            ..daemon_state().stream.open.expect("open").config
        });
        s
    };
    let mut t = T::new();
    dialog_over(&mut t, stored(BackendKind::Fake));
    mark_s(&mut t, 0);
    // Output 1 is the loopback's (an input is the reference), disabled in the stored set:
    // the daemon enables it on Enter, which the page says.
    assert!(dialog(&t).inputs.iter().any(|r| r.reference && r.in_stream));
    assert_eq!(
        dialog(&t).enable_note().as_deref(),
        Some("The loopback's output 1 will be enabled: it carries the reference.")
    );
    assert_eq!(enter_enabled(&mut t), [1], "the stored stream's set");

    let mut t = T::new();
    dialog_over(&mut t, stored(BackendKind::CoreAudio));
    mark_s(&mut t, 0);
    assert_eq!(enter_enabled(&mut t), [0], "another backend: the S marks");

    let mut t = T::new();
    dialog_over(&mut t, no_stream_state());
    mark_s(&mut t, 0);
    assert_eq!(enter_enabled(&mut t), [0], "nothing stored: the S marks");
}
