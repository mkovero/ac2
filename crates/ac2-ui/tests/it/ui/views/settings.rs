//! The rig monitor on a live rig.

use super::*;

/// The rig monitor's look: an SPL meter kept by the rig leads the tree under the Rig header
/// with its cue chip; the Rig monitor page shows the targets, monitor at start, the test
/// message, how sending fares and the rig's meters.
#[test]
fn rig_monitor_views() {
    if !have_gpu("rig_monitor_views") {
        return;
    }
    let _rig = Rig::scene("monitor");
    let mut h = harness(options());
    step_until(&mut h, "live frames", |a| live_with(a, 5));
    step_until(&mut h, "the Rig header", |a| {
        a.state.tree_rows().first().map(|r| r.name.as_str()) == Some("Rig")
    });
    h.event(Event::PointerGone);
    h.state_mut().state.toasts.list.clear();
    h.step();
    snapshot(&mut h, "tree_rig_group");
    h.state_mut().dispatch(ac2_ui::state::Msg::OpenRig);
    step_until(&mut h, "the Rig monitor page", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.page == ac2_ui::settings::Page::Rig)
    });
    h.state_mut().state.toasts.list.clear();
    h.step();
    snapshot(&mut h, "settings_rig");
}

/// The stimulus signal rows of the Audio I/O page, a sine chosen: the signal, its
/// frequency with the one played on a bin of the rig's spectrum, the bin row, each with its
/// hint, between the channels and the max level.
#[test]
fn audio_io_stimulus_signal_rows() {
    use ac2_scene::stimulus::SignalRow;
    use ac2_ui::state::{Msg, SettingsMsg};
    if !have_gpu("audio_io_stimulus_signal_rows") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    h.state_mut()
        .dispatch(Msg::Command(ac2_ui::keys::CommandId::AddRemoteInput));
    h.state_mut()
        .dispatch(Msg::Settings(SettingsMsg::Signal(SignalRow::Signal, 0)));
    step_until(&mut h, "the signal row", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.signal.focus == Some(SignalRow::Signal))
    });
    for _ in 0..3 {
        h.key_press(Key::ArrowRight);
    }
    step_until(&mut h, "a sine", |a| {
        a.state.rig.stimulus.generator == ac2_scene::stimulus::SignalKind::Sine
    });
    h.key_press(Key::ArrowDown);
    step_until(&mut h, "the frequency row", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.signal.focus == Some(SignalRow::Frequency))
    });
    h.state_mut().state.toasts.list.clear();
    h.step();
    snapshot(&mut h, "settings_stimulus_signal");
}

/// Where the Audio I/O page draws the rows every device has: the device rows, the rate, the
/// buffer and the row that adds another rig's input stay on their line whatever device is
/// chosen and whatever there is to say of it, and the list that row opens pushes neither
/// them nor the inputs down.
///
/// The accepted exception: the input and output rows are as many as the device has
/// channels, so what is below them (the reference, the stimulus, the levels) follows that
/// count. Nothing below the inputs is asked to hold its line here.
#[test]
fn audio_io_rows_every_device_has_are_drawn_on_one_line() {
    use ac2_proto::model::{Availability, BackendKind, ClockRelation, ClockSource, DeviceId};
    use ac2_ui::conn::ConnEvent;
    use ac2_ui::state::{Msg, StreamMsg};
    use ac2_ui::stream_dialog::Row;
    if !have_gpu("audio_io_rows_every_device_has_are_drawn_on_one_line") {
        return;
    }
    const CONSTANT: [&str; 6] = [
        "Backend",
        "Input device",
        "Output device",
        "Sample rate",
        "Buffer",
        "Add an input from another rig…",
    ];
    // One device after another: nothing to say of it; two clocks; no output; many channels.
    // Then a backend with a driver panel and named clock sources.
    let mut list = crate::recorded::backends();
    list[0].devices.truncate(1);
    let plain = list[0].devices[0].clone();
    let mut two_clocks = plain.clone();
    two_clocks.id = DeviceId("two clocks".into());
    two_clocks.name = "two clocks".into();
    two_clocks.duplex_clock = ClockRelation::Unknown;
    let mut input_only = plain.clone();
    input_only.id = DeviceId("input only".into());
    input_only.name = "input only".into();
    input_only.output = None;
    let mut big = plain.clone();
    big.id = DeviceId("big".into());
    big.name = "big".into();
    if let Some(i) = &mut big.input {
        i.max_channels = 32;
        i.channel_names = None;
    }
    list[0].devices.extend([two_clocks, input_only, big]);
    let mut asio = list[0].clone();
    asio.kind = BackendKind::Asio;
    asio.description = "ASIO".into();
    asio.devices.truncate(1);
    asio.devices[0].backend = BackendKind::Asio;
    asio.devices[0].clock_sources = vec![ClockSource {
        name: "Word Clock".into(),
        current: true,
    }];
    let mut absent = list[0].clone();
    absent.kind = BackendKind::Jack;
    absent.availability = Availability::Unavailable {
        reason: "JACK server not running".into(),
    };
    absent.devices.clear();
    list.extend([asio, absent]);

    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    h.state_mut()
        .dispatch(Msg::Command(ac2_ui::keys::CommandId::AddRemoteInput));
    h.key_press(Key::Escape);
    let rig = h.state().state.rig.id;
    h.state_mut()
        .dispatch(Msg::Conn(rig, Box::new(ConnEvent::Devices(Ok(list)))));
    step_until(&mut h, "the devices", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.remote.pick.is_none() && s.stream.backends.is_some())
    });
    let drawn = |h: &mut Harness<'_, App>| -> Vec<(String, f32)> {
        settle(h, 3);
        CONSTANT
            .iter()
            .map(|r| {
                let y = h
                    .get_all_by_label_contains(r)
                    .map(|n| n.rect().top())
                    .fold(f32::INFINITY, f32::min);
                ((*r).to_owned(), y)
            })
            .collect()
    };
    let first = drawn(&mut h);
    assert!(
        first.windows(2).all(|w| w[0].1 < w[1].1),
        "top to bottom: {first:?}"
    );
    let mut said = std::collections::BTreeSet::new();
    let mut moves = Vec::new();
    let mut step = |h: &mut Harness<'_, App>, row: Row, d: i32| {
        h.state_mut()
            .dispatch(Msg::Stream(StreamMsg::Cycle(row, d)));
        let at = drawn(h);
        let s = &h.state().state.overlay.settings().expect("the page").stream;
        said.extend(
            [
                s.clock_note().map(|_| "clock note"),
                s.clock_sources_text().map(|_| "clock source"),
                s.panel_target().map(|_| "driver panel"),
            ]
            .into_iter()
            .flatten(),
        );
        if at != first {
            moves.push(format!("{row:?} {d}: {at:?}, not {first:?}"));
        }
    };
    for _ in 0..4 {
        step(&mut h, Row::Device, 1);
        for _ in 0..4 {
            step(&mut h, Row::OutputDevice, 1);
        }
    }
    for d in [1, 1, -1, -1] {
        step(&mut h, Row::Backend, d);
    }
    assert_eq!(
        said.into_iter().collect::<Vec<_>>(),
        ["clock note", "clock source", "driver panel"],
        "the lines that come and go did"
    );
    assert!(moves.is_empty(), "rows moved:\n{}", moves.join("\n"));

    // The list of the row that adds another rig's input opens under the inputs, and pushes
    // nothing above it: every line as far below the page's first as it was.
    let mic = |h: &Harness<'_, App>| -> f32 {
        h.get_all_by_label_contains("Room mic")
            .map(|n| n.rect().top())
            .fold(f32::NEG_INFINITY, f32::max)
    };
    let lines = |h: &mut Harness<'_, App>| -> Vec<f32> {
        let mut y: Vec<f32> = drawn(h).iter().map(|(_, y)| *y).collect();
        y.push(mic(h));
        y.iter().map(|v| v - y[0]).collect()
    };
    let before = lines(&mut h);
    h.state_mut().dispatch(Msg::Stream(StreamMsg::AddRemote));
    assert_eq!(lines(&mut h), before);
    let list = h.get_by_label("↑↓ move · Enter takes the input · Esc closes");
    assert!(list.rect().top() > mic(&h));
}

/// The stimulus bar armed: a 997 Hz sine at −20 dBFS on out 1, the edge and badge amber.
#[test]
fn stimulus_bar_armed() {
    stimulus_bar(false, "stimulus_bar_armed");
}

/// The stimulus bar sounding: red, with its running time.
#[test]
fn stimulus_bar_firing() {
    stimulus_bar(true, "stimulus_bar_firing");
}

/// The bar as the daemon holds the generator, armed or `firing`.
fn stimulus_bar(firing: bool, name: &str) {
    use ac2_proto::model::{GeneratorSettings, Signal};
    use ac2_proto::units::{Dbfs, Hz};
    if !have_gpu(name) {
        return;
    }
    let rig = Rig::start();
    rig.set_generator(
        GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(997.0),
                on_bin: false,
            },
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
        firing,
    );
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    let bar = h.state().state.stim_bar();
    assert_eq!(bar.badge, if firing { "▶ FIRING" } else { "ARMED" });
    assert_eq!(bar.signal.text, "Sine");
    assert_eq!(bar.level.text, "−20.0 dBFS");
    h.state_mut().state.toasts.list.clear();
    // The running time counts from the first pass that saw it sound: pinned at 0:00.
    snapshot_when(
        &mut h,
        name,
        |a| {
            // As armed or fired here, the measurement the bar shows.
            let s = &mut a.state.rig.stimulus;
            s.phase = if firing {
                ac2_ui::state::StimPhase::Firing
            } else {
                ac2_ui::state::StimPhase::Armed
            };
            let now = a.state.now_s;
            if a.state.rig.stimulus.sounding_since.is_some() {
                a.state.rig.stimulus.sounding_since = Some(now);
            }
        },
        |a| !firing || a.state.stim_bar().running.as_deref() == Some("0:00"),
    );
}

/// The bar with two other generators playing or armed: a chip each with its ■ at the
/// right, the bar itself the focused measurement's, off.
#[test]
fn stimulus_bar_chips() {
    other_generators(1800.0, true, "stimulus_bar_chips");
}

/// The same on a bar too narrow for both chips: they collapse to one `+2`.
#[test]
fn stimulus_bar_more() {
    other_generators(900.0, false, "stimulus_bar_more");
}

/// Two other measurements' generators, one sounding, one armed, beside the focused one's
/// bar, `width` wide: each chip drawn whole when `whole`, else the one `+2`.
fn other_generators(width: f32, whole: bool, name: &str) {
    use egui_kittest::kittest::Queryable as _;
    if !have_gpu(name) {
        return;
    }
    let rig = Rig::start();
    rig.set_other_generators(&[true, false]);
    let mut h = harness(options());
    h.set_size(egui::vec2(width, 800.0));
    step_until(&mut h, "live frames", live);
    let bar = h.state().state.stim_bar();
    assert_eq!(bar.badge, "STIM OFF");
    assert_eq!(bar.gen_chips.len(), 2, "{:?}", bar.gen_chips);
    h.event(Event::PointerGone);
    h.state_mut().state.toasts.list.clear();
    settle(&mut h, 3);
    for c in &bar.gen_chips {
        assert_eq!(h.query_by_label(&c.text).is_some(), whole, "{}", c.text);
    }
    assert_eq!(h.query_by_label("+2").is_some(), !whole, "the +N chip");
    snapshot(&mut h, name);
}

/// *Paired rigs* in a window as narrow as a small rig screen: a row with a 25-character name
/// fits whole beside its state, and a name too long for the page is elided, never the state.
#[test]
fn connection_paired_rigs_long_names() {
    use ac2_proto::model::RigPeer;
    use ac2_proto::units::RigId;
    if !have_gpu("connection_paired_rigs_long_names") {
        return;
    }
    let peer = |rig: u64, name: &str| RigPeer {
        rig: RigId(rig),
        name: name.into(),
        ctrl: "tcp://192.168.9.27:7700".into(),
        key: "k".repeat(40),
        shared_clock: false,
    };
    const NAME: &str = "ac2 on ac2pi-0ab1c6-front";
    const LONGER: &str = "ac2 on the delay tower at the back of the hall, stage left, upper";
    assert_eq!(NAME.chars().count(), 25);
    let rig = Rig::start();
    rig.set_peers(vec![peer(0x7a01, NAME), peer(0x7a02, LONGER)]);
    let mut h = harness(options());
    let size = egui::vec2(760.0, 800.0);
    h.set_size(size);
    step_until(&mut h, "live frames", live);
    h.state_mut().dispatch(ac2_ui::state::Msg::Command(
        ac2_ui::keys::CommandId::BetweenRigs,
    ));
    step_until(&mut h, "both paired rows", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.connection.pairing.rows.len() == 2)
    });
    h.event(Event::PointerGone);
    h.state_mut().state.toasts.list.clear();
    h.step();
    let rows = h
        .state()
        .state
        .overlay
        .settings()
        .map(|s| s.connection.pairing.rows.clone());
    let rows = rows.expect("the Connection page");
    snapshot(&mut h, "settings_connection_paired_long_names");
    // The page's right edge (the view's 16 px margin): a row past it is cut off.
    let edge = size.x - 16.0;
    for r in &rows {
        let rect = h.get_by_label(&r.text).rect();
        assert!(
            rect.max.x <= edge,
            "{} reaches {} past {edge}",
            r.text,
            rect.max.x
        );
    }
}
