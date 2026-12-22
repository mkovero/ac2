//! The rig's bound row of Settings › Audio I/O: typed twice, refused as a refusal, the
//! level sent as shown, and the focus that skips a row not drawn.

use super::*;

fn bound_call(r: &[Request]) -> Option<(f64, f64)> {
    r.iter().find_map(|r| match r {
        Request::CeilingBound(ac2_proto::GenCeilingBoundArgs {
            ceiling_bound,
            confirm,
        }) => Some((ceiling_bound.0, confirm.0)),
        _ => None,
    })
}

/// The bound row under the max level: a typed level, the confirmation stating it, the
/// level typed again; what was typed goes to the daemon as typed, which refuses a mismatch
/// or a raise while a stimulus plays, and the refusal is shown.
#[test]
fn the_bound_is_typed_twice_and_the_daemon_decides() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    t.st.apply(Msg::Settings(SettingsMsg::Bound), &t.keys);
    assert!(settings(&t).on_ceiling && settings(&t).on_bound);
    assert!(settings(&t).bound.text.is_empty(), "nothing filled in");
    // Empty Enter says what to type.
    assert_eq!(bound_call(&t.key("Enter")), None);
    assert!(settings(&t).bound.error.is_some());
    t.type_key("Minus", "-");
    t.text("6");
    assert_eq!(bound_call(&t.key("Enter")), None);
    let st = t.st.daemon().expect("mirrored").clone();
    let g = st.generator.clone();
    let c = settings(&t).bound.confirm.clone().expect("asks");
    assert_eq!((c.from, c.to), (Dbfs(-10.0), Dbfs(-6.0)));
    let prompt = ac2_scene::rig::bound_prompt(&g, &st.stream, c.to);
    assert!(prompt.contains("−6.0 dBFS") && prompt.contains("every average restarts"));
    // Esc keeps the bound and the view.
    t.key("Escape");
    assert!(t.st.overlay.settings().is_some());
    assert!(settings(&t).bound.confirm.is_none());
    t.text("-6");
    t.key("Enter");
    t.text("-6");
    let r = t.key("Enter");
    assert_eq!(bound_call(&r), Some((-6.0, -6.0)));
    assert!(ceiling_call(&r).is_none(), "the max level stays");
    // The daemon's refusal is shown as said, as a refusal.
    let why = "refused: stop the stimulus first: raising the bound reopens audio I/O";
    t.conn(ConnEvent::Reply {
        what: ac2_scene::rig::BOUND_NOT_CHANGED.into(),
        result: Err(why.into()),
    });
    assert_eq!(t.last_toast(), format!("bound not changed: {why}"));
    // Lowering below the max level asks the same, saying the max level goes down with it.
    t.text("-40");
    t.key("Enter");
    let c = settings(&t).bound.confirm.clone().expect("asks");
    let prompt = ac2_scene::rig::bound_prompt(&g, &st.stream, c.to);
    assert!(prompt.contains("lowered to −40.0 dBFS"));
    t.text("-40");
    assert_eq!(bound_call(&t.key("Enter")), Some((-40.0, -40.0)));
    // The bound in force typed asks nothing: it already is.
    t.text("-10");
    assert_eq!(bound_call(&t.key("Enter")), None);
    assert!(settings(&t).bound.confirm.is_none());
    assert_eq!(
        settings(&t).bound.error.as_deref(),
        Some("already −10.0 dBFS")
    );
    // A level finer than shown is sent as shown and confirmed: −6.04 is −6.0.
    t.key("Backspace");
    t.key("Backspace");
    t.key("Backspace");
    t.text("-6.04");
    t.key("Enter");
    assert_eq!(
        settings(&t).bound.confirm.as_ref().map(|c| c.to),
        Some(Dbfs(-6.0))
    );
    t.text("-6.04");
    assert_eq!(bound_call(&t.key("Enter")), Some((-6.0, -6.0)));
}

/// A stream row clicked while the bound asks for its confirmation: the focus and the
/// confirmation leave the max level section together.
#[test]
fn a_click_on_a_stream_row_drops_the_bound_confirmation() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    t.st.apply(Msg::Settings(SettingsMsg::Bound), &t.keys);
    t.text("-6");
    t.key("Enter");
    assert!(settings(&t).bound.confirm.is_some());
    t.st.apply(Msg::Stream(StreamMsg::Focus(Row::Backend)), &t.keys);
    let s = settings(&t);
    assert!(!s.on_ceiling && !s.on_bound && s.bound.confirm.is_none());
    assert!(!s.inner_open(), "Esc closes the view, not a hidden box");
}

/// With no daemon the bound row is not drawn, so the arrows pass it by.
#[test]
fn no_daemon_no_bound_row_in_the_focus() {
    let mut t = T::fresh();
    assert!(t.st.daemon().is_none());
    t.key("Ctrl+P");
    t.st.apply(Msg::Settings(SettingsMsg::Ceiling), &t.keys);
    t.key("ArrowDown");
    assert!(!settings(&t).on_ceiling, "past the max level row: wrapped");
    t.key("ArrowUp");
    let s = settings(&t);
    assert!(
        s.on_ceiling && !s.on_bound,
        "↑ from the top: the max level row"
    );
}

/// A change whose answer was lost claims neither outcome; the row shows the bound of the
/// next state the daemon sends.
#[test]
fn an_unconfirmed_change_shows_the_next_states_bound() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    let why = ac2_scene::rig::bound_not_confirmed("daemon did not answer");
    t.conn(ConnEvent::Reply {
        what: ac2_scene::rig::BOUND_NOT_CONFIRMED.into(),
        result: Err(why.clone()),
    });
    assert_eq!(t.last_toast(), format!("bound change not confirmed: {why}"));
    t.conn(mirror(with_ceiling(-30.0, -6.0, false)));
    let g = &t.st.daemon().expect("mirrored").generator;
    assert!(ac2_scene::rig::bound_row(g).starts_with("bound −6.0 dBFS"));
}
