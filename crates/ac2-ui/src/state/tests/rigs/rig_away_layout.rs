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
pub(super) fn pupu_edited_away(t: &mut T) -> (MeasId, PaneLayout, PaneLayout) {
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
            cmd: Command::MeasLayout { meas, layout, .. },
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
    // A second transfer function on pupu, for the drop to combine.
    let other = MeasId(7);
    let mut st = pupu_state(48_000, meas, Some(&theirs));
    let mut m = st
        .measurements
        .iter()
        .find(|m| m.id == meas)
        .cloned()
        .expect("listed");
    m.id = other;
    m.config.name = "Main R".into();
    m.layout = None;
    st.measurements.push(m);
    to(&mut t, PUPU, mirror(st));
    assert!(pupu(&t).due.theirs_on_show);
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
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("the math dialog: {:?}", t.last_toast());
    };
    assert!(f.math.as_ref().is_some_and(|m| m.edit.is_none()));
    assert_eq!(t.st.window_rig, Some(PUPU), "the dialog is pupu's");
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

/// Pupu shown again with another client's layout waiting while an edit of this app's to
/// its panes is still out (the flag set as when that layout came with an own-panes change
/// while the call was out): the switch leaves the screen as left and keeps the flag.
/// Returns the measurement, this app's layout, theirs and the call's `what`.
fn held_at_the_switch(t: &mut T) -> (MeasId, PaneLayout, PaneLayout, String) {
    let (meas, l) = pupu_laid_out(t);
    pick(t, RigRow::Rig(PUPU));
    let r =
        t.st.update(Msg::Key(Chord::parse("N").expect("N")), &t.keys);
    let what = r
        .iter()
        .find_map(|(rig, q)| match q {
            Request::Call {
                cmd: Command::MeasLayout { .. },
                what,
            } if *rig == PUPU => Some(what.clone()),
            _ => None,
        })
        .expect("the split stored");
    let mine = t.st.pane_layout();
    assert_ne!(mine, l);
    pick(t, RigRow::Rig(RIG));
    let theirs = with_freq(&l, span(300.0, 3_000.0));
    to(t, PUPU, mirror(pupu_state(48_000, meas, Some(&theirs))));
    t.st.visit(PUPU, |st| st.rig.due.theirs_on_show = true);
    let r = pick(t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), mine, "held while the call is out");
    assert!(t.st.rig.due.theirs_on_show, "kept for later");
    (meas, mine, theirs, what)
}

/// The call refused: the daemon's copy is theirs, shown at once without another switch,
/// and nothing stored back.
#[test]
fn a_layout_held_at_the_switch_is_shown_once_the_call_is_done() {
    let mut t = two_mirrored();
    let (_, _, theirs, what) = held_at_the_switch(&mut t);
    let r = t.st.update(
        Msg::Conn(
            PUPU,
            Box::new(ConnEvent::Reply {
                what,
                result: Err("refused".into()),
            }),
        ),
        &t.keys,
    );
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.pane_layout(), theirs);
    assert!(!t.st.rig.due.theirs_on_show);
}

/// This app's edit stored over theirs: answered and mirrored back, it stays on screen;
/// theirs, older, is never shown.
#[test]
fn a_layout_held_at_the_switch_gives_way_to_this_apps_edit_stored() {
    let mut t = two_mirrored();
    let (meas, mine, theirs, what) = held_at_the_switch(&mut t);
    t.conn(ConnEvent::Reply {
        what,
        result: Ok(()),
    });
    assert_eq!(
        t.st.pane_layout(),
        mine,
        "the daemon's copy is not yet the call's"
    );
    let r = to(&mut t, PUPU, mirror(pupu_state(48_000, meas, Some(&mine))));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    for _ in 0..3 {
        let r = to(&mut t, PUPU, levels(-20.0));
        assert!(layout_calls(&r).is_empty(), "{r:?}");
        assert_eq!(t.st.pane_layout(), mine);
    }
    assert_ne!(mine, theirs);
    assert!(!t.st.rig.due.theirs_on_show);
}

/// A level zoom on a pane of pupu's measurement pinned on another rig's screen, then a
/// command on that pane (both routed to pupu, visited): pupu's own panes are not on that
/// screen, so nothing is stored as their layout, at once or when the zoom rests.
#[test]
fn an_edit_on_a_pinned_pane_stores_nothing_for_the_rig_away() {
    let mut t = two_mirrored();
    let mut now_s = 0.0;
    let (meas, _) = pupu_laid_out(&mut t);
    let r =
        t.st.update(Msg::Key(Chord::parse("N").expect("N")), &t.keys);
    settle_shown(&mut t, &r);
    let p = t.st.layout.focus;
    let key = TreeKey::Meas(meas);
    let r: Vec<_> = t
        .drag_drop(DragItem::Row { rig: PUPU, key }, p, None)
        .into_iter()
        .map(|q| (RIG, q))
        .collect();
    settle_shown(&mut t, &r);
    assert!(!t.st.pane_ours(p), "the pane is pupu's");
    assert_eq!(pupu(&t).choice.own_panes, Some(meas));
    let mut sent = Vec::new();
    sent.extend(t.st.update(
        Msg::LevelZoom {
            pane: p,
            about_db: None,
            factor: 0.5,
        },
        &t.keys,
    ));
    sent.extend(t.st.update(Msg::Command(crate::keys::CommandId::ResetAverage), &t.keys));
    for _ in 0..20 {
        sent.extend(tick(&mut t, &mut now_s));
    }
    let to_pupu: Vec<_> = layout_calls(&sent)
        .into_iter()
        .filter(|(rig, ..)| *rig == PUPU)
        .collect();
    assert!(to_pupu.is_empty(), "{to_pupu:?}");
    assert_eq!(pupu(&t).choice.own_panes, Some(meas));
    assert!(pupu(&t).layout_queue.due.is_none());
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
    assert_eq!(t.st.pane_layout(), l, "pupu's screen as left");
}

/// A rig with a layout waiting, closed before it is shown, or never shown: the screen up
/// and its axis stay, nothing is sent. Guards what held before the flag existed: the flag
/// only ever acts in a switch to its rig.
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

/// A level zoom on a pane of the screen up showing pupu alone is that screen's, kept as
/// the screen keeps any pane all of another rig (D5): in the app's layout prefs with the
/// pane, never in a measurement's layout, the shown rig's (which never holds that pane)
/// or pupu's. Nothing goes to either rig, and the range is there again after pupu is shown
/// and the first rig shown back.
#[test]
fn a_level_zoom_on_a_pane_pinned_to_a_rig_away_stays_with_the_screen() {
    let mut t = two_mirrored();
    // Pupu shown once: its first screen is stored then, not by the switches below.
    pupu_laid_out(&mut t);
    let mut now_s = 0.0;
    let r = t.st.update(Msg::SelectMeas(MeasId(1)), &t.keys);
    settle_shown(&mut t, &r);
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
    let unset = t.st.operator_levels(p);
    let mut r = t.st.update(
        Msg::LevelZoom {
            pane: p,
            about_db: None,
            factor: 0.5,
        },
        &t.keys,
    );
    for _ in 0..40 {
        r.extend(tick(&mut t, &mut now_s));
    }
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    let zoomed = t.st.operator_levels(p);
    assert_ne!(zoomed, unset, "the operator's range on the pane");
    let kept = |t: &T| {
        t.st.layout_prefs()
            .panes
            .as_ref()
            .and_then(|l| l.views.iter().find(|v| v.id == p).map(|v| v.levels))
    };
    assert_eq!(kept(&t), Some(zoomed), "in the layout prefs, with the pane");
    for row in [RigRow::Rig(PUPU), RigRow::Rig(RIG)] {
        let r = pick(&mut t, row);
        assert!(layout_calls(&r).is_empty(), "{row:?}: {r:?}");
    }
    assert_eq!(t.st.operator_levels(p), zoomed);
    assert_eq!(kept(&t), Some(zoomed));
}
