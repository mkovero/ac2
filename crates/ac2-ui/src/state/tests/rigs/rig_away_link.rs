//! What a rig in the background made, through its link lost or its daemon restarted: the
//! same daemon back keeps what it may still list; another daemon numbers afresh, so what
//! was answered under the one before goes and what it answered itself stays. Several made
//! before any listing are each stored on their own measurement.

use super::rig_away_order::{
    answered_away, made_away, meter, nothing_pending, on_its_own_screen, pupu_with,
};
use super::rig_freq_layout::layout_calls;
use super::*;
use ac2_proto::model::layout as wire;

/// Pupu's link lost.
pub(super) fn lost(t: &mut T) {
    to(
        t,
        PUPU,
        ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::Unreachable,
            target: "pupu".into(),
            error: "not responding".into(),
            retry_in: std::time::Duration::from_secs(2),
        },
    );
}

/// Pupu's link lost and back on the same daemon, which lists the meter made away: shown,
/// pupu is on its screen of its own, stored on it once.
#[test]
fn a_lost_link_back_to_the_same_daemon_keeps_what_was_made_away() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    lost(&mut t);
    to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    let r = pick(&mut t, RigRow::Rig(PUPU));
    on_its_own_screen(&t, &a);
    assert!(
        matches!(layout_calls(&r).as_slice(), [(PUPU, id, Some(_))] if *id == a.id),
        "{r:?}"
    );
}

/// Listed, then the link lost and back on the same daemon, which lists it no more
/// (deleted meanwhile): nothing opens and nothing waits.
#[test]
fn a_lost_link_back_without_what_was_made_away_drops_it() {
    let mut t = two_mirrored();
    let (a, left) = made_away(&mut t, 9, "First");
    to(&mut t, PUPU, mirror(pupu_with(&[&a])));
    lost(&mut t);
    to(&mut t, PUPU, mirror(with_spl()));
    nothing_pending(&t);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!((t.st.layout.root.clone(), t.st.layout.views.clone()), left);
}

/// Another daemon mirrored (its link lost first, or not): it numbers afresh, and its id 9
/// is another measurement than the one made away; nothing opens and nothing waits.
#[test]
fn another_daemon_drops_what_was_made_away() {
    for link_lost in [true, false] {
        let mut t = two_mirrored();
        let (a, left) = made_away(&mut t, 9, "First");
        if link_lost {
            lost(&mut t);
        }
        to(&mut t, PUPU, mirror_of(pupu_with(&[&a]), 2, Some("c1")));
        nothing_pending(&t);
        let r = pick(&mut t, RigRow::Rig(PUPU));
        assert!(layout_calls(&r).is_empty(), "lost {link_lost}: {r:?}");
        assert_eq!(
            (t.st.layout.root.clone(), t.st.layout.views.clone()),
            left,
            "lost {link_lost}"
        );
    }
}

/// The link lost and another daemon reached, which answers a meter made there before its
/// first state comes (under the same id as one made under the daemon before): the old one
/// goes, the new one opens when pupu is shown.
#[test]
fn another_daemon_keeps_what_it_answered_itself() {
    let mut t = two_mirrored();
    made_away(&mut t, 9, "First");
    lost(&mut t);
    let b = answered_away(&mut t, 9, "Second");
    to(&mut t, PUPU, mirror_of(pupu_with(&[&b]), 2, Some("c1")));
    let p = pupu(&t);
    assert_eq!(p.due.made.away.len(), 1, "{:?}", p.due.made);
    let r = pick(&mut t, RigRow::Rig(PUPU));
    on_its_own_screen(&t, &b);
    assert_eq!(
        t.st.meas(b.id).map(|m| m.config.name.as_str()),
        Some("Second")
    );
    assert!(
        matches!(layout_calls(&r).as_slice(), [(PUPU, id, Some(_))] if *id == b.id),
        "{r:?}"
    );
}

/// Each layout stored in `r`, on pupu: its measurement and the meter each pane shows.
pub(super) fn stored_meters(r: &[(RigId, Request)]) -> Vec<(MeasId, Vec<Option<MeasId>>)> {
    layout_calls(r)
        .iter()
        .map(|(rig, m, l)| {
            assert_eq!(*rig, PUPU);
            let l = l.as_ref().expect("a layout");
            let meters = l
                .panes()
                .iter()
                .map(|p| match p.content {
                    wire::PaneContent::Meter { meas, .. } => Some(meas),
                    _ => None,
                })
                .collect();
            (*m, meters)
        })
        .collect()
}

/// Two meters answered away, pupu shown before either is listed: each opens in turn, the
/// second's screen up; the listing stores the first's screen, set aside as it was, on the
/// first and the second's on the second — each on its own measurement, in order.
#[test]
fn two_made_away_shown_before_listed_are_each_stored_on_their_own() {
    let mut t = two_mirrored();
    let (a, _) = made_away(&mut t, 9, "First");
    let b = answered_away(&mut t, 10, "Second");
    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    on_its_own_screen(&t, &b);
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a, &b])));
    on_its_own_screen(&t, &b);
    assert_eq!(
        stored_meters(&r),
        vec![(a.id, vec![Some(a.id)]), (b.id, vec![Some(b.id)])],
        "{r:?}"
    );
    assert_eq!(t.st.history.undo_len(), 0);
}

/// The same made on pupu shown: the second replaces the first's screen at once, and the
/// listing stores each screen on its own measurement.
#[test]
fn two_made_on_the_rig_shown_before_listed_are_each_stored_on_their_own() {
    let mut t = two_mirrored();
    pick(&mut t, RigRow::Rig(PUPU));
    let (a, b) = (meter(9, "First"), meter(10, "Second"));
    for m in [&a, &b] {
        t.st.rig.due.pane_on_create = Some(m.config.name.clone());
        let r = to(&mut t, PUPU, ConnEvent::MeasCreated(Box::new(m.clone())));
        assert!(layout_calls(&r).is_empty(), "{r:?}");
        on_its_own_screen(&t, m);
    }
    let r = to(&mut t, PUPU, mirror(pupu_with(&[&a, &b])));
    on_its_own_screen(&t, &b);
    assert_eq!(
        stored_meters(&r),
        vec![(a.id, vec![Some(a.id)]), (b.id, vec![Some(b.id)])],
        "{r:?}"
    );
}
