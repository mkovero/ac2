//! What a rig in the background made answered several times, or made and then lost, while
//! away: each comes in the order answered when the rig is shown, whichever way it comes
//! on screen, once; what the daemon no longer has opens nothing and stores nothing.

use super::rig_freq_layout::layout_calls;
use super::*;
use ac2_proto::model::layout as wire;

/// An SPL meter of id `id` called `name`, as pupu lists it.
pub(super) fn meter(id: u32, name: &str) -> Measurement {
    let kind = with_spl()
        .measurements
        .iter()
        .find(|m| m.id == MeasId(4))
        .map(|m| m.config.kind.clone())
        .expect("the test meter");
    meas(id, name, kind)
}

/// Pupu shown once and left (its first screen stored then), then a meter of id `id`
/// submitted from its form there and answered while the first rig is shown. Returns the
/// meter and pupu's screen as it was left.
pub(super) fn made_away(
    t: &mut T,
    id: u32,
    name: &str,
) -> (Measurement, (PaneNode, BTreeMap<PaneId, View>)) {
    pick(t, RigRow::Rig(PUPU));
    let left = (t.st.layout.root.clone(), t.st.layout.views.clone());
    pick(t, RigRow::Rig(RIG));
    let m = answered_away(t, id, name);
    (m, left)
}

/// A meter of id `id` called `name`, its form submitted on pupu, created while the first
/// rig is shown.
pub(super) fn answered_away(t: &mut T, id: u32, name: &str) -> Measurement {
    t.st.visit(PUPU, |st| st.rig.due.pane_on_create = Some(name.into()));
    let m = meter(id, name);
    let r = to(t, PUPU, creation(Box::new(m.clone())));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.active(), RIG);
    m
}

/// Pupu's state listing `ms` too.
pub(super) fn pupu_with(ms: &[&Measurement]) -> State {
    let mut s = with_spl();
    s.measurements.extend(ms.iter().map(|m| (*m).clone()));
    s
}

/// Nothing of pupu's waits to be shown.
pub(super) fn nothing_pending(t: &T) {
    let p = pupu(t);
    assert_eq!(p.due.made, Default::default());
    assert_eq!(p.pending.select, None);
}

/// The pane focused shows meter `m`, alone on the screen.
pub(super) fn on_its_own_screen(t: &T, m: &Measurement) {
    assert_eq!(t.visible().len(), 1);
    let f = t.st.layout.focus;
    assert_eq!(t.st.layout.kind(f), PaneKind::Spl);
    assert_eq!(t.st.layout.view(f).and_then(|v| v.meas), Some(m.id));
    assert_eq!(t.st.rig.choice.own_panes, Some(m.id));
}

/// Two meters answered while pupu is away, then listed: shown, pupu is on the second's
/// screen of its own, its panes the second's, and each meter's screen is stored on it,
/// in order, as each was up in turn. No undo step: a made screen is none when shown
/// either.
#[test]
fn two_measurements_made_away_open_in_order() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    let b = answered_away(&mut t, 10, "Second");
    to(&mut t, PUPU, mirror(pupu_with(&[&a, &b])));
    let r = pick(&mut t, RigRow::Rig(PUPU));
    on_its_own_screen(&t, &b);
    let calls = layout_calls(&r);
    let ids: Vec<(RigId, MeasId)> = calls.iter().map(|(r, m, _)| (*r, *m)).collect();
    assert_eq!(ids, vec![(PUPU, a.id), (PUPU, b.id)], "{r:?}");
    assert_eq!(t.st.history.undo_len(), 0);
    nothing_pending_shown(&t);
}

/// Nothing waits on the rig shown.
pub(super) fn nothing_pending_shown(t: &T) {
    assert_eq!(t.st.rig.due.made, Default::default());
}

/// A meter, then a walk, answered: the walk's pane is split off the meter's screen and
/// focused (on the rig shown at once; away, once a state lists the walk), and the meter's
/// screen is stored as it was before the walk came: the walk's pane is no part of the
/// meter's panes. The same whether pupu was away (shown before the listing) or shown all
/// along.
#[test]
fn a_measurement_then_a_walk_open_in_order() {
    for away in [true, false] {
        let mut t = two_mirrored();
        let w = super::super::walk::mains();
        let a = if away {
            let (a, _) = made_away(&mut t, 9, "First");
            to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w.clone())));
            let r = pick(&mut t, RigRow::Rig(PUPU));
            assert!(layout_calls(&r).is_empty(), "not listed yet: {r:?}");
            // No state lists the walk yet: its pane waits for one.
            on_its_own_screen(&t, &a);
            a
        } else {
            pick(&mut t, RigRow::Rig(PUPU));
            t.st.rig.due.pane_on_create = Some("First".into());
            let a = meter(9, "First");
            to(&mut t, PUPU, creation(Box::new(a.clone())));
            to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w.clone())));
            a
        };
        let mut s = pupu_with(&[&a]);
        s.walks = vec![w.clone()];
        let r = to(&mut t, PUPU, mirror(s));
        assert_eq!(t.visible().len(), 2, "away {away}");
        assert_eq!(t.st.layout.focus_kind(), PaneKind::Walk);
        assert_eq!(
            t.st.layout.view(t.st.layout.focus).and_then(|v| v.walk),
            Some(w.id)
        );
        assert_eq!(t.st.rig.choice.own_panes, Some(a.id));
        let calls = layout_calls(&r);
        let [(PUPU, id, Some(l))] = calls.as_slice() else {
            panic!("away {away}: {r:?}");
        };
        assert_eq!(*id, a.id);
        let kinds: Vec<_> = l.panes().iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [wire::PaneKind::Spl], "away {away}");
        assert_eq!(t.visible().len(), 2, "away {away}");
        nothing_pending_shown(&t);
    }
}

/// Opened once: shown, away and shown again, and the listing after the show, open and
/// store nothing more.
#[test]
fn what_was_made_away_opens_once() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "not listed yet: {r:?}");
    on_its_own_screen(&t, &a);
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert_eq!(layout_calls(&r).len(), 1, "{r:?}");
    let screen = (t.st.layout.root.clone(), t.st.layout.views.clone());
    pick(&mut t, RigRow::Rig(RIG));
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(
        (t.st.layout.root.clone(), t.st.layout.views.clone()),
        screen
    );
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
}

/// A meter made away, listed, then deleted by another client before pupu is shown: pupu
/// comes back on the screen it was left on, nothing is stored and nothing waits.
#[test]
fn a_measurement_made_away_and_deleted_opens_nothing() {
    let mut t = two_mirrored();
    let (a, left) = made_away(&mut t, 9, "First");
    to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    to(&mut t, PUPU, mirror(with_spl()));
    nothing_pending(&t);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
    assert_ne!(t.st.rig.choice.own_panes, Some(a.id));
}

/// A walk started away, then deleted before pupu is shown: no walk pane.
#[test]
fn a_walk_made_away_and_deleted_opens_nothing() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let left = (t.st.layout.root.clone(), t.st.layout.views.clone());
    pick(&mut t, RigRow::Rig(RIG));
    let w = super::super::walk::mains();
    let mut s = with_spl();
    s.walks = vec![w.clone()];
    to(&mut t, PUPU, mirror(s));
    to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w)));
    to(&mut t, PUPU, mirror(with_spl()));
    nothing_pending(&t);
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
}

/// The rig shown closed with pupu holding a meter made away: pupu takes the screen on
/// that meter's screen of its own.
#[test]
fn closing_the_rig_shown_brings_what_was_made_away() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    let r = pick(&mut t, RigRow::Close(RIG));
    assert_eq!(t.st.active(), PUPU);
    on_its_own_screen(&t, &a);
    assert!(
        matches!(layout_calls(&r).as_slice(), [(PUPU, id, Some(_))] if *id == a.id),
        "{r:?}"
    );
}

/// The rig shown says hello as pupu (the same daemon reached twice): pupu takes the screen
/// shown, and what it made away comes with it, stored on pupu.
#[test]
fn a_held_rig_taking_the_screen_brings_what_was_made_away() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    let r = to(
        &mut t,
        RIG,
        ConnEvent::Connected {
            target: "pupu again".into(),
            server: "ac2d test".into(),
            client_id: ClientId("c3".into()),
            rig_id: PUPU,
            name: "pupu".into(),
        },
    );
    assert_eq!(t.st.active(), PUPU);
    on_its_own_screen(&t, &a);
    assert!(
        matches!(layout_calls(&r).as_slice(), [(PUPU, id, Some(_))] if *id == a.id),
        "{r:?}"
    );
}

/// Pupu's stream opened before its state is mirrored: shown meanwhile, nothing is asked
/// yet and the question still waits; it is asked once the state shows the stream.
#[test]
fn what_to_measure_waits_for_the_rigs_state() {
    let mut t = two_rigs();
    // Pupu's stream opened from a new session's audio setup.
    let slot = pupu(&t).slot;
    t.st.rig_in_slot_mut(slot)
        .expect("pupu")
        .due
        .choose_after_open = true;
    to(&mut t, PUPU, ConnEvent::StreamOpened);
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.overlay, Overlay::None);
    assert!(t.st.rig.due.choose_when_open);
    let mut empty = with_spl();
    empty.measurements.clear();
    t.conn(mirror(empty));
    assert!(
        matches!(t.st.overlay, Overlay::Choose(_)),
        "{:?}",
        t.st.overlay
    );
}
