//! What was made is let go when it can no longer be what it was: an id another daemon
//! may reuse, one the daemon's state no longer (or never) lists, a screen the operator put
//! something else on. An edit of the operator's before the listing is stored once.

use super::rig_away_link::{lost, stored_meters};
use super::rig_away_order::{
    answered_away, made_away, meter, nothing_pending, on_its_own_screen, pupu_with,
};
use super::rig_freq_layout::{layout_calls, tick};
use super::*;

/// A state of pupu's of a later revision than any before: it holds what is made by then.
fn later(state: State) -> ConnEvent {
    at_rev(state, 11)
}

/// A state of pupu's of revision `rev`.
fn at_rev(state: State, rev: u64) -> ConnEvent {
    let ConnEvent::Mirror(v) = mirror(state) else {
        unreachable!("a mirror")
    };
    let mut v = (*v).clone();
    v.rev = Rev(rev);
    ConnEvent::Mirror(Arc::new(v))
}

/// Pupu shown once and left, so its first screen is stored and kept.
fn pupu_left(t: &mut T) -> (PaneNode, BTreeMap<PaneId, View>) {
    pick(t, RigRow::Rig(PUPU));
    let left = (t.st.layout.root.clone(), t.st.layout.views.clone());
    pick(t, RigRow::Rig(RIG));
    left
}

/// A meter answered on a fresh link before its daemon's first state, then that daemon gone
/// (the link lost again) and another reached, which lists its own measurement under the
/// same id: nothing opens on it and nothing is stored on it.
#[test]
fn an_answer_of_a_daemon_gone_before_its_first_state_is_let_go() {
    let mut t = two_mirrored();
    let left = pupu_left(&mut t);
    lost(&mut t);
    answered_away(&mut t, 9, "First");
    lost(&mut t);
    let theirs = meter(9, "Another daemon's");
    to(
        &mut t,
        PUPU,
        mirror_of(pupu_with(&[&theirs]), 2, Some("c1")),
    );
    nothing_pending(&t);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
}

/// A meter answered, then the daemon's next state does not list it (deleted by another
/// client before it was ever listed): nothing waits and nothing opens.
#[test]
fn a_measurement_never_listed_is_let_go() {
    let mut t = two_mirrored();
    let (_, left) = made_away(&mut t, 9, "First");
    to(&mut t, PUPU, mirror(with_spl()));
    assert_eq!(
        pupu(&t).due.made.away.len(),
        1,
        "a state older than the creation says nothing"
    );
    to(&mut t, PUPU, later(with_spl()));
    nothing_pending(&t);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
}

/// On the rig shown: a meter's screen up, the next state not listing it — the screen stays
/// as it is, and nothing is stored when a later state lists the id.
#[test]
fn a_made_screen_never_listed_is_not_stored_later() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let a = meter(9, "First");
    t.st.rig.due.pane_on_create = Some("First".into());
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    to(&mut t, PUPU, later(with_spl()));
    assert_eq!(t.st.rig.due.made, Default::default());
    assert_eq!(t.st.rig.pending.select, None);
    let r = to(&mut t, PUPU, later(pupu_with(&[&a])));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
}

/// A walk started away that no state lists: no pane opens for it, and another daemon
/// reached at its address lets it go.
#[test]
fn a_walk_never_listed_opens_nothing() {
    let mut t = two_mirrored();
    let left = pupu_left(&mut t);
    let w = super::super::walk::mains();
    to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w)));
    // A walk's answer carries no revision: a later state without it says nothing.
    to(&mut t, PUPU, later(with_spl()));
    assert_eq!(pupu(&t).due.made.away.len(), 1);
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
    // Another daemon at pupu's address: its walk of that id is another walk.
    let mut s = with_spl();
    s.walks = vec![super::super::walk::mains()];
    let r = to(&mut t, PUPU, mirror_of(s, 2, Some("c1")));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
    assert_eq!(t.st.rig.due.made, Default::default());
}

/// The operator puts another measurement's row on the made screen before it is listed:
/// that screen is no longer the meter's, so nothing is stored for the meter — neither when
/// listed, nor when another made one takes the screen after.
#[test]
fn a_made_screen_replaced_by_hand_is_not_stored() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let (a, b) = (meter(9, "First"), meter(10, "Second"));
    t.st.rig.due.pane_on_create = Some("First".into());
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    t.st.update(Msg::SelectMeas(MeasId(4)), &t.keys);
    assert_ne!(t.st.rig.choice.own_panes, Some(a.id));
    t.st.rig.due.pane_on_create = Some("Second".into());
    to(&mut t, PUPU, creation(Box::new(b.clone())));
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a, &b])));
    let ids: Vec<MeasId> = stored_meters(&r).into_iter().map(|(m, _)| m).collect();
    assert_eq!(ids, vec![b.id], "{r:?}");
}

/// The operator splits the made screen before it is listed: nothing can be stored yet;
/// the listing stores it once, as it is then, and its rest stores nothing more.
#[test]
fn an_edit_of_a_made_screen_before_its_listing_is_stored_once() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let a = meter(9, "First");
    t.st.rig.due.pane_on_create = Some("First".into());
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    let mut now = 0.0;
    let r =
        t.st.update(Msg::Key(Chord::parse("N").expect("N")), &t.keys);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert!(layout_calls(&tick(&mut t, &mut now)).is_empty());
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert_eq!(
        stored_meters(&r),
        vec![(a.id, vec![Some(a.id), Some(a.id)])],
        "{r:?}"
    );
    for _ in 0..3 {
        let r = tick(&mut t, &mut now);
        assert!(layout_calls(&r).is_empty(), "{r:?}");
    }
    on_its_own_screen_split(&t, &a);
}

/// Two panes up, both showing meter `m`, its own.
fn on_its_own_screen_split(t: &T, m: &Measurement) {
    assert_eq!(t.visible().len(), 2);
    assert_eq!(t.st.rig.choice.own_panes, Some(m.id));
}

/// A walk started right after a meter on the rig shown splits off its screen at once.
#[test]
fn a_walk_after_a_make_splits_at_once() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let a = meter(9, "First");
    t.st.rig.due.pane_on_create = Some("First".into());
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    on_its_own_screen(&t, &a);
    let w = super::super::walk::mains();
    to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w)));
    assert_eq!(t.visible().len(), 2);
    assert_eq!(t.st.layout.focus_kind(), PaneKind::Walk);
}

/// Meter `id` answered as made by the commit of revision 12, a state of revision 11 still
/// to come: another client's commit landed between the state mirrored and the creation.
fn made_at_12(id: u32) -> (Measurement, ConnEvent) {
    let m = Measurement {
        rev: Rev(12),
        ..meter(id, "First")
    };
    (m.clone(), ConnEvent::MeasCreated(Box::new(m)))
}

/// Replies and states travel apart: a state older than the creation, mirrored after its
/// reply, does not list it yet and lets nothing go; the creation's state stores the made
/// screen once, the meter selected and its screen kept. Shown or away alike.
#[test]
fn a_state_older_than_the_creation_lets_nothing_go() {
    for away in [true, false] {
        let mut t = two_mirrored();
        let (a, created) = made_at_12(9);
        if away {
            pupu_left(&mut t);
            t.st.visit(PUPU, |st| st.rig.due.pane_on_create = Some("First".into()));
        } else {
            pick(&mut t, RigRow::Rig(PUPU));
            t.st.rig.due.pane_on_create = Some("First".into());
        }
        to(&mut t, PUPU, created);
        to(&mut t, PUPU, at_rev(with_spl(), 11));
        assert_eq!(pupu(&t).pending.select, Some(a.id), "away {away}");
        let mut r = to(&mut t, PUPU, at_rev(pupu_with(&[&a]), 12));
        if away {
            assert!(layout_calls(&r).is_empty(), "{r:?}");
            r = pick(&mut t, RigRow::Rig(PUPU));
        }
        assert_eq!(
            stored_meters(&r),
            vec![(a.id, vec![Some(a.id)])],
            "away {away}: {r:?}"
        );
        assert_eq!(t.st.rig.selected, Some(a.id), "away {away}");
        on_its_own_screen(&t, &a);
        assert_eq!(t.st.rig.due.made, Default::default(), "away {away}");
    }
}

/// A transfer made for its stack on the rig shown, then another row picked before it is
/// listed: the screen up is that row's, and the listing lays nothing out on it.
#[test]
fn a_stack_screen_left_before_its_listing_lays_out_nothing() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let kind =
        t.st.rig
            .measurements()
            .iter()
            .find(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
            .map(|m| m.config.kind.clone())
            .expect("a transfer on pupu");
    t.st.rig.due.stack_on_create = Some("Stacked".into());
    let m = meas(9, "Stacked", kind);
    to(&mut t, PUPU, creation(Box::new(m.clone())));
    t.st.update(Msg::SelectMeas(MeasId(4)), &t.keys);
    let before = (t.st.layout.root.clone(), t.st.layout.views.clone());
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&m])));
    assert!(
        !layout_calls(&r).iter().any(|(_, id, _)| *id == m.id),
        "{r:?}"
    );
    assert_eq!(
        (t.st.layout.root.clone(), t.st.layout.views.clone()),
        before
    );
}

/// A meter made with no screen of its own (the panes up become its own), then those panes
/// edited before it is listed: with a pane picking it, the edit is kept and stored once
/// listed; with none, they are no layout of its, as once listed, and stop being its own.
#[test]
fn an_edit_of_panes_made_own_before_the_listing_is_stored() {
    for picked in [true, false] {
        let mut t = two_mirrored();
        pick(&mut t, RigRow::Rig(PUPU));
        let a = meter(9, "First");
        to(&mut t, PUPU, creation(Box::new(a.clone())));
        assert_eq!(t.st.rig.choice.own_panes, Some(a.id));
        if picked {
            let f = t.st.layout.focus;
            t.st.layout.view_mut(f).expect("the pane focused").meas = Some(a.id);
        }
        let r =
            t.st.update(Msg::Key(Chord::parse("N").expect("N")), &t.keys);
        assert!(layout_calls(&r).is_empty(), "{r:?}");
        let panes = t.visible().len();
        let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
        let calls = layout_calls(&r);
        if picked {
            let [(PUPU, id, Some(l))] = calls.as_slice() else {
                panic!("{r:?}");
            };
            assert_eq!(*id, a.id);
            assert_eq!(l.panes().len(), panes);
        } else {
            assert!(calls.is_empty(), "{r:?}");
            assert_eq!(t.st.rig.choice.own_panes, None);
        }
        assert_eq!(t.st.rig.due.made, Default::default(), "picked {picked}");
    }
}

/// A meter made on the rig shown, a walk split off its screen (the meter's set aside),
/// then the meter's pane closed before it is listed: the panes left show only the walk,
/// no layout of the meter's, so they are not its own and nothing is stored for it.
#[test]
fn a_made_screen_whose_pane_is_closed_before_its_listing_stores_nothing() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let a = meter(9, "First");
    t.st.rig.due.pane_on_create = Some("First".into());
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    let w = super::super::walk::mains();
    to(&mut t, PUPU, ConnEvent::WalkCreated(Box::new(w.clone())));
    let p =
        t.st.layout
            .panes()
            .into_iter()
            .find(|p| t.st.layout.view(*p).and_then(|v| v.meas) == Some(a.id))
            .expect("the meter's pane");
    t.st.layout.focus = p;
    let r =
        t.st.update(Msg::Command(crate::keys::CommandId::ClosePane), &t.keys);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.choice.own_panes, None);
    let mut s = pupu_with(&[&a]);
    s.walks = vec![w];
    let r = to(&mut t, PUPU, mirror(s));
    assert!(
        !layout_calls(&r).iter().any(|(_, id, _)| *id == a.id),
        "{r:?}"
    );
    assert_eq!(t.st.rig.due.made, Default::default());
}

/// A stack made on a blank screen (no pane opens for it until listed), then that screen
/// split by the operator into two empty panes before the listing: it is no longer the
/// screen the make left, and the listing lays nothing out on it.
#[test]
fn a_blank_screen_arranged_before_a_stack_is_listed_is_left_as_it_is() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let id = t.st.layout.fresh_id();
    let views = BTreeMap::from([(id, View::of(PaneKind::Transfer))]);
    t.st.layout.install(PaneNode::Leaf(id), views, id);
    t.st.rig.choice.own_panes = None;
    let kind =
        t.st.rig
            .measurements()
            .iter()
            .find(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
            .map(|m| m.config.kind.clone())
            .expect("a transfer on pupu");
    t.st.rig.due.stack_on_create = Some("Stacked".into());
    let m = meas(9, "Stacked", kind);
    to(&mut t, PUPU, creation(Box::new(m.clone())));
    assert_eq!(t.visible().len(), 1, "no pane opens before the listing");
    t.st.update(Msg::Command(crate::keys::CommandId::SplitPane), &t.keys);
    assert_eq!(t.visible().len(), 2);
    let before = (t.st.layout.root.clone(), t.st.layout.views.clone());
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&m])));
    assert!(
        !layout_calls(&r).iter().any(|(_, id, _)| *id == m.id),
        "{r:?}"
    );
    assert_eq!(
        (t.st.layout.root.clone(), t.st.layout.views.clone()),
        before
    );
}
