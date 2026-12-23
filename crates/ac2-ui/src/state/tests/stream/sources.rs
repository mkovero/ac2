//! Reducer tests of outputs as sources: an output marked S on the Audio I/O page is opened as
//! input `out N` too, and the measurement dialogs offer it (and another rig's output taken as
//! a remote input) by that name.

use super::*;
use crate::forms::FieldId;
use ac2_proto::model::{OUT_BASE, REMOTE_BASE, RemoteInput};

/// The sources of the stream Enter opens.
fn sources_on_enter(t: &mut T) -> Vec<u16> {
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    (c.input_channels.iter())
        .filter_map(|&c| ac2_proto::model::output_source(c))
        .collect()
}

/// The page over `s`, its device listed as `b`.
fn page_over(s: State, b: Vec<BackendInfo>) -> T {
    let mut t = T::new();
    t.conn(mirror(s));
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(b)));
    t
}

/// A stream on the simulated rig with `sources`, opened with `stimulus` as its stimulus
/// outputs, which are also the S marks remembered for the device.
fn stream_with(sources: &[u16], stimulus: &[u16]) -> State {
    let mut s = daemon_state();
    let open = s.stream.open.as_mut().expect("stream");
    open.backend = BackendKind::Fake;
    open.config.input_channels = vec![0, 1];
    (open.config.input_channels).extend(sources.iter().map(|n| OUT_BASE + n));
    open.config.stimulus_outputs = stimulus.to_vec();
    s
}

fn s_on(t: &mut T, output: usize) {
    focus(t, Row::Output(output));
    t.type_key("S", "s");
}

#[test]
fn a_stimulus_output_is_opened_as_a_source_the_loopbacks_too() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    let d = dialog(&t);
    assert!(d.outputs[0].stimulus && !d.outputs[1].stimulus);
    assert_eq!(d.sources_note(&[]), None, "no audio open: nothing changes");
    s_on(&mut t, 1);
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    assert_eq!(c.stimulus_outputs, [0, 1]);
    assert_eq!(c.loopback.map(|l| l.output), Some(0));
    assert_eq!(
        c.input_channels[c.input_channels.len() - 2..],
        [OUT_BASE, OUT_BASE + 1]
    );
}

#[test]
fn a_mark_on_open_audio_is_a_source_from_the_next_enter() {
    let mut t = page_over(stream_with(&[], &[]), backends(true));
    s_on(&mut t, 1);
    let d = dialog(&t);
    assert!(d.outputs[1].stimulus);
    assert_eq!(
        d.sources_note(&[]).as_deref(),
        Some("on Enter: out 2 becomes a source")
    );
    assert_eq!(sources_on_enter(&mut t), [1]);
}

#[test]
fn a_source_ends_with_its_mark_also_after_the_page_was_closed() {
    let s = stream_with(&[0, 1], &[0, 1]);
    let mut t = page_over(s, backends(true));
    s_on(&mut t, 0);
    s_on(&mut t, 1);
    assert_eq!(dialog(&t).sources_note(&[]), None);
    s_on(&mut t, 1);
    let ends = Some("on Enter: out 2 stops being a source");
    assert_eq!(dialog(&t).sources_note(&[]).as_deref(), ends);
    t.key("Escape");
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(dialog(&t).sources_note(&[]).as_deref(), ends);
    assert_eq!(sources_on_enter(&mut t), [0]);
}

/// Opened by the CLI or added by a session load: kept without a mark, and through S on and
/// off, while its output stays in the stream.
#[test]
fn a_source_no_mark_opened_is_kept_until_its_output_leaves() {
    let mut t = page_over(stream_with(&[1], &[]), backends(true));
    assert!(!dialog(&t).outputs[1].stimulus);
    s_on(&mut t, 1);
    s_on(&mut t, 1);
    assert_eq!(dialog(&t).sources(), [1]);
    assert_eq!(dialog(&t).sources_note(&[]), None);
    // Space on the row takes the output, and so its source, out of the stream.
    t.type_key("Space", " ");
    assert_eq!(dialog(&t).out_count, 1);
    assert_eq!(
        dialog(&t).sources_note(&[]).as_deref(),
        Some("on Enter: out 2 stops being a source")
    );
    assert_eq!(sources_on_enter(&mut t), [] as [u16; 0]);
}

#[test]
fn separate_callbacks_leave_a_stimulus_output_no_source() {
    let mut b = backends(true);
    b[0].devices[0].duplex_clock = ClockRelation::Unknown;
    let mut t = T::new();
    open_dialog(&mut t, b);
    let d = dialog(&t);
    assert!(d.outputs[0].stimulus);
    assert_eq!(
        d.stimulus_only_note().as_deref(),
        Some("out 1 stimulus only, not a source: inputs and outputs run on separate callbacks")
    );
    assert!(!d.stimulus_tip(0).contains("out 1"));
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    assert_eq!(c.stimulus_outputs, [0]);
    assert!(c.input_channels.iter().all(|c| *c < OUT_BASE), "{c:?}");
}

/// The page over a stream whose loopback runs out 1 to in 1, S since moved to out 2 alone.
fn stimulus_moved_off_the_loopback() -> T {
    let mut s = stream_with(&[0], &[0]);
    let open = s.stream.open.as_mut().expect("stream");
    open.config.loopback = Some(LoopbackRoute {
        output: 0,
        input: 0,
    });
    let mut t = page_over(s, backends(true));
    s_on(&mut t, 0);
    s_on(&mut t, 1);
    t.key("Escape");
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let marks: Vec<bool> = dialog(&t).outputs.iter().map(|o| o.stimulus).collect();
    assert_eq!(
        marks,
        [false, true],
        "the marks are where the stimulus plays"
    );
    t
}

fn loopback_on_enter(t: &mut T) -> Option<(u16, u16)> {
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    c.loopback.map(|l| (l.output, l.input))
}

/// The cable has not moved with the stimulus.
#[test]
fn the_loopback_keeps_its_output_when_the_stimulus_moves() {
    let mut t = stimulus_moved_off_the_loopback();
    let said = dialog(&t).reference_text();
    assert!(said.contains("(output 1) plays"), "{said}");
    assert!(!said.contains("Applies when"), "{said}");
    assert_eq!(loopback_on_enter(&mut t), Some((0, 0)));
}

/// With every S off the page does not promise that S moves a loopback it keeps.
#[test]
fn with_no_stimulus_output_a_known_loopback_names_what_changes_it() {
    let mut t = stimulus_moved_off_the_loopback();
    s_on(&mut t, 1);
    let said = dialog(&t).reference_text();
    assert!(said.contains("the loopback from output 1"), "{said}");
    assert!(said.contains("R off and on, or D"), "{said}");
    assert!(!said.contains("cable comes from"), "{said}");
    s_on(&mut t, 1);
    assert_eq!(loopback_on_enter(&mut t), Some((0, 0)));
}

#[test]
fn r_off_and_on_pairs_the_loopback_with_the_stimulus_output() {
    let mut t = stimulus_moved_off_the_loopback();
    focus(&mut t, Row::Input(0));
    t.type_key("R", "r");
    t.type_key("R", "r");
    let said = dialog(&t).reference_text();
    assert!(said.contains("(output 2) plays"), "{said}");
    assert_eq!(loopback_on_enter(&mut t), Some((1, 0)));
}

#[test]
fn a_detected_loopback_comes_from_the_output_that_played_the_burst() {
    let mut t = stimulus_moved_off_the_loopback();
    t.type_key("D", "d");
    t.text("-30");
    t.key("Enter");
    let mut det = crate::state::tests::recorded::detection();
    let d = dialog(&t);
    det.input_device = d.device_info().expect("device").id.clone();
    det.output_device = det.input_device.clone();
    det.output = 1;
    assert_eq!(det.loopback, Some(0));
    t.conn(ConnEvent::LoopbackDetected(Ok(det)));
    assert_eq!(loopback_on_enter(&mut t), Some((1, 0)));
}

/// A running measurement on a source Enter ends is named, one stopped or on another
/// channel is not.
#[test]
fn an_ending_source_names_who_reads_it() {
    let reads = |id, name, input| {
        let mut m = meas(id, name, transfer());
        if let MeasKind::Transfer { config } = &mut m.config.kind {
            config.reference_input = input;
        }
        m
    };
    let mut s = stream_with(&[0], &[0]);
    let mut stopped = reads(6, "TF 2", OUT_BASE);
    stopped.running = false;
    s.measurements = vec![reads(5, "TF 1", OUT_BASE), stopped, reads(7, "TF 3", 0)];
    let mut t = page_over(s, backends(true));
    // Another app opened it: here out 1 has no S, and with one it stays.
    s_on(&mut t, 0);
    assert_eq!(dialog(&t).sources_note(&t.st.measurements()), None);
    s_on(&mut t, 0);
    assert_eq!(
        dialog(&t).sources_note(&t.st.measurements()).as_deref(),
        Some("on Enter: out 1 stops being a source (TF 1 reads it)")
    );
}

#[test]
fn o_marks_nothing_and_the_page_names_s_alone() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    focus(&mut t, Row::Output(1));
    let before = dialog(&t).clone();
    t.type_key("O", "o");
    assert_eq!(dialog(&t), &before);
    let keys = crate::settings::Page::AudioIo.keys();
    assert!(keys.contains("S stimulus output, a source too"), "{keys}");
    assert!(!keys.contains("O output"), "{keys}");
    for o in [0, 99] {
        let tip = before.stimulus_tip(o);
        assert!(tip.contains(&format!("out {}", o + 1)), "{tip}");
        assert!(tip.chars().count() <= 80, "{tip}");
    }
}

/// A lone mic beside its stimulus output: a new measurement listens on the mic, never on
/// the output by default.
#[test]
fn a_new_measurement_never_starts_on_an_output() {
    let mut s = stream_with(&[0], &[0]);
    let open = s.stream.open.as_mut().expect("stream");
    open.config.input_channels = vec![1, OUT_BASE];
    let mut t = T::fresh();
    t.connect(s);
    t.st.apply(Msg::Command(CommandId::NewSpectrum), &t.keys);
    assert_eq!(form(&t).channel(FieldId::Input), Some(1));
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
    assert!(d.sources().contains(&1), "{:?}", d.outputs);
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

#[test]
fn the_calibrations_page_leaves_output_sources_out() {
    let lines = crate::cal_view::lines(&with_sources());
    use crate::cal_view::CalLine;
    assert!(lines.contains(&CalLine::Input(0)), "{lines:?}");
    assert!(!lines.contains(&CalLine::Input(OUT_BASE + 1)), "{lines:?}");
    assert!(!lines.contains(&CalLine::Input(REMOTE_BASE)), "{lines:?}");
}

/// The simulated rig's device with four outputs.
fn four_outputs() -> Vec<BackendInfo> {
    let mut b = backends(true);
    if let Some(o) = b[0].devices[0].output.as_mut() {
        o.max_channels = 4;
    }
    b
}

#[test]
fn s_above_the_output_count_raises_it() {
    let mut t = T::new();
    open_dialog(&mut t, four_outputs());
    assert_eq!(dialog(&t).out_count, 2);
    s_on(&mut t, 3);
    assert_eq!(dialog(&t).out_count, 4);
    let r = t.key("Enter");
    let (c, _) = opened(&r).expect("stream.open");
    assert_eq!(c.output_channels, 4);
    assert!(c.input_channels.contains(&(OUT_BASE + 3)), "{c:?}");
}

#[test]
fn remembered_roles_with_fewer_outputs_keep_the_streams_source() {
    let mut t = T::new();
    t.st.prefs.sessions.insert(
        (RIG, "fake/fake:loop".into()),
        crate::prefs::DeviceRoles {
            inputs: vec![0, 1],
            outputs: 2,
            spare_inputs: 0,
            reference: None,
            mics: vec![],
            stimulus: vec![],
            mic_names: Default::default(),
            kinds: Default::default(),
            pairs: Vec::new(),
            output_device: None,
        },
    );
    let mut s = daemon_state();
    let open = s.stream.open.as_mut().expect("stream");
    open.backend = BackendKind::Fake;
    open.config.output_channels = 4;
    open.config.input_channels = vec![0, 1, OUT_BASE + 3];
    t.conn(mirror(s));
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(four_outputs())));
    let d = dialog(&t);
    assert_eq!(d.sources(), [3], "{:?}", d.outputs);
    assert_eq!(d.out_count, 4, "the source stays an output of the stream");
}

#[test]
fn a_session_loads_output_source_notes_toast() {
    use ac2_proto::{SourceNotCaptured, Warning};
    let mut t = T::new();
    t.conn(mirror(with_sources()));
    t.st.prefs.warning_toasts = false;
    t.conn(ConnEvent::Warnings(vec![Warning::OutputSourceAdded {
        output: 1,
    }]));
    assert_eq!(t.last_toast(), "added out 2 as a source");
    t.conn(ConnEvent::Warnings(vec![
        Warning::OutputSourceNotCaptured {
            output: 2,
            why: SourceNotCaptured::NotAnOutput,
        },
    ]));
    assert_eq!(
        t.last_toast(),
        "out 3 not captured: not an output of the stream"
    );
    t.conn(ConnEvent::Warnings(vec![
        Warning::OutputSourceNotCaptured {
            output: 1,
            why: SourceNotCaptured::SeparateClocks,
        },
    ]));
    assert_eq!(
        t.last_toast(),
        "out 2 not captured: this device's inputs and outputs run on separate callbacks"
    );
}
