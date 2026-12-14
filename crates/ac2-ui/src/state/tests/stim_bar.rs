//! Reducer tests of the stimulus bar: its typed fields and menus, which keep Enter, Esc
//! and Space from the stimulus while they have the keys, and the level and signal each
//! rig remembers.

use super::*;
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::{BarField, BarMenu, StimState};

fn bar(t: &mut T, m: BarMsg) -> Vec<Request> {
    t.st.apply(Msg::Bar(m), &t.keys.clone())
}

fn typing(t: &T) -> Option<(&str, Option<&str>)> {
    match &t.st.overlay {
        Overlay::Bar(BarEdit::Typing { text, error, .. }) => {
            Some((text.as_str(), error.as_deref()))
        }
        _ => None,
    }
}

fn signals(r: &[Request]) -> Vec<Signal> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimSettings(s) => Some(s.signal),
            Request::StimArm { settings, .. } => Some(settings.signal),
            _ => None,
        })
        .collect()
}

/// Off, the bar says what Space arms: pink noise, full band, −50 dBFS on out 1.
#[test]
fn off_the_bar_shows_what_space_arms() {
    let t = T::new();
    let b = t.st.stim_bar();
    assert_eq!(b.badge, "STIM OFF");
    assert_eq!(b.signal.text, "Pink");
    assert_eq!(b.second.map(|(_, f)| f.text).as_deref(), Some("full band"));
    assert_eq!(b.level.text, "−50.0 dBFS");
    assert_eq!(b.max.as_deref(), Some("max −10.0 dBFS"));
    assert_eq!(b.outputs.text, "out 1");
    assert_eq!(b.hint.as_deref(), Some("Space arms"));
    assert!(
        b.level.tip.starts_with("L or click: type a level"),
        "{}",
        b.level.tip
    );
    assert!(b.signal.tip.ends_with("(0)"), "{}", b.signal.tip);
    assert_eq!(b.stop, None);
}

/// L types the level into the bar: Space there is a character, not an arm; Enter applies
/// the level and leaves the bar; Esc leaves it unchanged and stops nothing.
#[test]
fn l_types_the_level_and_keeps_space_enter_and_esc_from_the_stimulus() {
    let mut t = T::new();
    t.type_key("L", "l");
    assert_eq!(typing(&t), Some(("", None)));
    t.text("-30");
    assert!(t.type_key("Space", " ").is_empty());
    assert_eq!(typing(&t), Some(("-30 ", None)));
    t.st.apply(Msg::Backspace, &t.keys.clone());
    assert!(t.key("Enter").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    let id = t.st.rig.id;
    assert_eq!(t.st.prefs.stimulus[&id].level, Dbfs(-30.0));

    t.type_key("L", "l");
    t.text("-12");
    assert!(t.key("Escape").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// While it plays, a level typed in the bar is sent at once.
#[test]
fn a_level_typed_while_playing_is_sent_at_once() {
    let mut t = T::new();
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    t.type_key("L", "l");
    t.text("-24");
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::StimSettings(d)
            if d.level == Dbfs(-24.0))),
        "{r:?}"
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

/// 0 opens the signal menu on what is chosen; ↓ and Enter pick, and the pick is
/// remembered for the rig. Armed, the pick is sent at once.
#[test]
fn the_signal_key_opens_the_menu_and_arrows_pick() {
    let mut t = T::new();
    t.type_key("0", "0");
    assert_eq!(
        t.st.overlay,
        Overlay::Bar(BarEdit::Menu {
            menu: BarMenu::Signal,
            index: 0
        })
    );
    for _ in 0..5 {
        t.key("ArrowDown");
    }
    assert!(t.key("Enter").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Sine);
    let id = t.st.rig.id;
    assert_eq!(t.st.prefs.stimulus[&id].signal, SignalKind::Sine);
    assert!(t.st.prefs_dirty);

    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.type_key("0", "0");
    t.key("ArrowUp");
    t.key("ArrowUp");
    let r = t.key("Enter");
    assert_eq!(
        signals(&r),
        [Signal::PeriodicPink {
            period: ac2_proto::units::Samples(1 << 16)
        }]
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
}

/// The wheel over a sine's frequency steps third-octave centres; over the level, decibels.
#[test]
fn the_wheel_steps_the_frequency_by_third_octaves() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.st.rig.stimulus.sine.on_bin = false;
    bar(&mut t, BarMsg::Wheel(BarField::Freq, 1));
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(1250.0));
    bar(&mut t, BarMsg::Wheel(BarField::Freq, -2));
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(800.0));
    bar(&mut t, BarMsg::Wheel(BarField::Level, -3));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-53.0));
}

/// A noise's band is typed as its corners; `full` takes the limit off.
#[test]
fn a_band_typed_limits_the_noise() {
    let mut t = T::new();
    bar(&mut t, BarMsg::Type(BarField::Band));
    t.text("100-10k");
    t.key("Enter");
    let band = t.st.rig.stimulus.band.expect("a band");
    assert_eq!(
        (band.highpass, band.lowpass),
        (Some(Hz(100.0)), Some(Hz(10_000.0)))
    );
    assert_eq!(t.st.rig.stimulus.settings().band, Some(band));
    bar(&mut t, BarMsg::Type(BarField::Band));
    t.text("nonsense");
    t.key("Enter");
    assert!(typing(&t).is_some_and(|(_, e)| e.is_some()));
    t.key("Escape");
    bar(&mut t, BarMsg::Type(BarField::Band));
    t.text("full");
    t.key("Enter");
    assert_eq!(t.st.rig.stimulus.band, None);
}

/// The outputs menu ticks and unticks each output; the last one stays ticked.
#[test]
fn outputs_tick_and_the_last_stays() {
    let mut t = T::new();
    assert_eq!(t.st.bar_outputs(), [0, 1]);
    bar(&mut t, BarMsg::Output(1));
    assert_eq!(t.st.rig.stimulus.outputs, [0, 1]);
    bar(&mut t, BarMsg::Output(0));
    assert_eq!(t.st.rig.stimulus.outputs, [1]);
    bar(&mut t, BarMsg::Output(1));
    assert_eq!(t.st.rig.stimulus.outputs, [1]);
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::LAST_OUTPUT);
    assert_eq!(t.st.stim_bar().outputs.text, "out 2");
}

/// A rig's remembered level and signal come back once its id is known; a level above
/// the rig's max level comes down to it.
#[test]
fn the_rig_remembers_its_level_and_signal() {
    let mut t = T::new();
    let id = t.st.rig.id;
    t.st.prefs.stimulus.insert(
        id,
        crate::prefs::StimPrefs {
            level: Dbfs(-3.0),
            signal: SignalKind::White,
            ..Default::default()
        },
    );
    t.st.rig.stimulus.remembered_for = None;
    t.remirror(|_| {});
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::White);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-10.0));
    let r = t.key("Space");
    assert_eq!(signals(&r), [Signal::White]);
    let sent: Vec<Dbfs> = r
        .iter()
        .filter_map(|x| match x {
            Request::StimArm { settings, .. } => Some(settings.level),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [Dbfs(-10.0)]);
}

/// With a window open, the bar takes no click.
#[test]
fn a_window_open_leaves_the_bar_inert() {
    let mut t = T::new();
    t.key("F1");
    assert!(t.st.window_over_panes());
    let before = t.st.overlay.clone();
    assert!(bar(&mut t, BarMsg::Badge).is_empty());
    bar(&mut t, BarMsg::Type(BarField::Level));
    assert_eq!(t.st.overlay, before);
}

/// Armed with a sweep, a level stepped or an output ticked shows in the bar at once: it is
/// what Enter plays (and becomes the sweep measurement's).
#[test]
fn an_armed_sweep_shows_the_level_and_outputs_it_will_play() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    assert_eq!(t.st.stim_bar().level.text, "−50.0 dBFS");
    bar(&mut t, BarMsg::Level(1));
    bar(&mut t, BarMsg::Output(1));
    let b = t.st.stim_bar();
    assert_eq!(b.level.text, "−49.0 dBFS");
    assert_eq!(b.outputs.text, "out 1, 2");
    assert!(b.signal.text.starts_with("Sweep · "), "{}", b.signal.text);
}

/// The badge arms, disarms and stops, never fires: a double click on it arms and then
/// disarms. Firing by mouse is the fire button, which plays what is armed.
#[test]
fn the_badge_never_fires_and_the_fire_button_does() {
    let mut t = T::new();
    let r = bar(&mut t, BarMsg::Badge);
    assert!(
        r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert_eq!(t.st.stim_bar().fire, Some(ac2_scene::stim_bar::FIRE));
    let r = bar(&mut t, BarMsg::Badge);
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = bar(&mut t, BarMsg::Fire);
    assert!(r.iter().any(|x| matches!(x, Request::StimFire)), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
}

/// ↑/↓ step no level the bar does not own: not connected (the max level unknown, so
/// nothing walks toward 0 dBFS or is remembered), or on the sweep view with nothing armed
/// (the measurement's level shows).
#[test]
fn level_keys_step_only_the_generators_level() {
    let mut t = T::disconnected();
    let r =
        t.st.apply(Msg::Command(CommandId::LevelUp), &t.keys.clone());
    assert!(r.is_empty());
    assert_eq!(t.st.rig.stimulus.level, ac2_scene::stim_bar::DEFAULT_LEVEL);
    assert!(t.st.prefs.stimulus.is_empty());
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::Locked::NotConnected.text()
    );

    let mut t = T::new();
    t.go(PaneKind::Distortion);
    assert!(t.st.sweep_view());
    t.st.apply(Msg::Command(CommandId::LevelUp), &t.keys.clone());
    assert_eq!(t.st.rig.stimulus.level, ac2_scene::stim_bar::DEFAULT_LEVEL);
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Sweep.text());
}

/// A sweep set up borrows the stimulus at its own level and outputs; once it ends, the
/// generator has its own back: after a stop, and when its arm is refused, so Space on a
/// live view arms the noise at the generator's level.
#[test]
fn a_sweep_hands_the_generator_its_level_back() {
    let mut t = T::new();
    t.type_key("L", "l");
    t.text("-30");
    t.key("Enter");
    super::sweep::sweep_armed(&mut t);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    t.key("Escape");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));

    // Armed again on the sweep view, the arm refused: nothing is armed, so nothing is set up.
    assert!(t.st.sweep_view());
    t.key("Space");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    t.conn(ConnEvent::Stimulus(StimEvent::Failed {
        why: StimRefusal::Other,
        call: StimCall::Arm,
        msg: "busy".into(),
    }));
    assert!(t.st.rig.sweep.plan.is_none());
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    t.go(PaneKind::Transfer);
    let r = t.key("Space");
    let sent: Vec<(Signal, Dbfs)> = r
        .iter()
        .filter_map(|x| match x {
            Request::StimArm { settings, .. } => Some((settings.signal, settings.level)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(Signal::Pink, Dbfs(-30.0))]);
}

/// A max level lowered while armed brings the level down at once, not only when idle.
#[test]
fn a_lowered_max_brings_the_level_down_in_any_phase() {
    let mut t = T::new();
    // No measurement shown: the bar is the rig's own, which the daemon's taking keeps.
    t.remirror(|s| s.measurements.clear());
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.remirror(|s| s.generator.ceiling = Dbfs(-30.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// A rig with nothing remembered starts from the defaults, not from the rig before it.
#[test]
fn a_rig_with_nothing_remembered_starts_from_the_defaults() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::White;
    t.st.rig.stimulus.level = Dbfs(-20.0);
    t.st.rig.stimulus.band = ac2_scene::stim_bar::parse_band("100-", None).expect("a band");
    t.st.rig.stimulus.remembered_for = None;
    t.st.prefs.stimulus.clear();
    t.remirror(|_| {});
    let s = &t.st.rig.stimulus;
    assert_eq!(
        (s.generator, s.level, s.band),
        (SignalKind::Pink, Dbfs(-50.0), None)
    );
}

/// A max level below the floor: stepping neither panics nor leaves it.
#[test]
fn a_max_below_the_floor_holds_the_level_there() {
    let mut t = T::new();
    t.remirror(|s| s.generator.ceiling = Dbfs(-100.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-100.0));
    bar(&mut t, BarMsg::Level(1));
    bar(&mut t, BarMsg::Level(-1));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-100.0));
}

/// At 48 kHz a sine or a band corner at or above 24 kHz is refused in the bar; one typed
/// with no stream open falls back once a stream opens, and says so.
#[test]
fn half_the_sample_rate_bounds_the_sine_and_the_band() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    bar(&mut t, BarMsg::Type(BarField::Freq));
    t.text("30k");
    t.key("Enter");
    assert!(
        typing(&t).is_some_and(|(_, e)| e.is_some()),
        "{:?}",
        t.st.overlay
    );
    t.key("Escape");
    t.st.rig.stimulus.generator = SignalKind::Pink;
    bar(&mut t, BarMsg::Type(BarField::Band));
    t.text("100-30k");
    t.key("Enter");
    assert_eq!(
        typing(&t).and_then(|(_, e)| e.map(str::to_owned)),
        Some(ac2_scene::stim_bar::corner_above_half(48_000))
    );
    t.key("Escape");

    let open = t.st.daemon().and_then(|s| s.stream.open.clone());
    t.remirror(|s| s.stream.open = None);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    bar(&mut t, BarMsg::Type(BarField::Freq));
    t.text("30k");
    t.key("Enter");
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(30_000.0));
    t.remirror(|s| s.stream.open = open);
    assert_eq!(
        t.st.rig.stimulus.sine.freq,
        ac2_scene::stimulus::DEFAULT_SINE.freq
    );
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::sine_refit(
            Hz(30_000.0),
            ac2_scene::stimulus::DEFAULT_SINE.freq,
            48_000
        )
    );
}

/// With a sweep set up, the signal menu, the frequency and the band take no edit and say
/// why; the level still does.
#[test]
fn a_run_set_up_locks_the_signal_in_the_bar() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    bar(&mut t, BarMsg::Menu(BarMenu::Signal));
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Plan.text());
    t.st.rig.stimulus.generator = SignalKind::Sine;
    assert!(bar(&mut t, BarMsg::Wheel(BarField::Freq, 1)).is_empty());
    assert_eq!(
        t.st.rig.stimulus.sine.freq,
        ac2_scene::stimulus::DEFAULT_SINE.freq
    );
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Plan.text());
    t.type_key("L", "l");
    assert!(typing(&t).is_some());
}

/// The stage view is the panes alone: the level, signal-menu and outputs-menu commands open
/// nothing there (no bar, menu, prompt or toast) and the level arrows leave the level as it
/// is (it is drawn nowhere there), while Space still arms.
#[test]
fn the_stage_view_opens_nothing_of_the_generator() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("W");
    t.key("F11");
    assert!(t.st.stage_view());
    let toasts = t.st.toasts.list.len();
    let level = t.st.rig.stimulus.level;
    for c in [
        CommandId::LevelUp,
        CommandId::LevelDown,
        CommandId::LevelUpCoarse,
        CommandId::LevelDownCoarse,
        CommandId::StimulusLevel,
        CommandId::StimulusSignal,
        CommandId::StimulusOutputs,
    ] {
        let r = t.st.apply(Msg::Command(c), &t.keys.clone());
        assert!(r.is_empty(), "{c:?}: {r:?}");
        assert!(
            matches!(t.st.overlay, Overlay::None),
            "{c:?}: {:?}",
            t.st.overlay
        );
        assert_eq!(t.st.toasts.list.len(), toasts, "{c:?}");
        assert_eq!(t.st.rig.stimulus.level, level, "{c:?}");
    }
    let r = t.key("Up");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, level);
    let r = t.key("L");
    assert!(r.is_empty(), "{r:?}");
    assert!(matches!(t.st.overlay, Overlay::None));
    let r = t.key("Space");
    assert!(
        r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "{r:?}"
    );
}

/// Another client's sweep run shows the sweep its run plays, never this app's sweep
/// measurement; until its sweep run is known, a plain "Sweep" with its level and outputs.
#[test]
fn another_clients_sweep_shows_its_own_sweep_or_none() {
    use ac2_proto::model::{EssSpec, SweepRun, SweepStatus};
    let mut t = T::new();
    super::sweep::sweep_once(&mut t);
    let theirs = |s: &mut State| {
        s.generator.set_owner(Some(ClientId("c2".into())));
        s.generator.set_run(MeasId(77), Dbfs(-30.0), &[1]);
        s.generator.set_armed(true);
        s.generator.set_firing(true);
    };
    // This app's own finished run is still the latest sweep run: not the one playing.
    t.remirror(theirs);
    let b = t.st.stim_bar();
    assert_eq!(b.signal.text, "Sweep");
    assert_eq!(b.level.text, "−30.0 dBFS");
    assert_eq!(b.outputs.text, "out 2");
    assert!(b.source.is_none(), "{b:?}");
    t.remirror(|s| {
        theirs(s);
        s.sweep = Some(SweepRun {
            meas: MeasId(77),
            owner: ClientId("c2".into()),
            name: "Their run".into(),
            sweep: EssSpec::with_fades(Hz(100.0), Hz(10_000.0), Seconds(1.0)),
            repeats: 3,
            ..super::sweep_run(SweepStatus::Playing {
                level: 1,
                repeat: 1,
            })
        });
    });
    let b = t.st.stim_bar();
    assert_eq!(b.signal.text, "Sweep · Their run");
    assert!(b.source.is_none(), "{b:?}");
    assert!(format!("{b:?}").contains("× 3"), "{b:?}");
}

/// A loopback detection's burst sounds with nothing armed: the bar shows the rig firing
/// for its length, the burst by name, and the stimulus as live.
#[test]
fn a_detection_burst_shows_as_firing() {
    let mut t = T::new();
    assert_eq!(t.st.stim_state(), Some(StimState::Off));
    t.remirror(|s| s.generator.detecting = true);
    assert_eq!(t.st.stim_state(), Some(StimState::Firing));
    assert!(t.st.stimulus_live());
    // The bar names the burst, none of this app's settings, and offers no key over it.
    let b = t.st.stim_bar();
    assert_eq!(b.signal.text, ac2_scene::stim_bar::DETECTION);
    assert!(b.second.is_none() && b.lock.is_none() && b.max.is_none());
    assert!(!b.settings && !b.minus && !b.plus);
    assert_eq!(b.hint, None);
    assert_eq!(t.st.stim_keys(), ac2_scene::stim_bar::StimKeys::None);
    assert!(b.stop.is_some());
    t.remirror(|s| s.generator.detecting = false);
    assert_eq!(t.st.stim_state(), Some(StimState::Off));
}

/// On JACK the outputs menu says what each output was connected to at open; on a device
/// backend every output is a channel of the device and nothing is noted.
#[test]
fn the_outputs_menu_says_what_jack_connected_at_open() {
    use ac2_proto::model::LoopbackRoute;
    use ac2_scene::stim_bar::{OutputNote, output_rows};
    let mut t = T::new();
    assert_eq!(t.st.bar_connected(), None);
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.backend = BackendKind::Jack;
            o.config.output_channels = 3;
            o.config.stimulus_outputs = vec![1];
            o.config.loopback = Some(LoopbackRoute {
                output: 2,
                input: 1,
            });
        }
    });
    let rows = output_rows(
        &t.st.bar_outputs(),
        &[],
        &t.st.rig.stimulus.outputs,
        t.st.bar_connected(),
        &[],
    );
    let notes: Vec<Option<OutputNote>> = rows.iter().map(|r| r.note).collect();
    assert_eq!(
        notes,
        [
            Some(OutputNote::NotConnected),
            Some(OutputNote::Stimulus),
            Some(OutputNote::Loopback),
        ]
    );
}

/// A bar menu opens on the current value; the pointer moved onto a row moves the cursor
/// there, so one row is lit.
#[test]
fn a_bar_menu_opens_on_the_current_value_and_follows_the_moved_pointer() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    bar(&mut t, BarMsg::Menu(BarMenu::Signal));
    let at = SignalKind::ALL
        .iter()
        .position(|k| *k == SignalKind::Sine)
        .expect("listed");
    assert_eq!(
        t.st.overlay,
        Overlay::Bar(BarEdit::Menu {
            menu: BarMenu::Signal,
            index: at
        })
    );
    bar(&mut t, BarMsg::MenuHover(0));
    assert_eq!(
        t.st.overlay,
        Overlay::Bar(BarEdit::Menu {
            menu: BarMenu::Signal,
            index: 0
        })
    );
}
