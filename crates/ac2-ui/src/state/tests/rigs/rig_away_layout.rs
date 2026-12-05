//! Another client's layout edit of a rig in the background waits for the rig to be shown:
//! the switch puts it up before anything else of that message, so an operator's edit in
//! the same message lands on top; an edit of this app's made since is newer and wins; the
//! switch alone stores nothing.

use super::rig_freq_layout::{layout_calls, pupu_laid_out, pupu_state, tick, with_freq};
use super::*;
use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout::AxisSpan;
use ac2_scene::meas_list::TreeKey;

fn span(lo: f64, hi: f64) -> Option<AxisSpan> {
    Some(AxisSpan { lo, hi })
}

/// Pupu laid out and away, then another client's edit of its own panes' layout (another
/// frequency range): returns the measurement, the layout as left and theirs.
fn pupu_edited_away(t: &mut T) -> (MeasId, PaneLayout, PaneLayout) {
    let (meas, l) = pupu_laid_out(t);
    let theirs = with_freq(&l, span(300.0, 3_000.0));
    let r = to(t, PUPU, mirror(pupu_state(48_000, meas, Some(&theirs))));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert!(pupu(t).due.theirs_on_show, "waits for pupu to be shown");
    (meas, l, theirs)
}

/// Each layout call of the shown rig in `r` answered and mirrored, as the daemon does.
fn settle_shown(t: &mut T, r: &[(RigId, Request)]) {
    for (rig, q) in r {
        let Request::Call {
            cmd: Command::MeasLayout { meas, layout },
            what,
        } = q
        else {
            continue;
        };
        assert_eq!(*rig, RIG, "{q:?}");
        t.conn(ConnEvent::Reply {
            what: what.clone(),
            result: Ok(()),
        });
        let (meas, layout) = (*meas, layout.clone());
        t.remirror(|s| {
            for m in &mut s.measurements {
                if m.id == meas {
                    m.layout = layout.clone();
                }
            }
        });
    }
}

/// Shown again, pupu's screen is the layout another client gave it; nothing is stored
/// back. Two edits while away: the newest is shown.
#[test]
fn a_rig_shown_takes_the_newest_layout_made_while_away() {
    let mut t = two_mirrored();
    let (meas, l, _) = pupu_edited_away(&mut t);
    let newest = with_freq(&l, span(400.0, 4_000.0));
    to(
        &mut t,
        PUPU,
        mirror(pupu_state(48_000, meas, Some(&newest))),
    );
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), newest);
    assert!(!t.st.rig.due.theirs_on_show);
    let r = pick(&mut t, RigRow::Rig(RIG));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
}

/// A row of pupu dropped on another of its rows (the math dialog, pupu shown first): the
/// layout made while away is up before the drop, which opens its dialog over it.
#[test]
fn a_drop_onto_a_rig_away_lands_on_the_layout_made_meanwhile() {
    let mut t = two_mirrored();
    let (meas, _, theirs) = pupu_edited_away(&mut t);
    let other = pupu(&t)
        .measurements()
        .iter()
        .map(|m| m.id)
        .find(|id| *id != meas)
        .expect("another measurement");
    let mut r = t.st.update(
        Msg::RowDrag(DragMsg::Start(DragItem::Row {
            rig: PUPU,
            key: TreeKey::Meas(other),
        })),
        &t.keys,
    );
    r.extend(t.st.update(
        Msg::RowDrag(DragMsg::OverRow(Some((PUPU, TreeKey::Meas(meas))))),
        &t.keys,
    ));
    r.extend(t.st.update(Msg::RowDrag(DragMsg::Drop), &t.keys));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.pane_layout(), theirs);
    assert!(
        matches!(t.st.overlay, Overlay::Form(_)) || !t.last_toast().is_empty(),
        "the drop was handled after the switch"
    );
}

/// Tab onto pupu's row of the measurement whose panes another client laid out while away:
/// that layout, at once, and nothing stored.
#[test]
fn tab_onto_a_rig_away_brings_the_layout_made_meanwhile() {
    let mut t = two_mirrored();
    let (_, _, theirs) = pupu_edited_away(&mut t);
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    let tab = Chord::parse("Tab").expect("Tab");
    let r = t.st.update(Msg::Key(tab), &t.keys);
    assert_eq!(t.st.active(), PUPU);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), theirs);
}

/// An edit of this app's to pupu's panes made after another client's (on a pane of pupu's
/// shown elsewhere) is the newer: shown again, pupu keeps its screen, not the daemon's
/// older copy, while that call is unanswered and after.
#[test]
fn this_apps_edit_made_since_wins_over_the_layout_made_away() {
    let mut t = two_mirrored();
    let (meas, l, theirs) = pupu_edited_away(&mut t);
    let mine = with_freq(&l, span(500.0, 5_000.0));
    let sent =
        t.st.visit(PUPU, |st| {
            let mut q = Vec::new();
            st.store_given(meas, mine.clone(), &mut q);
            q
        })
        .expect("pupu held");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(!pupu(&t).due.theirs_on_show);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), l, "pupu's screen as left");
    assert_ne!(t.st.pane_layout(), theirs);
}

/// The guard itself: with the flag up and an edit of this app's unanswered, the switch
/// leaves the screen and keeps the flag for later.
#[test]
fn an_unanswered_call_holds_the_layout_made_away() {
    let mut t = two_mirrored();
    let (meas, l, _) = pupu_edited_away(&mut t);
    t.st.visit(PUPU, |st| {
        let mut q = Vec::new();
        st.store_given(meas, l.clone(), &mut q);
        st.rig.due.theirs_on_show = true;
    });
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.pane_layout(), l);
    assert!(t.st.rig.due.theirs_on_show, "kept while the call is out");
}

/// Pupu's own measurement gone while away and back under another id with a layout of its
/// own: shown, pupu's panes are that layout.
#[test]
fn own_panes_back_under_a_new_id_while_away_come_with_the_rig() {
    let mut t = two_mirrored();
    let (meas, l) = pupu_laid_out(&mut t);
    // Pupu's row chosen by the operator (not a stand-in the app picked): its panes follow
    // the measurement back by name.
    pick(&mut t, RigRow::Rig(PUPU));
    let r = t.st.update(Msg::SelectMeas(meas), &t.keys);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    pick(&mut t, RigRow::Rig(RIG));
    let mut gone = pupu_state(48_000, meas, Some(&l));
    let back = gone
        .measurements
        .iter()
        .find(|m| m.id == meas)
        .cloned()
        .expect("listed");
    gone.measurements.retain(|m| m.id != meas);
    to(&mut t, PUPU, mirror(gone.clone()));
    let new_id = MeasId(9);
    let theirs = renumbered(&with_freq(&l, span(600.0, 6_000.0)), meas, new_id);
    let mut again = gone;
    let mut m = back;
    m.id = new_id;
    m.layout = Some(theirs.clone());
    again.measurements.push(m);
    let r = to(&mut t, PUPU, mirror(again));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(pupu(&t).choice.own_panes, Some(new_id));
    assert!(pupu(&t).due.theirs_on_show);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), theirs);
}

/// `l` with measurement `from` named `to` wherever its panes show it.
fn renumbered(l: &PaneLayout, from: MeasId, to: MeasId) -> PaneLayout {
    let text = serde_json::to_string(l).expect("layout to json");
    let mut v: serde_json::Value = serde_json::from_str(&text).expect("json");
    fn walk(v: &mut serde_json::Value, from: u64, to: u64) {
        match v {
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk(x, from, to)),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, from, to)),
            serde_json::Value::Number(n) if n.as_u64() == Some(from) => *v = to.into(),
            _ => {}
        }
    }
    walk(&mut v, u64::from(from.0), u64::from(to.0));
    serde_json::from_value(v).expect("layout back")
}

/// Pupu's daemon restarted while away (another incarnation) with another client's layout:
/// as on a rig shown, its panes stay and are nobody's own until a row is chosen, so the
/// waiting layout goes; shown, pupu's screen is as left and nothing is stored.
#[test]
fn a_daemon_restarted_while_away_brings_its_layout() {
    let mut t = two_mirrored();
    let (meas, l, _) = pupu_edited_away(&mut t);
    let after = with_freq(&l, span(700.0, 7_000.0));
    let r = to(
        &mut t,
        PUPU,
        mirror_of(pupu_state(48_000, meas, Some(&after)), 2, Some("c1")),
    );
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.choice.own_panes, None);
    assert!(!t.st.rig.due.theirs_on_show);
    assert_ne!(t.st.pane_layout(), after, "{:?}", t.st.pane_layout());
}

/// A rig with a layout waiting, closed before it is shown, or never shown: the screen up
/// and its axis stay, nothing is sent.
#[test]
fn a_layout_waiting_on_a_rig_never_shown_or_closed_is_harmless() {
    let mut t = two_mirrored();
    let mut now_s = 0.0;
    pupu_edited_away(&mut t);
    let before = (
        t.st.layout.clone().root,
        t.st.nav.target,
        t.st.pane_layout(),
    );
    for _ in 0..20 {
        let r = tick(&mut t, &mut now_s);
        assert!(layout_calls(&r).is_empty(), "{r:?}");
        let r = to(&mut t, PUPU, levels(-20.0));
        assert!(layout_calls(&r).is_empty(), "{r:?}");
    }
    assert_eq!(
        (
            t.st.layout.clone().root,
            t.st.nav.target,
            t.st.pane_layout()
        ),
        before
    );
    let r = pick(&mut t, RigRow::Close(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert!(t.st.find_rig(PUPU).is_none());
    assert_eq!(
        (
            t.st.layout.clone().root,
            t.st.nav.target,
            t.st.pane_layout()
        ),
        before
    );
}

/// Both rigs' own panes belong to a measurement of the same id (ids are each daemon's
/// own): a switch either way stores nothing.
#[test]
fn a_switch_between_rigs_with_equal_own_panes_ids_stores_nothing() {
    let mut t = two_mirrored();
    let (meas, _) = pupu_laid_out(&mut t);
    let r = t.st.update(Msg::SelectMeas(meas), &t.keys);
    settle_shown(&mut t, &r);
    assert_eq!(t.st.rig.choice.own_panes, Some(meas));
    assert_eq!(pupu(&t).choice.own_panes, Some(meas));
    for row in [RigRow::Rig(PUPU), RigRow::Rig(RIG), RigRow::Rig(PUPU)] {
        let r = pick(&mut t, row);
        assert!(layout_calls(&r).is_empty(), "{row:?}: {r:?}");
    }
}

/// A zoom on a pane showing pupu moves the screen's axis; once it rests it is stored with
/// the shown rig's own panes, never in pupu's layout.
#[test]
fn a_zoom_on_a_pane_of_a_rig_away_is_stored_with_the_shown_rigs_panes() {
    let mut t = two_mirrored();
    let mut now_s = 0.0;
    let r = t.st.update(Msg::SelectMeas(MeasId(1)), &t.keys);
    settle_shown(&mut t, &r);
    assert_eq!(t.st.rig.choice.own_panes, Some(MeasId(1)));
    // A pane split off and given pupu's measurement 2: pinned to pupu.
    let r =
        t.st.update(Msg::Key(Chord::parse("N").expect("N")), &t.keys);
    settle_shown(&mut t, &r);
    let p = t.st.layout.focus;
    let key = TreeKey::Meas(MeasId(2));
    let r: Vec<_> = t
        .drag_drop(DragItem::Row { rig: PUPU, key }, p, None)
        .into_iter()
        .map(|q| (RIG, q))
        .collect();
    settle_shown(&mut t, &r);
    assert!(!t.st.pane_ours(p), "the pane is pupu's");
    for _ in 0..20 {
        let r = tick(&mut t, &mut now_s);
        settle_shown(&mut t, &r);
    }
    let home = t.st.nav.target;
    let r =
        t.st.update(Msg::Key(Chord::parse("I").expect("I")), &t.keys);
    assert!(layout_calls(&r).is_empty(), "nothing at once: {r:?}");
    let zoomed = t.st.nav.target;
    assert_ne!(zoomed, home, "the screen's axis moved");
    let mut stored = Vec::new();
    for _ in 0..40 {
        stored.extend(layout_calls(&tick(&mut t, &mut now_s)));
    }
    assert_eq!(stored.len(), 1, "stored once it rests: {stored:?}");
    let (rig, owner, l) = &stored[0];
    assert_eq!((*rig, *owner), (RIG, MeasId(1)));
    let freqs: Vec<_> = l
        .as_ref()
        .expect("a layout")
        .panes()
        .into_iter()
        .filter(|p| p.kind == ac2_proto::model::layout::PaneKind::Transfer)
        .map(|p| p.display.freq_hz)
        .collect();
    assert!(!freqs.is_empty());
    assert!(
        freqs.iter().all(|f| *f
            == Some(AxisSpan {
                lo: zoomed.lo,
                hi: zoomed.hi
            })),
        "{freqs:?}"
    );
}
