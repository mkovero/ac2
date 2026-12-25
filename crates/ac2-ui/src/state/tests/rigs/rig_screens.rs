//! Each rig keeps its own screen: a switch swaps to that rig's, and back restores the one
//! left.

use super::*;
use ac2_scene::meas_list::TreeKey;

/// A screen: the split, what each pane shows, the focus and whether one pane is alone
/// (the pane id counter runs on across screens).
fn panes_of(l: &Layout) -> (PaneNode, BTreeMap<PaneId, View>, PaneId, bool) {
    (l.root.clone(), l.views.clone(), l.focus, l.maximized)
}

/// Each rig keeps its own screen. A switch puts the other rig's on screen — shown for the
/// first time, the panes of its first measurement, as that row brings them, stored on it
/// — and none of the panes left; back, the screen left is there exactly: the split, the
/// focus, what each pane shows, whose own panes they are and its undo steps.
#[test]
fn a_switch_swaps_to_that_rigs_screen_and_back() {
    let mut t = two_mirrored();
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    t.key("N");
    t.key("G");
    let left = t.st.layout.clone();
    let owner = t.st.rig.choice.own_panes;
    assert_eq!(owner, Some(MeasId(2)));
    let steps = t.st.history.undo_len();
    assert!(steps > 0);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.active(), PUPU);
    let panes = t.st.visible_panes();
    assert!(
        panes.iter().all(|p| !left.views.contains_key(p)),
        "{panes:?}"
    );
    assert!(panes.iter().all(|p| t.st.pane_ours(*p)));
    let first = t.st.tree_meas_order()[0];
    assert_eq!(t.st.rig.selected, Some(first));
    assert!(
        panes
            .iter()
            .all(|p| t.st.pane_meas(*p).map(|m| m.id) == Some(first)),
        "pupu's first measurement on every pane"
    );
    let sent: Vec<(RigId, MeasId)> = r
        .iter()
        .filter_map(|(rig, q)| match q {
            Request::Call {
                cmd: Command::MeasLayout { meas, .. },
                ..
            } => Some((*rig, *meas)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(PUPU, first)], "its first panes, stored on pupu");
    let pupus = t.st.layout.clone();
    // The switch is no step of the history, and the steps made on a screen are its own:
    // undo here takes back nothing of the screen left.
    assert_eq!(t.st.history.undo_len(), 0);
    t.key("Ctrl+Z");
    assert_eq!(panes_of(&t.st.layout), panes_of(&pupus));
    pick(&mut t, RigRow::Rig(RIG));
    assert_eq!(t.st.history.undo_len(), steps);
    assert_eq!(
        panes_of(&t.st.layout),
        panes_of(&left),
        "the screen left, exactly"
    );
    assert_eq!(t.st.rig.choice.own_panes, owner);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(
        panes_of(&t.st.layout),
        panes_of(&pupus),
        "pupu's screen as it was left"
    );
    assert!(r.is_empty(), "nothing stored again: {r:?}");
}

/// A rig with no measurement shown for the first time: one empty pane.
#[test]
fn a_rig_without_measurements_starts_on_an_empty_pane() {
    let mut t = two_rigs();
    to(&mut t, PUPU, mirror(recorded::empty_state()));
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.active(), PUPU);
    let [p] = t.st.visible_panes()[..] else {
        panic!("one pane: {:?}", t.st.visible_panes())
    };
    assert!(t.st.layout.view(p).is_some_and(|v| !v.has_content()));
}

/// A rig shown before it listed anything (just connected) gets its first measurement's
/// panes when it lists one.
#[test]
fn a_rig_shown_before_its_state_gets_its_first_screen_then() {
    let mut t = two_rigs();
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.visible_panes().len(), 1);
    to(&mut t, PUPU, mirror(with_spl()));
    let first = t.st.tree_meas_order()[0];
    let panes = t.st.visible_panes();
    assert!(
        panes
            .iter()
            .all(|p| t.st.pane_meas(*p).map(|m| m.id) == Some(first)),
        "{panes:?}"
    );
    assert_eq!(t.st.rig.choice.own_panes, Some(first));
}

/// A pane showing a curve of another rig (its row dragged there) belongs to the screen it
/// is on: it is not on the other rig's screen, and comes back with its own, still that
/// rig's.
#[test]
fn a_dragged_in_pane_travels_with_its_screen() {
    let (mut t, p) = two_lists();
    drop_pupu(&mut t, p);
    let pinned = *t.st.layout.view(p).expect("pane");
    assert_eq!(pinned.rig, PaneRig::Rig(PUPU));
    let left = t.st.layout.clone();
    pick(&mut t, RigRow::Rig(PUPU));
    assert!(t.st.layout.view(p).is_none(), "not on pupu's screen");
    pick(&mut t, RigRow::Rig(RIG));
    assert_eq!(panes_of(&t.st.layout), panes_of(&left));
    assert_eq!(*t.st.layout.view(p).expect("pane"), pinned);
    assert_eq!(
        t.st.pane_title(p),
        format!("pupu · {}", PaneKind::Spectrum.title())
    );
}

/// A spectrum's level range set by hand is there again when its row is chosen again, on the
/// rig first shown and on the other: a frame of the rig in the background, in before the
/// next one of the rig shown, does not make its pane frame the curve afresh.
#[test]
fn a_level_range_set_by_hand_outlasts_the_other_rigs_frames() {
    for (shown, away) in [(PUPU, RIG), (RIG, PUPU)] {
        let mut t = two_mirrored();
        let row = |t: &mut T, meas: u32| {
            let m = Msg::OnRig(shown, Box::new(Msg::SelectMeas(MeasId(meas))));
            t.st.update(m, &t.keys);
            assert_eq!(t.st.active(), shown);
        };
        row(&mut t, 2);
        to(&mut t, shown, spectrum_at(1, -20.0));
        t.st.update(Msg::Key(Chord::parse("Ctrl+I").expect("a chord")), &t.keys);
        let set = t.st.operator_levels(t.st.layout.focus);
        assert_ne!(set, Default::default(), "a range set by hand");
        row(&mut t, 1);
        row(&mut t, 2);
        let p = t.st.layout.focus;
        assert_eq!(t.st.operator_levels(p), set, "back with the row");
        to(&mut t, away, levels(-3.0));
        to(&mut t, shown, spectrum_at(2, -20.0));
        assert_eq!(
            t.st.operator_levels(p),
            set,
            "{shown:?}: kept over {away:?}'s frame"
        );
    }
}

/// Measurement 2's row of the shown rig chosen, its screen one pane showing it.
fn alone_on_sub(t: &mut T) -> PaneId {
    t.st.update(Msg::SelectMeas(MeasId(2)), &t.keys);
    let own = *(t.st.layout.panes().iter())
        .find(|p| t.st.pane_meas(**p).is_some_and(|m| m.id == MeasId(2)))
        .expect("its pane");
    for p in t.st.layout.panes() {
        if p != own {
            t.st.update(Msg::FocusPane(p), &t.keys);
            t.st.update(Msg::Key(Chord::parse("Q").expect("Q")), &t.keys);
        }
    }
    assert_eq!(t.st.layout.panes(), [own]);
    t.st.update(Msg::FocusPane(own), &t.keys);
    own
}

/// The chosen measurement's own pane closed (Q) beside one showing another measurement:
/// what is left is its screen, on the rig first shown and on the other, stored on that rig
/// alone; a level range set after it is stored too, and the row brings both back.
#[test]
fn a_screen_left_without_its_own_pane_comes_back_so() {
    for (shown, away) in [(PUPU, RIG), (RIG, PUPU)] {
        let mut t = two_mirrored();
        let row = |t: &mut T, rig: RigId, meas: u32| {
            let m = Msg::OnRig(rig, Box::new(Msg::SelectMeas(MeasId(meas))));
            t.st.update(m, &t.keys)
        };
        let key = |t: &mut T, k: &str| {
            t.st.update(Msg::Key(Chord::parse(k).expect("a chord")), &t.keys)
        };
        row(&mut t, away, 1);
        row(&mut t, shown, 2);
        let own = alone_on_sub(&mut t);
        key(&mut t, "N");
        let guest = t.st.layout.focus;
        assert_ne!(own, guest);
        let guest_row = TreeKey::Meas(MeasId(1));
        t.drag_drop(
            DragItem::Row {
                rig: shown,
                key: guest_row,
            },
            guest,
            None,
        );
        t.st.update(Msg::FocusPane(own), &t.keys);
        key(&mut t, "Q");
        assert_eq!(t.st.layout.panes(), [guest]);
        let left = t.st.pane_layout();
        for other in [(shown, 1), (away, 1)] {
            row(&mut t, other.0, other.1);
            assert_ne!(t.st.pane_layout(), left, "another screen");
            row(&mut t, shown, 2);
            assert_eq!(t.st.pane_layout(), left, "{shown:?}: the guest alone");
        }
        key(&mut t, "Ctrl+I");
        let set = t.st.pane_layout();
        assert_ne!(set, left, "a level range set");
        for _ in 0..40 {
            t.st.update(
                Msg::Tick {
                    now_s: t.st.now_s + 0.05,
                    dt_s: 0.05,
                },
                &t.keys,
            );
        }
        row(&mut t, away, 1);
        assert!(t.st.pane_layout() != set);
        row(&mut t, shown, 2);
        assert_eq!(t.st.pane_layout(), set, "{shown:?}: with its range");
    }
}

/// Only a pane of another rig left on the chosen measurement's screen: that pane is stored
/// in no measurement, and the screen stays the chosen one's, so its row dragged back in is
/// stored on it.
#[test]
fn a_screen_of_another_rigs_pane_alone_is_stored_once_it_shows_its_own_rig() {
    use super::rig_freq_layout::layout_calls;
    let mut t = two_mirrored();
    let row = |rig, meas| DragItem::Row {
        rig,
        key: TreeKey::Meas(MeasId(meas)),
    };
    let p = alone_on_sub(&mut t);
    t.drag_drop(row(PUPU, 2), p, None);
    assert!(!t.st.pane_ours(p), "pupu's pane alone");
    let kept = t.st.own_layout(MeasId(2)).expect("its layout");
    assert_eq!(kept.panes().len(), 1);
    let r = t.st.update(
        Msg::Zoom {
            about_hz: 1_000.0,
            factor: 2.0,
        },
        &t.keys,
    );
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    for i in 1..40 {
        let tick = Msg::Tick {
            now_s: f64::from(i) * 0.05,
            dt_s: 0.05,
        };
        assert!(layout_calls(&t.st.update(tick, &t.keys)).is_empty());
    }
    assert_eq!(
        t.st.own_layout(MeasId(2)),
        Some(kept),
        "pupu's pane is not in it"
    );
    t.drag_drop(row(RIG, 2), p, None);
    assert_eq!(t.st.own_layout(MeasId(2)), Some(t.st.pane_layout()));
    assert!(t.st.pane_ours(p));
}
