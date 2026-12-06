//! A rig coming on screen by the same daemon reached twice is shown as any switch shows
//! it, and what the message asked of the link it closes goes to the rig now shown; an
//! ambiguous first arrival found while a rig is in the background is said, and X there
//! once shown opens the candidate list.

use super::rig_away_layout::pupu_edited_away;
use super::rig_away_link::stored_meters;
use super::rig_away_order::{meter, on_its_own_screen, pupu_with};
use super::rig_freq_layout::layout_calls;
use super::*;
use ac2_scene::plate::{PlateHover, PlateKind};

/// The rig shown says hello as pupu.
fn pupu_again() -> ConnEvent {
    ConnEvent::Connected {
        target: "pupu again".into(),
        server: "ac2d test".into(),
        client_id: ClientId("c3".into()),
        rig_id: PUPU,
        name: "pupu".into(),
    }
}

fn key(t: &mut T, k: &str) -> Vec<(RigId, Request)> {
    t.st.update(Msg::Key(Chord::parse(k).expect(k)), &t.keys)
}

/// Pupu takes the screen as the same daemon reached twice, the screen up its measurement's
/// own panes: the layout another client gave them meanwhile goes up, a plate hovered on the
/// screen left is not hovered, and the operator's next edit is one undo step stored once,
/// on pupu.
#[test]
fn a_held_rig_taking_the_screen_is_shown_as_a_switch_shows_it() {
    let mut t = two_mirrored();
    let (meas, _, theirs) = pupu_edited_away(&mut t);
    own_panes_up(&mut t, meas);
    let hover = PlateHover {
        kind: PlateKind::Legend,
        grip: false,
    };
    t.st.pane_local.plate_hover = Some((t.st.layout.focus, hover));
    let r = to(&mut t, RIG, pupu_again());
    assert_eq!(t.st.active(), PUPU);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), theirs);
    assert!(!t.st.rig.due.theirs_on_show);
    assert_eq!(t.st.pane_local.plate_hover, None);
    assert!(t.st.others.switch_watch.is_none());
    let undo = t.st.history.undo_len();
    let r = key(&mut t, "N");
    let calls = layout_calls(&r);
    assert!(
        matches!(calls.as_slice(), [(PUPU, id, Some(_))] if *id == meas),
        "{r:?}"
    );
    assert_eq!(t.st.history.undo_len(), undo + 1);
}

/// A window open when the rig shown says hello as pupu holds the switch; the key that
/// closes it (X with the candidate list up: the list closes, the finder runs again) lets
/// pupu take the screen, and the finder is asked of pupu: the link it was asked of closes
/// as the same daemon.
#[test]
fn a_window_closed_on_a_rig_reached_twice_hands_its_request_to_the_rig_held() {
    let mut t = two_mirrored();
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    assert!(matches!(t.st.overlay, Overlay::DelayPick(_)));
    to(&mut t, RIG, pupu_again());
    assert_eq!(t.st.active(), RIG, "held while the window is open");
    let r = key(&mut t, "X");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.active(), PUPU);
    assert!(
        r.iter()
            .any(|(rig, q)| *rig == PUPU && matches!(q, Request::FindDelay { .. })),
        "{r:?}"
    );
}

/// An ambiguous first arrival found for pupu while it is in the background (X pressed on
/// a pane pinned to pupu): the candidate list is a window, which acts on the rig shown, so
/// none opens; a warning names pupu and asks to switch to it; no delay is inserted or
/// changed.
#[test]
fn an_ambiguous_arrival_on_a_rig_away_says_so() {
    let mut t = two_mirrored();
    let applied = |t: &mut T| {
        t.st.visit(PUPU, |st| st.delay(MeasId(1)).map(|d| d.applied))
            .flatten()
    };
    let before = applied(&mut t);
    assert!(before.is_some());
    let r = to(
        &mut t,
        PUPU,
        ConnEvent::DelayFound {
            meas: MeasId(1),
            pick: DelayPick::FirstArrival,
            finding: ambiguous(),
        },
    );
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(applied(&mut t), before);
    let toast = t.last_toast();
    let rig = t.st.rig_label(pupu(&t));
    assert!(toast.contains("ambiguous"), "{toast}");
    assert!(
        toast.ends_with(&ac2_scene::chrome::rig_window_elsewhere(&rig)),
        "{toast}"
    );
}

/// Switched to pupu as the warning asks, X on its measurement runs the finder again on
/// pupu, and the ambiguous answer opens the candidate list there; a pick inserts on pupu.
#[test]
fn an_ambiguous_arrival_away_is_picked_once_the_rig_is_shown() {
    let mut t = two_mirrored();
    let found_away = ConnEvent::DelayFound {
        meas: MeasId(1),
        pick: DelayPick::FirstArrival,
        finding: ambiguous(),
    };
    to(&mut t, PUPU, found_away.clone());
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.layout.focus_kind(), PaneKind::Transfer);
    let r = key(&mut t, "X");
    assert!(
        matches!(
            r.as_slice(),
            [(
                PUPU,
                Request::FindDelay {
                    meas: MeasId(1),
                    pick: DelayPick::FirstArrival,
                    ..
                }
            )]
        ),
        "{r:?}"
    );
    to(&mut t, PUPU, found_away);
    let Overlay::DelayPick(c) = &t.st.overlay else {
        panic!("no candidate list: {:?}", t.st.overlay);
    };
    assert_eq!(c.rows().len(), 3);
    let r = key(&mut t, "2");
    let on_pupu: Vec<Request> = r
        .into_iter()
        .map(|(rig, q)| {
            assert_eq!(rig, PUPU);
            q
        })
        .collect();
    assert_eq!(inserted(&on_pupu), Some(DelayPick::Ranked { index: 1 }));
}

/// A layout edit made on the rig shown after it said hello as pupu, its call still out on
/// that link, when the key closing the window lets pupu take the screen: pupu stores it
/// over its own link, once, and its reply is matched there.
#[test]
fn a_layout_edit_out_on_a_rig_reached_twice_is_stored_by_the_rig_held() {
    let mut t = two_mirrored();
    t.st.update(Msg::SelectMeas(MeasId(1)), &t.keys);
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    to(&mut t, RIG, pupu_again());
    let r = key(&mut t, "N");
    let out = layout_calls(&r);
    let [(_, MeasId(1), Some(sent))] = out.as_slice() else {
        panic!("{r:?}");
    };
    // In flight on the link closing, not answered: taken over, the same layout.
    assert_eq!(t.st.rig.layout_queue.calls.len(), 1);
    let r = key(&mut t, "X");
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rigs().filter(|r| r.id == PUPU).count(), 1);
    let calls = layout_calls(&r);
    assert!(
        matches!(calls.as_slice(), [(PUPU, MeasId(1), Some(l))] if l == sent),
        "{r:?}"
    );
    let what = r
        .iter()
        .find_map(|(_, q)| match q {
            Request::Call {
                cmd: Command::MeasLayout { .. },
                what,
            } => Some(what.clone()),
            _ => None,
        })
        .expect("the call");
    to(
        &mut t,
        PUPU,
        ConnEvent::Reply {
            what,
            result: Err("refused".into()),
        },
    );
    assert!(t.st.rig.layout_queue.calls.is_empty(), "the reply matched");
}

/// A meter answered on the rig shown after it said hello as pupu (its link still the
/// rig's own until the window closes): pupu, taking the screen, keeps it up as its own and stores it once listed.
#[test]
fn a_make_answered_on_a_rig_reached_twice_is_stored_by_the_rig_held() {
    let mut t = two_mirrored();
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    to(&mut t, RIG, pupu_again());
    t.st.rig.due.pane_on_create = Some("First".into());
    let a = meter(9, "First");
    to(&mut t, RIG, creation(Box::new(a.clone())));
    on_its_own_screen(&t, &a);
    key(&mut t, "Esc");
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rigs().filter(|r| r.id == PUPU).count(), 1);
    on_its_own_screen(&t, &a);
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert!(
        matches!(layout_calls(&r).as_slice(), [(PUPU, id, Some(_))] if *id == a.id),
        "{r:?}"
    );
}

/// The screen up made measurement `meas`'s own panes on the rig shown, its store answered.
fn own_panes_up(t: &mut T, meas: MeasId) {
    let r = t.st.update(Msg::SelectMeas(meas), &t.keys);
    for (_, q) in r {
        if let Request::Call {
            cmd: Command::MeasLayout { .. },
            what,
        } = q
        {
            to(
                t,
                RIG,
                ConnEvent::Reply {
                    what,
                    result: Ok(()),
                },
            );
        }
    }
    assert_eq!(t.st.rig.choice.own_panes, Some(meas));
}

/// Pupu takes a screen up that is no measurement's own panes: it stays up as it is, and
/// pupu's own panes, on the screen it kept, are not taken for it — the layout another
/// client gave them is not put up, nor is an edit stored on them.
#[test]
fn a_held_rig_taking_a_screen_of_no_measurement_leaves_it_as_it_is() {
    let mut t = two_mirrored();
    pupu_edited_away(&mut t);
    assert_eq!(t.st.rig.choice.own_panes, None);
    let before = t.st.pane_layout();
    to(&mut t, RIG, pupu_again());
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rig.choice.own_panes, None);
    assert_eq!(t.st.pane_layout(), before);
    assert!(!t.st.rig.due.theirs_on_show);
    let r = key(&mut t, "N");
    assert!(layout_calls(&r).is_empty(), "{r:?}");
}

/// A meter made on pupu, its screen of its own left up there before it was listed; then
/// the rig shown says hello as pupu: that screen, superseded by the one up, is set aside
/// as the meter's and stored once listed, and the screen up is stored on nothing.
#[test]
fn a_made_screen_left_on_the_held_rig_is_stored_as_it_was() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    t.st.rig.due.pane_on_create = Some("First".into());
    let a = meter(9, "First");
    to(&mut t, PUPU, creation(Box::new(a.clone())));
    on_its_own_screen(&t, &a);
    pick(&mut t, RigRow::Rig(RIG));
    let up = t.st.pane_layout();
    to(&mut t, RIG, pupu_again());
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.pane_layout(), up);
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    assert_eq!(stored_meters(&r), vec![(a.id, vec![Some(a.id)])], "{r:?}");
    assert_eq!(t.st.rig.due.made, Default::default());
}
