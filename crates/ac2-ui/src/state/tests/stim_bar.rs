//! Reducer tests of the stimulus bar: its typed fields and menus, which keep Enter, Esc
//! and Space from the stimulus while they have the keys, and the level and signal each
//! rig remembers.

use super::*;
use ac2_scene::stim_bar::{BarField, BarMenu};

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
            Request::StimSet(d) => Some(d.settings.signal),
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
    assert!(b.level.tip.ends_with("(L)"), "{}", b.level.tip);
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
    t.conn(ConnEvent::Stimulus(StimEvent::Armed));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Set { firing: true }));
    t.type_key("L", "l");
    t.text("-24");
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::StimSet(d)
            if d.settings.level == Dbfs(-24.0) && d.firing)),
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
    t.conn(ConnEvent::Stimulus(StimEvent::Armed));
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
}

/// Another client's stimulus: the fields are its own and take no key; Take over is the
/// way in.
#[test]
fn a_stimulus_held_elsewhere_takes_no_edit() {
    let mut t = T::new();
    t.remirror(|s| {
        s.generator.owner = Some(ClientId("c2".into()));
        s.generator.armed = true;
    });
    t.type_key("L", "l");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Held.text());
    let b = t.st.stim_bar();
    assert_eq!(b.take_over, Some("Take over"));
    assert!(!b.level.editable);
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
