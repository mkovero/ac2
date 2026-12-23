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

/// What Enter makes of the outputs as sources stands beside the Enter button, in the window
/// with eight outputs, where the outputs' own rows end below the fold.
#[test]
fn audio_io_sources_note_stands_beside_enter() {
    use ac2_ui::conn::ConnEvent;
    use ac2_ui::state::{Msg, StreamMsg};
    use ac2_ui::stream_dialog::{RoleKey, Row};
    if !have_gpu("audio_io_sources_note_stands_beside_enter") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    h.state_mut()
        .dispatch(Msg::Command(ac2_ui::keys::CommandId::AddRemoteInput));
    h.key_press(Key::Escape);
    let mut list = crate::recorded::backends();
    if let Some(o) = &mut list[0].devices[0].output {
        o.max_channels = 8;
        o.channel_names = None;
    }
    let rig = h.state().state.rig.id;
    h.state_mut()
        .dispatch(Msg::Conn(rig, Box::new(ConnEvent::Devices(Ok(list)))));
    step_until(&mut h, "eight outputs", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.stream.outputs.len() == 8)
    });
    for o in 1..8 {
        h.state_mut().dispatch(Msg::Stream(StreamMsg::Role(
            Row::Output(o),
            RoleKey::Stimulus,
        )));
    }
    h.state_mut().state.toasts.list.clear();
    settle(&mut h, 3);
    let note = h.get_by_label_contains("on Enter: out ").rect();
    let esc = h.get_by_label_contains("Esc closes without opening").rect();
    assert!(
        (note.center().y - esc.center().y).abs() < 2.0,
        "{note:?} {esc:?}"
    );
    assert!(
        note.left() > esc.right() && note.right() < SIZE.x,
        "{note:?}"
    );
    assert!(note.bottom() < SIZE.y, "{note:?}");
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

/// The Connection page of a rig on this computer in daily use: its network on, one refused
/// key, pupu paired both ways, its audio here and its clock stated shared, and a Pi paired
/// but unreachable.
#[test]
fn connection_page() {
    use ac2_proto::model::{
        AuthorizedClient, CantTellReason, ClientRole, PeerClock, PeerRelation, RemoteInput,
        RemoteLink, RemoteRig, RigPeer, StandingRig, StandingStream,
    };
    use ac2_proto::units::{RigId, Seconds, WallNs};
    use ac2_ui::conn::ConnEvent;
    use ac2_ui::state::Msg;
    if !have_gpu("connection_page") {
        return;
    }
    const PUPU: RigId = RigId(0x7075_7075);
    const PI: RigId = RigId(0x7069);
    let key = |c: &str| c.repeat(40);
    let peer = |rig, name: &str, key: String, shared_clock| RigPeer {
        rig,
        name: name.into(),
        ctrl: "tcp://192.168.9.27:47820".into(),
        key,
        shared_clock,
    };
    let clock = |relation| PeerClock {
        relation,
        ppm: None,
        span: None,
        last_change: None,
        tracking: None,
    };
    let standing = |rig, name: &str, link, relation| StandingRig {
        rig,
        name: name.into(),
        stream: (link == RemoteLink::Up).then(|| StandingStream {
            sample_rate_hz: 96_000,
            channels: vec![0, 4, 5],
        }),
        link,
        clock: clock(relation),
        marks_since: None,
        counting: None,
        rule: None,
    };
    let rig = Rig::start();
    let lost = RemoteLink::Unreachable {
        since: WallNs(1_790_000_000_000_000_000),
    };
    rig.edit(|s| {
        s.remote.peers = vec![
            peer(PUPU, "pupu", key("p"), true),
            peer(PI, "ac2pi", key("i"), false),
        ];
        s.remote.standing = vec![
            standing(PUPU, "pupu", RemoteLink::Up, PeerRelation::SharedClock),
            standing(
                PI,
                "ac2pi",
                lost,
                PeerRelation::CantTell {
                    reason: CantTellReason::LinkDown,
                },
            ),
        ];
        s.remote.rigs = vec![RemoteRig {
            rig: PUPU,
            name: "pupu".into(),
            link: RemoteLink::Up,
            clock: clock(PeerRelation::SharedClock),
            bytes_per_s: 392_000.0,
            window: 262_144,
        }];
        s.remote.link_offset = Some(Seconds(0.015));
        let open = s.stream.open.as_mut().expect("a stream");
        open.config.remote_inputs = vec![RemoteInput {
            slot: 0,
            rig: PUPU,
            rig_name: "pupu".into(),
            channel: 4,
        }];
    });
    let mut h = harness(options());
    h.set_size(egui::vec2(1100.0, 1000.0));
    step_until(&mut h, "live frames", live);
    let mine = crate::rig::RIG_ID;
    let admitted = |name: &str, key: String, rig_id| AuthorizedClient {
        name: name.into(),
        key,
        fingerprint: "SHA256:7c41 e08a 5f22 b913".into(),
        role: ClientRole::Rig { rig_id },
    };
    let server = |rigs: Vec<AuthorizedClient>, key: String| {
        let mut info = ac2_proto::samples::server_info();
        info.network.server_key = Some(key);
        let a = &mut info.network.authorized;
        a.retain(|c| c.role.rig_id().is_none());
        a.extend(rigs);
        if let Some(r) = &mut info.network.refused {
            r.truncate(1);
            // Shown as an age, so it is counted back from now: the picture stays the same on any day.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("a clock after 1970");
            let age = std::time::Duration::from_secs(91 * 86_400 + 3_600);
            r[0].last_at = WallNs((now - age).as_nanos() as _);
        }
        ConnEvent::Server {
            what: None,
            result: Ok(Box::new(info)),
        }
    };
    let app = h.state_mut();
    app.state.client_key = Some(ac2_ui::settings::ClientKey {
        fingerprint: "SHA256:b2aa 0c3d 9e41 7f60".into(),
        key: "Yne@$w-vo<fVvi]a<NY6T1ed:M$fCG*[IaLV{hID".into(),
    });
    let send = |app: &mut App, to, e| app.dispatch(Msg::Conn(to, Box::new(e)));
    for (id, name) in [(PUPU, "pupu"), (PI, "ac2pi")] {
        app.state
            .add_rig("192.168.9.27".into(), Some((id, name.into())), None);
    }
    send(
        app,
        PUPU,
        ConnEvent::Connected {
            target: "192.168.9.27".into(),
            server: "ac2d 0.0.0 (build test)".into(),
            client_id: ac2_proto::units::ClientId("laptop".into()),
            rig_id: PUPU,
            name: "pupu".into(),
        },
    );
    let mut theirs = (*rig.state()).clone();
    theirs.remote = ac2_proto::model::RemoteState {
        peers: vec![peer(mine, crate::rig::RIG_NAME, key("m"), false)],
        ..Default::default()
    };
    send(
        app,
        PUPU,
        ConnEvent::Mirror(std::sync::Arc::new(rig.mirror_of(theirs))),
    );
    send(
        app,
        PUPU,
        server(vec![admitted("rig-sim", key("m"), mine)], key("p")),
    );
    send(
        app,
        PI,
        ConnEvent::Failed {
            target: "192.168.9.33".into(),
            error: "no answer".into(),
            down: ac2_scene::chrome::RigDown::Unreachable,
            retry_in: std::time::Duration::from_secs(2),
        },
    );
    app.dispatch(Msg::Command(ac2_ui::keys::CommandId::BetweenRigs));
    let here = server(
        vec![
            admitted("rig-pupu", key("p"), PUPU),
            admitted("rig-ac2pi", key("i"), PI),
        ],
        key("m"),
    );
    send(app, mine, here);
    step_until(&mut h, "both paired rows", |a| {
        a.state
            .overlay
            .settings()
            .is_some_and(|s| s.connection.pairing.rows.len() == 2)
    });
    h.event(Event::PointerGone);
    h.state_mut().state.toasts.list.clear();
    h.step();
    snapshot(&mut h, "settings_connection");
}
