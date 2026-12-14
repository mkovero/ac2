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
