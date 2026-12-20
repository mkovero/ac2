//! What a rig in the background answers about something this app made there (the switch
//! came before the answer) touches nothing of the screen up: the measurement's screen of
//! its own, its stack, the store of its panes and a walk's pane wait for the rig to be
//! shown, and come then as they would have had it stayed shown; so does the question of
//! what to measure on a stream just opened.

use super::rig_freq_layout::layout_calls;
use super::*;

/// What of the screen up pupu's answers must leave: the panes, the focus, W, the rig shown,
/// its selection and the list's scroll.
type Up = (
    PaneNode,
    BTreeMap<PaneId, View>,
    PaneId,
    bool,
    RigId,
    Option<MeasId>,
    bool,
);

fn up(t: &T) -> Up {
    (
        t.st.layout.root.clone(),
        t.st.layout.views.clone(),
        t.st.layout.focus,
        t.st.layout.maximized,
        t.st.active(),
        t.st.rig.selected,
        t.st.tree_reveal,
    )
}

/// Pupu shown, an SPL meter made there from the chooser (`meas.create` sent on pupu's
/// link), the first rig shown again before pupu answers. Returns the meter as pupu lists
/// it, under id 9.
fn meter_asked_on_pupu(t: &mut T) -> Measurement {
    pick(t, RigRow::Rig(PUPU));
    assert_eq!(t.st.active(), PUPU);
    t.key("Ctrl+M");
    t.st.apply(Msg::Choose(Some(3)), &t.keys);
    let r =
        t.st.update(Msg::Key(Chord::parse("Enter").expect("Enter")), &t.keys);
    let c = r
        .iter()
        .find_map(|(rig, q)| match q {
            Request::CreateMeas { config } => Some((*rig, config.clone())),
            _ => None,
        })
        .expect("meas.create");
    assert_eq!(c.0, PUPU, "{r:?}");
    let r = pick(t, RigRow::Rig(RIG));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.active(), RIG);
    t.st.tree_reveal = false;
    meas(9, &c.1.name, c.1.kind.clone())
}

/// Pupu's state listing `m` too.
fn pupu_with(m: &Measurement) -> State {
    let mut s = with_spl();
    s.measurements.push(m.clone());
    s
}

/// A meter made on pupu, created and listed while the first rig is shown: the screen up,
/// its selection and the list stay, nothing is stored anywhere, and pupu's own panes are
/// still the ones it had. Pupu shown, the meter is on a screen of its own (one SPL pane
/// showing it, focused), its own panes, stored on pupu as a new one's are.
#[test]
fn a_measurement_made_on_a_rig_away_opens_when_it_is_shown() {
    let mut t = two_mirrored();
    let m = meter_asked_on_pupu(&mut t);
    let before = up(&t);
    let owner = pupu(&t).choice.own_panes;
    let r = to(&mut t, PUPU, creation(Box::new(m.clone())));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(up(&t), before);
    assert_eq!(pupu(&t).choice.own_panes, owner, "pupu's panes as left");
    assert_eq!(
        pupu(&t).selected,
        Some(m.id),
        "pupu's own selection is the meter"
    );
    let r = to(&mut t, PUPU, mirror(pupu_with(&m)));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(up(&t), before);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.visible().len(), 1);
    let f = t.st.layout.focus;
    assert_eq!(t.st.layout.kind(f), PaneKind::Spl);
    assert_eq!(t.st.layout.view(f).and_then(|v| v.meas), Some(m.id));
    assert_eq!(t.st.rig.choice.own_panes, Some(m.id));
    assert!(t.st.tree_reveal);
    let calls = layout_calls(&r);
    assert!(
        matches!(calls.as_slice(), [(PUPU, id, Some(_))] if *id == m.id),
        "{r:?}"
    );
    // Back on the first rig: its screen as it was left.
    pick(&mut t, RigRow::Rig(RIG));
    assert_eq!(
        (&t.st.layout.root, &t.st.layout.views, t.st.layout.focus),
        (&before.0, &before.1, before.2)
    );
}

/// A meter made and opened on pupu while it was shown, listed only once the first rig is
/// shown: its store waits (the panes up are not pupu's) and is made when pupu is shown.
#[test]
fn a_store_of_a_measurement_made_waits_for_its_rig_shown() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    t.key("Ctrl+M");
    t.st.apply(Msg::Choose(Some(3)), &t.keys);
    let r =
        t.st.update(Msg::Key(Chord::parse("Enter").expect("Enter")), &t.keys);
    let c = r
        .iter()
        .find_map(|(_, q)| match q {
            Request::CreateMeas { config } => Some(config.clone()),
            _ => None,
        })
        .expect("meas.create");
    let m = meas(9, &c.name, c.kind.clone());
    to(&mut t, PUPU, creation(Box::new(m.clone())));
    let screen = (t.st.layout.root.clone(), t.st.layout.views.clone());
    assert_eq!(t.st.rig.choice.own_panes, Some(m.id));
    pick(&mut t, RigRow::Rig(RIG));
    let before = up(&t);
    let r = to(&mut t, PUPU, mirror(pupu_with(&m)));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(up(&t), before);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(
        (t.st.layout.root.clone(), t.st.layout.views.clone()),
        screen
    );
    let calls = layout_calls(&r);
    assert!(
        matches!(calls.as_slice(), [(PUPU, id, Some(_))] if *id == m.id),
        "{r:?}"
    );
}

/// A transfer made on pupu for its stack, created and listed while the first rig is
/// shown: no pane of the screen up is split or laid out for it. Pupu shown, its screen of
/// its own holds the stack, focused on the transfer, stored on pupu.
#[test]
fn a_stack_made_on_a_rig_away_lays_out_when_it_is_shown() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    pick(&mut t, RigRow::Rig(RIG));
    t.st.tree_reveal = false;
    let kind = pupu(&t)
        .measurements()
        .iter()
        .find(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
        .map(|m| m.config.kind.clone())
        .expect("a transfer on pupu");
    t.st.visit(PUPU, |st| {
        st.rig.due.stack_on_create = Some("Stacked".into());
    });
    let m = meas(9, "Stacked", kind);
    let before = up(&t);
    let r = to(&mut t, PUPU, creation(Box::new(m.clone())));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(up(&t), before);
    let r = to(&mut t, PUPU, mirror(pupu_with(&m)));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(up(&t), before);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(t.visible().len() > 1, "the stack");
    let shows = |p: &PaneId| t.st.layout.view(*p).and_then(|v| v.meas) == Some(m.id);
    assert!(t.st.layout.panes().iter().all(shows));
    assert_eq!(t.st.layout.kind(t.st.layout.focus), PaneKind::Transfer);
    assert_eq!(t.st.rig.choice.own_panes, Some(m.id));
    let calls = layout_calls(&r);
    assert!(
        matches!(calls.as_slice(), [(PUPU, id, Some(_))] if *id == m.id),
        "{r:?}"
    );
}

/// A walk started on pupu, created while the first rig is shown: its pane opens on pupu's
/// screen once pupu is shown and a state lists it, never on the screen up; the toast says
/// whose walk it is. The setup window open on the screen up is the first rig's: it stays.
#[test]
fn a_walk_started_on_a_rig_away_opens_when_it_is_shown() {
    let mut t = two_mirrored();
    t.key("Shift+W");
    t.key("Enter");
    assert!(
        matches!(t.st.overlay, Overlay::WalkSetup(_)),
        "{:?}",
        t.st.overlay
    );
    let before = up(&t);
    let w = super::super::walk::mains();
    to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w.clone())));
    assert_eq!(up(&t), before);
    assert!(
        matches!(t.st.overlay, Overlay::WalkSetup(_)),
        "{:?}",
        t.st.overlay
    );
    assert!(t.last_toast().starts_with("pupu"), "{}", t.last_toast());
    t.key("Esc");
    pick(&mut t, RigRow::Rig(PUPU));
    assert_ne!(
        t.st.layout.focus_kind(),
        PaneKind::Walk,
        "no state lists it yet"
    );
    let mut s = with_spl();
    s.walks = vec![w.clone()];
    to(&mut t, PUPU, mirror(s));
    assert_eq!(t.st.layout.focus_kind(), PaneKind::Walk);
    assert_eq!(
        t.st.layout.view(t.st.layout.focus).and_then(|v| v.walk),
        Some(w.id)
    );
}

/// Pupu's link says its network was turned off while the first rig is shown: the toast
/// names pupu, not the rig shown.
#[test]
fn a_rig_away_turned_off_is_named() {
    let mut t = two_mirrored();
    to(
        &mut t,
        PUPU,
        ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::NetworkOff,
            target: "pupu".into(),
            error: "network off".into(),
            retry_in: std::time::Duration::from_secs(2),
        },
    );
    assert!(
        t.last_toast()
            .ends_with(&ac2_scene::network::network_off_toast("pupu")),
        "{}",
        t.last_toast()
    );
}

/// Pupu's stream opened from its dialog, the daemon's state showing it once the first rig
/// is shown: what to measure is asked when pupu is shown, on pupu, never over the screen up.
#[test]
fn what_to_measure_is_asked_when_the_rig_is_shown() {
    let mut t = two_mirrored();
    let mut empty = with_spl();
    empty.measurements.clear();
    to(&mut t, PUPU, mirror(empty));
    // Pupu's stream opened from a new session's audio setup.
    let slot = pupu(&t).slot;
    t.st.rig_in_slot_mut(slot)
        .expect("pupu")
        .due
        .choose_after_open = true;
    to(&mut t, PUPU, ConnEvent::StreamOpened);
    assert_eq!(t.st.overlay, Overlay::None);
    assert!(pupu(&t).due.choose_when_open, "waits for pupu");
    pick(&mut t, RigRow::Rig(PUPU));
    assert!(
        matches!(t.st.overlay, Overlay::Choose(_)),
        "{:?}",
        t.st.overlay
    );
    assert_eq!(t.st.window_rig, Some(PUPU));
}
