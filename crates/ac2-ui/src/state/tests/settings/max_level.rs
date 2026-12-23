//! The max level row of Settings › Audio I/O: a lower level goes out at once, a higher one
//! is typed twice, a refusal reads as a refusal, and the row leaves the focus whole.

use super::*;

/// Settings on the max level row of a rig at `max` dBFS.
fn on_row(max: f64) -> T {
    let mut t = T::new();
    t.conn(mirror(with_max(max, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    t.st.apply(Msg::Settings(SettingsMsg::MaxLevel), &t.keys);
    assert!(settings(&t).on_max);
    t
}

#[test]
fn lowering_goes_out_at_once_a_raise_is_typed_twice() {
    let mut t = on_row(-30.0);
    assert!(settings(&t).max_level.text.is_empty(), "nothing filled in");
    assert_eq!(
        max_call(&t.key("Enter")),
        None,
        "an empty Enter sends nothing"
    );
    assert!(settings(&t).max_level.error.is_some());
    // Typed text goes to the row, R / M / S do not act.
    t.type_key("Minus", "-");
    t.text("40");
    assert_eq!(max_call(&t.key("Enter")), Some((-40.0, None)));
    // Above full scale: refused here, and the value stays for correcting.
    t.text("6");
    assert_eq!(max_call(&t.key("Enter")), None);
    assert_eq!(
        settings(&t).max_level.error.as_deref(),
        Some("\"6\": level must be within -150…0")
    );
    assert_eq!(settings(&t).max_level.text, "6");
    t.st.apply(Msg::Backspace, &t.keys);
    // A raise: the confirmation first; Esc keeps the level and the view.
    t.text("-20");
    assert_eq!(max_call(&t.key("Enter")), None);
    let c = settings(&t).max_level.confirm.clone().expect("asks");
    assert_eq!((c.from, c.to), (Dbfs(-30.0), Dbfs(-20.0)));
    t.key("Escape");
    assert!(
        t.st.overlay.settings().is_some(),
        "Esc closed the confirmation only"
    );
    assert!(settings(&t).max_level.confirm.is_none());
    t.text("-20");
    t.key("Enter");
    // Another level the second time is no confirmation.
    t.text("-2");
    assert_eq!(max_call(&t.key("Enter")), None);
    t.text("0");
    assert_eq!(max_call(&t.key("Enter")), Some((-20.0, Some(-20.0))));
}

/// Never raised while anything is armed; lowering is never refused for that.
#[test]
fn a_raise_waits_for_the_stimulus_a_lowering_does_not() {
    let mut t = on_row(-30.0);
    t.conn(mirror(with_max(-30.0, true)));
    t.text("-20");
    assert_eq!(max_call(&t.key("Enter")), None);
    assert_eq!(
        settings(&t).max_level.error.as_deref(),
        Some(ac2_scene::rig::RAISE_WHILE_LIVE)
    );
    for _ in 0..3 {
        t.st.apply(Msg::Backspace, &t.keys);
    }
    t.text("-35");
    assert_eq!(max_call(&t.key("Enter")), Some((-35.0, None)));
}

/// The daemon decides: its refusal is shown as said, as a refusal.
#[test]
fn a_refusal_reads_as_not_changed() {
    let mut t = on_row(-30.0);
    let why = "refused: stop the stimulus first";
    t.conn(ConnEvent::Reply {
        what: ac2_scene::rig::MAX_LEVEL_NOT_CHANGED.into(),
        result: Err(why.into()),
    });
    assert_eq!(t.last_toast(), format!("max level not changed: {why}"));
}

/// A stream row clicked while a raise asks for its confirmation: the focus and the
/// confirmation leave the row together.
#[test]
fn a_click_on_a_stream_row_drops_the_confirmation() {
    let mut t = on_row(-30.0);
    t.text("-6");
    t.key("Enter");
    assert!(settings(&t).max_level.confirm.is_some());
    t.st.apply(Msg::Stream(StreamMsg::Focus(Row::Backend)), &t.keys);
    let s = settings(&t);
    assert!(!s.on_max && s.max_level.confirm.is_none());
    assert!(!s.inner_open(), "Esc closes the view, not a hidden box");
}

/// A change whose answer was lost claims neither outcome; the row shows the level of the
/// next state the daemon sends.
#[test]
fn an_unconfirmed_change_shows_the_next_states_level() {
    let mut t = on_row(-30.0);
    let why = ac2_scene::rig::max_level_not_confirmed("daemon did not answer");
    t.conn(ConnEvent::Reply {
        what: ac2_scene::rig::MAX_LEVEL_NOT_CONFIRMED.into(),
        result: Err(why.clone()),
    });
    assert_eq!(
        t.last_toast(),
        format!("max level change not confirmed: {why}")
    );
    t.conn(mirror(with_max(-6.0, false)));
    let g = &t.st.daemon().expect("mirrored").generator;
    assert!(ac2_scene::rig::max_level_row(g, None).starts_with("−6.0 dBFS"));
}
