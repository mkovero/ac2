//! Reducer tests of the first-start audio setup and of devices playing on another output.

use super::*;

/// A fresh start on a daemon with no audio I/O lands on the Sessions dialog, once: its
/// New leads to the audio setup; Esc leaves a calm empty app naming the Sessions key. A
/// daemon with audio open (a rig, the kiosk) opens nothing.
#[test]
fn a_daemon_without_audio_opens_the_sessions_dialog_once() {
    let mut t = T::disconnected();
    t.st.rig.due.open_session_when_empty = true;
    connected_to(&mut t, "local daemon");
    let r = t.conn(mirror(no_stream_state()));
    assert!(r.iter().any(|x| matches!(x, Request::SessionList)), "{r:?}");
    assert!(t.st.sessions_dialog().is_some(), "{:?}", t.st.overlay);
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);
    // Only once: the operator closed it.
    t.conn(mirror(no_stream_state()));
    assert_eq!(t.st.overlay, Overlay::None);
    let hint =
        t.st.empty_hint(t.pane(PaneKind::Transfer), &t.keys)
            .expect("hint");
    assert_eq!(hint.text, "No session open — Alt+S, then New session");

    // A daemon that already has a stream: no dialog; its input meters and the channel
    // names for them.
    let mut t = T::disconnected();
    t.st.rig.due.open_session_when_empty = true;
    connected_to(&mut t, "local daemon");
    let r = t.conn(mirror(daemon_state()));
    assert!(
        matches!(r.as_slice(), [Request::Meters(true), Request::Devices]),
        "{r:?}"
    );
    assert_eq!(t.st.overlay, Overlay::None);
    assert!(!t.st.rig.due.open_session_when_empty);
}

/// A session kept from before (an autosave restored, measurements listed, its audio not
/// reopened) is no fresh start: nothing opens at connect, and a command needing the audio
/// opens the audio setup, not the Sessions dialog whose New would discard the session.
#[test]
fn a_kept_session_without_audio_opens_no_sessions_dialog() {
    let mut t = T::disconnected();
    t.st.rig.due.open_session_when_empty = true;
    connected_to(&mut t, "local daemon");
    let mut kept = daemon_state();
    kept.stream.open = None;
    t.conn(mirror(kept));
    assert_eq!(t.st.overlay, Overlay::None);
    assert!(!t.st.rig.due.open_session_when_empty);
    t.key("Ctrl+M");
    assert!(t.st.sessions_dialog().is_none(), "{:?}", t.st.overlay);
    assert!(
        matches!(&t.st.overlay, Overlay::Settings(s) if s.page == crate::settings::Page::AudioIo && !s.new_session),
        "{:?}",
        t.st.overlay
    );
}

/// Connecting to another daemon while Settings is open lists that daemon's devices: the
/// Audio I/O page drops the last daemon's ports at once and asks the new one.
#[test]
fn another_daemon_lists_its_own_devices() {
    let mut t = T::disconnected();
    connected_to(&mut t, "pupu");
    t.conn(mirror(daemon_state()));
    t.key("Shift+O");
    t.conn(ConnEvent::Devices(Ok(real_backends())));
    assert!(dialog(&t).backends.is_some());
    assert!(t.st.rig.devices.is_some());

    let r = t.conn(ConnEvent::Connected {
        target: "local daemon".into(),
        server: "ac2d test".into(),
        client_id: ClientId("c1".into()),
        rig_id: RIG,
        name: "test rig".into(),
    });
    assert!(r.iter().any(|x| matches!(x, Request::Devices)), "{r:?}");
    assert!(dialog(&t).backends.is_none());
    assert!(t.st.rig.devices.is_none());
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(dialog(&t).backend_kind(), Some(BackendKind::Fake));

    // Without Settings open, the inputs' channel names are asked of the new daemon too.
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);
    let r = t.conn(ConnEvent::Connected {
        target: "pupu".into(),
        server: "ac2d test".into(),
        client_id: ClientId("c1".into()),
        rig_id: RIG,
        name: "test rig".into(),
    });
    assert!(r.iter().any(|x| matches!(x, Request::Devices)), "{r:?}");
    assert!(t.st.rig.devices.is_none());
}

/// Core Audio listing each direction as its own device: an output-only device
/// listed first and the system's default output, an input-only USB mic, and another
/// output-only device.
fn endpoint_backends() -> Vec<BackendInfo> {
    let mut b = backends(false);
    let base = b[0].devices[0].clone();
    let endpoint = |id: &str, input: bool, output: Option<bool>| DeviceInfo {
        backend: BackendKind::CoreAudio,
        id: DeviceId(id.into()),
        name: id.into(),
        input: base.input.clone().filter(|_| input),
        output: output.and_then(|default| {
            base.output.clone().map(|o| DirectionInfo {
                system_default: default,
                ..o
            })
        }),
        duplex_clock: ClockRelation::Unknown,
        ..base.clone()
    };
    b.push(BackendInfo {
        kind: BackendKind::CoreAudio,
        description: "Core Audio".into(),
        availability: Availability::Available,
        devices: vec![
            endpoint("Speakers", false, Some(true)),
            endpoint("USB mic", true, None),
            endpoint("Interface out", false, Some(false)),
        ],
    });
    b
}

/// An input device without outputs plays on the system's default output; ←/→ on the
/// Output row choose another output device, whose rows the Audio I/O page shows;
/// the stream opens with both devices, the loopback detection plays on the output device,
/// and the choice is remembered for the input device.
#[test]
fn an_input_only_device_plays_on_another_output_device() {
    use crate::stream_dialog::OutputDevice;
    let mut t = T::new();
    let r = open_dialog(&mut t, endpoint_backends());
    let d = dialog(&t);
    // The output-only endpoint is never the input device.
    assert_eq!(d.device_info().map(|x| x.name.as_str()), Some("USB mic"));
    assert_eq!(previewed(&r), Some(&DeviceId("USB mic".into())));
    assert_eq!(d.out_device, OutputDevice::Other(0));
    assert_eq!(d.output_info().map(|x| x.name.as_str()), Some("Speakers"));
    assert_eq!(d.output_choices().len(), 2, "no same-as-input choice");
    assert_eq!(d.outputs.len(), 2);
    assert!(
        d.clock_note()
            .is_some_and(|n| n.starts_with("Output plays on Speakers, another device")),
        "{:?}",
        d.clock_note()
    );
    // → on the Output row: the other output device; → again stays at the end; the input
    // device's preview is untouched.
    focus(&mut t, Row::OutputDevice);
    let r = t.key("Right");
    assert_eq!(previewed(&r), None, "{r:?}");
    assert_eq!(
        dialog(&t).output_info().map(|x| x.name.as_str()),
        Some("Interface out")
    );
    t.key("Right");
    assert_eq!(dialog(&t).out_device, OutputDevice::Other(2));
    t.key("Left");
    assert_eq!(dialog(&t).out_device, OutputDevice::Other(0));
    // ← on the input row never lands on an output-only endpoint.
    focus(&mut t, Row::Device);
    t.key("Left");
    assert_eq!(
        dialog(&t).device_info().map(|x| x.name.as_str()),
        Some("USB mic")
    );

    // The stimulus on output 1 of the output device, and a loopback detection over both.
    focus(&mut t, Row::Output(0));
    t.key("S");
    assert!(dialog(&t).outputs[0].stimulus);
    t.type_key("D", "d");
    t.text("-30");
    let r = t.key("Enter");
    let req = r
        .iter()
        .find_map(|x| match x {
            Request::DetectLoopback(d) => Some(d.clone()),
            _ => None,
        })
        .expect("detect");
    assert_eq!(req.device, DeviceId("USB mic".into()));
    assert_eq!(req.output_device, DeviceId("Speakers".into()));
    let mut det = crate::state::tests::recorded::detection();
    det.input_device = req.device.clone();
    det.output_device = req.output_device.clone();
    t.conn(ConnEvent::LoopbackDetected(Ok(det)));
    assert!(dialog(&t).inputs[0].reference);

    let r = t.key("Enter");
    let (config, _) = opened(&r).expect("stream.open");
    assert_eq!(
        config.input_device,
        DeviceSelector::Id {
            id: DeviceId("USB mic".into())
        }
    );
    assert_eq!(
        config.output_device,
        DeviceSelector::Id {
            id: DeviceId("Speakers".into())
        }
    );
    assert_eq!(config.output_channels, 2);
    assert_eq!(config.loopback.map(|l| l.output), Some(0));
    assert_eq!(config.stimulus_outputs, [0], "the S-marked output is sent");
    let roles =
        t.st.prefs
            .sessions
            .get(&(RIG, "coreaudio/USB mic".into()))
            .expect("remembered");
    assert_eq!(roles.output_device.as_deref(), Some("Speakers"));
    // The stimulus outputs belong to the device that plays them.
    assert_eq!(t.st.prefs.outputs_for(RIG, "Speakers"), Some(&[0][..]));

    // Remembered: the next dialog comes back with the same output device.
    t.key("Escape");
    open_dialog(&mut t, endpoint_backends());
    assert_eq!(
        dialog(&t).output_info().map(|x| x.name.as_str()),
        Some("Speakers")
    );
    assert!(dialog(&t).outputs[0].stimulus);
}

/// A device with both directions (JACK, the simulated rig) plays on itself: the Output row
/// offers only that, and the stream names the one device both ways.
#[test]
fn a_duplex_device_plays_on_itself() {
    use crate::stream_dialog::OutputDevice;
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    assert_eq!(dialog(&t).out_device, OutputDevice::SameAsInput);
    assert_eq!(dialog(&t).output_choices(), vec![OutputDevice::SameAsInput]);
    assert_eq!(dialog(&t).clock_note(), None);
    focus(&mut t, Row::OutputDevice);
    t.key("Right");
    assert_eq!(dialog(&t).out_device, OutputDevice::SameAsInput);
    let r = t.key("Enter");
    let (config, _) = opened(&r).expect("stream.open");
    assert_eq!(config.input_device, config.output_device);
}

/// An ASIO device: its clock sources are listed with the one in use marked, and P opens its
/// driver's control panel on the daemon; a device of another backend has neither.
#[test]
fn an_asio_device_lists_its_clocks_and_p_opens_its_driver_panel() {
    let b = backends(false);
    let mut dev = b[0].devices[0].clone();
    dev.backend = BackendKind::Asio;
    dev.id = DeviceId("Fireface USB".into());
    dev.name = "Fireface USB".into();
    dev.clock_sources = vec![
        ClockSource {
            name: "Internal".into(),
            current: true,
        },
        ClockSource {
            name: "Word Clock".into(),
            current: false,
        },
    ];
    let asio = BackendInfo {
        kind: BackendKind::Asio,
        description: "ASIO".into(),
        availability: Availability::Available,
        devices: vec![dev],
    };
    let mut t = T::new();
    open_dialog(&mut t, vec![asio]);
    assert_eq!(
        dialog(&t).clock_sources_text().as_deref(),
        Some("Internal (in use) · Word Clock")
    );
    focus(&mut t, Row::Device);
    let r = t.type_key("P", "p");
    let calls: Vec<_> = r
        .iter()
        .filter_map(|r| match r {
            Request::Call { what, cmd } => Some((what.as_str(), cmd)),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            calls.as_slice(),
            [(what, Command::StreamControlPanel { backend: BackendKind::Asio, device })]
                if device.0 == "Fireface USB" && *what == "driver control panel of Fireface USB"
        ),
        "{r:?}"
    );

    let mut t = T::new();
    open_dialog(&mut t, backends(false));
    assert_eq!(dialog(&t).clock_sources_text(), None);
    focus(&mut t, Row::Device);
    let r = t.type_key("P", "p");
    assert!(
        !r.iter().any(|r| matches!(r, Request::Call { .. })),
        "{r:?}"
    );
}

/// A Core Audio device: P brings up Audio MIDI Setup on the daemon's host.
#[test]
fn p_on_a_core_audio_device_opens_audio_midi_setup() {
    let b = backends(false);
    let mut dev = b[0].devices[0].clone();
    dev.backend = BackendKind::CoreAudio;
    dev.id = DeviceId("coreaudio:BlackHole2ch_UID".into());
    let ca = BackendInfo {
        kind: BackendKind::CoreAudio,
        description: "Core Audio".into(),
        availability: Availability::Available,
        devices: vec![dev],
    };
    let mut t = T::new();
    open_dialog(&mut t, vec![ca]);
    assert_eq!(
        crate::stream_dialog::panel_label(BackendKind::CoreAudio).0,
        "Audio MIDI Setup… (P)"
    );
    focus(&mut t, Row::Device);
    let r = t.type_key("P", "p");
    assert!(
        r.iter().any(|r| matches!(r,
            Request::Call { what, cmd: Command::StreamControlPanel { backend: BackendKind::CoreAudio, device } }
                if device.0 == "coreaudio:BlackHole2ch_UID"
                    && what == "Audio MIDI Setup for coreaudio:BlackHole2ch_UID")),
        "{r:?}"
    );
}

/// One USB mic and nothing else: no outputs, no reference. It opens capture-only, the mic
/// in the stream, no loopback and no output channels.
#[test]
fn a_lone_usb_mic_opens_without_reference_or_outputs() {
    let mut t = T::new();
    let mut b = backends(false);
    let dev = &mut b[0].devices[0];
    dev.output = None;
    if let Some(i) = dev.input.as_mut() {
        i.max_channels = 1;
    }
    open_dialog(&mut t, b);
    assert_eq!(dialog(&t).inputs.len(), 1);
    focus(&mut t, Row::Input(0));
    if dialog(&t).inputs[0].reference {
        t.key("R");
    }
    t.key("M");
    let d = dialog(&t);
    assert!(!d.inputs[0].reference);
    assert!(d.inputs[0].in_stream);
    assert_eq!(d.inputs[0].kind_pref(), KindPref::Mic);
    let r = t.key("Enter");
    let (config, inputs) = opened(&r).unwrap_or_else(|| panic!("{:?}", dialog(&t).error));
    assert_eq!(config.input_channels, vec![0]);
    assert_eq!(config.output_channels, 0);
    assert_eq!(config.loopback, None);
    assert!(matches!(inputs[0].kind, InputKind::Mic { .. }));
}

/// Settings shows the devices listed before at once and asks the daemon again; an answer
/// that lists the chosen device as it was keeps the rows the operator ticked meanwhile,
/// while one whose device changed rebuilds them from the device.
#[test]
fn a_device_list_answer_after_an_edit_keeps_the_edit() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    t.key("Escape");
    let r = t.type_key("Shift+O", "O");
    assert!(r.iter().any(|x| matches!(x, Request::Devices)), "{r:?}");
    assert!(
        dialog(&t).device_info().is_some(),
        "the listed devices at once"
    );
    focus(&mut t, Row::Input(2));
    t.key("Space");
    t.key("M");
    let ticked = |t: &T| {
        let r = &dialog(t).inputs[2];
        r.in_stream && r.is_mic()
    };
    assert!(ticked(&t), "{:?}", dialog(&t).inputs[2]);

    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert!(ticked(&t), "{:?}", dialog(&t).inputs[2]);
    assert_eq!(dialog(&t).focus, Row::Input(2));

    // The device's channels changed meanwhile: its rows are built anew.
    t.conn(ConnEvent::Devices(Ok(backends(false))));
    assert_eq!(dialog(&t).inputs[2].device_name, None);
    assert!(!ticked(&t), "{:?}", dialog(&t).inputs[2]);
}
