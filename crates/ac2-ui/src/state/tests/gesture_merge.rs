//! Another client's layout that comes while this app's wheel or drag gesture goes on: kept,
//! and merged with the gesture once it rests only where both have the same panes in the
//! same places; else theirs stands whole.

use super::meas_layout::*;
use super::*;
use ac2_proto::model::layout as wire;
use ac2_scene::view::IrMode;

/// Measurement 2 selected with its IR loaded, every pane of its layout on the linear IR
/// view; the wheel zooms the `n`th pane in reading order, not yet rested.
fn zoomed(t: &mut T, n: usize) -> (PaneId, f64) {
    t.connect(rig());
    select(t, 2);
    t.conn(super::ir_nav_tests::ir_event(2));
    for p in t.st.layout.panes() {
        t.st.layout.view_mut(p).expect("the pane").modes.transfer =
            TransferView::Ir(IrMode::Linear);
    }
    let pane = t.st.layout.root.reading_order()[n];
    let start = t.st.now_s;
    for i in 0..3 {
        t.st.apply(
            Msg::IrNav(
                pane,
                IrNavMsg::Zoom {
                    about_ms: 0.0,
                    factor: 1.2,
                },
            ),
            &t.keys,
        );
        t.st.apply(
            Msg::Tick {
                now_s: start + 0.05 * f64::from(i),
                dt_s: 0.016,
            },
            &t.keys,
        );
    }
    assert!(t.st.pane_modes(pane).ir.time_ms.is_some());
    (pane, start)
}

fn rest(t: &mut T, start: f64) -> Vec<Request> {
    t.st.apply(
        Msg::Tick {
            now_s: start + 1.0,
            dt_s: 0.016,
        },
        &t.keys,
    )
}

/// The panes as before the gesture with `f` applied: another client's edit of them.
fn theirs(before: &PaneLayout, f: impl Fn(&mut wire::LayoutPane)) -> PaneLayout {
    let mut l = before.clone();
    for p in l.panes_mut() {
        p.display.ir_axes = Default::default();
        f(p);
    }
    l
}

fn arrive(t: &mut T, l: &PaneLayout) -> Vec<Request> {
    let mut s = rig();
    s.measurements[1].layout = Some(l.clone());
    t.conn(mirror(s))
}

/// Another client clears the measurement's layout.
fn arrive_cleared(t: &mut T) -> Vec<Request> {
    let mut s = rig();
    s.measurements[1].layout = None;
    t.conn(mirror(s))
}

/// At rest after a cleared layout came last: nothing is stored over the cleared copy, and the
/// panes stay as a cleared layout leaves them, none of an earlier arrival of theirs shown.
fn assert_cleared_stands(t: &mut T, start: f64, panes: &PaneLayout) {
    let r = rest(t, start);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert!(!t.st.rig.layout_queue.queued.contains_key(&MeasId(2)));
    assert_eq!(t.st.meas(MeasId(2)).expect("TF 1").layout, None, "cleared");
    assert_eq!(&t.st.pane_layout(), panes);
}

/// Same panes in the same places: their edit and the gesture's axes both stand, stored.
#[test]
fn the_same_panes_merge_theirs_and_the_gestures() {
    let mut t = T::fresh();
    let (pane, start) = zoomed(&mut t, 0);
    let moved = t.st.pane_modes(pane).ir;
    let l = theirs(&t.st.pane_layout(), |p| p.min_max = true);
    assert!(layout_calls(&arrive(&mut t, &l)).is_empty());
    let calls = layout_calls(&rest(&mut t, start));
    assert_eq!(calls.len(), 1, "{calls:?}");
    let sent = calls[0].1.clone().expect("a layout");
    assert!(sent.panes().iter().all(|p| p.min_max), "theirs");
    // Shown anew: the panes have new ids, in the same places.
    let order = t.st.layout.root.reading_order();
    assert_eq!(t.st.pane_modes(order[0]).ir, moved, "ours");
    assert_eq!(sent, t.st.pane_layout());
}

/// A call of this app's unanswered when theirs comes: theirs is kept for the merge, not
/// dropped and then overwritten by the gesture's store.
#[test]
fn theirs_during_an_unanswered_call_of_ours_survives() {
    let mut t = T::fresh();
    let (_, start) = zoomed(&mut t, 0);
    let mut out = Vec::new();
    t.st.store_layout(MeasId(2), &mut out);
    assert_eq!(layout_calls(&out).len(), 1, "a call in flight");
    let l = theirs(&t.st.pane_layout(), |p| p.min_max = true);
    arrive(&mut t, &l);
    let r = rest(&mut t, start);
    // Sent at once or queued behind the call in flight: either way it is the merge.
    let stored = layout_calls(&r)
        .into_iter()
        .map(|c| c.1)
        .chain(
            t.st.rig
                .layout_queue
                .queued
                .get(&MeasId(2))
                .cloned()
                .map(Some),
        )
        .last()
        .flatten()
        .expect("stored");
    assert!(stored.panes().iter().all(|p| p.min_max), "{stored:?}");
}

/// Their panes laid out otherwise (a pane added): theirs is shown whole and the gesture's
/// axes are dropped; nothing is stored over theirs.
#[test]
fn a_restructured_layout_of_theirs_wins_whole() {
    let mut t = T::fresh();
    let (_, start) = zoomed(&mut t, 0);
    let before = t.st.pane_layout();
    let plain = theirs(&before, |_| {});
    let l = PaneLayout::Split {
        axis: wire::SplitAxis::Row,
        // Exact in the panes' f32 ratio, so theirs compares equal as shown.
        ratio: 0.5,
        a: Box::new(PaneLayout::Pane {
            pane: Box::new(plain.panes()[0].clone()),
        }),
        b: Box::new(plain),
    };
    arrive(&mut t, &l);
    let r = rest(&mut t, start);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_layout(), l, "theirs, whole");
}

/// Their layout and then their clearing of it during one gesture: the clearing came last and
/// wins whole; nothing is stored over it.
#[test]
fn a_cleared_layout_after_theirs_wins_whole() {
    let mut t = T::fresh();
    let (_, start) = zoomed(&mut t, 0);
    let panes = t.st.pane_layout();
    let l = theirs(&panes, |p| p.min_max = true);
    arrive(&mut t, &l);
    arrive_cleared(&mut t);
    assert_cleared_stands(&mut t, start, &panes);
}

/// Only a clearing came during the gesture: it wins whole as well.
#[test]
fn a_cleared_layout_alone_wins_whole() {
    let mut t = T::fresh();
    let (_, start) = zoomed(&mut t, 0);
    let panes = t.st.pane_layout();
    arrive_cleared(&mut t);
    assert_cleared_stands(&mut t, start, &panes);
}

/// Two panes alike in all but their axes: the gesture's axes stay on the pane it moved,
/// never on its twin.
#[test]
fn twin_ir_panes_never_swap_axes() {
    let mut t = T::fresh();
    let (pane, start) = zoomed(&mut t, 1);
    let moved = t.st.pane_modes(pane).ir;
    let l = theirs(&t.st.pane_layout(), |p| p.min_max = true);
    arrive(&mut t, &l);
    let calls = layout_calls(&rest(&mut t, start));
    let sent = calls[0].1.clone().expect("a layout");
    let order = t.st.layout.root.reading_order();
    assert_eq!(t.st.pane_modes(order[1]).ir, moved);
    assert!(
        sent.panes()[0].display.ir_axes.time_ms.is_none(),
        "{sent:?}"
    );
    assert!(sent.panes()[1].display.ir_axes.time_ms.is_some());
}

/// The measurement deleted while the gesture waits to rest: nothing is stored for it.
#[test]
fn a_measurement_deleted_mid_gesture_stores_nothing() {
    let mut t = T::fresh();
    let (_, start) = zoomed(&mut t, 0);
    let mut s = rig();
    s.measurements.retain(|m| m.id != MeasId(2));
    t.conn(mirror(s));
    let r = rest(&mut t, start);
    assert!(layout_calls(&r).iter().all(|c| c.0 != MeasId(2)), "{r:?}");
    assert!(t.st.rig.layout_queue.gesture.is_none());
}

/// The link dropped mid-gesture (a split dragged, not yet at rest): nothing can be sent, so
/// the gesture and its rest go with the calls in flight, and its step stays on this screen
/// alone (resting stores nothing). The reconnect does not take it back: the panes wait for
/// the measurement by name while the link is down, so the daemon's copy that comes with
/// the mirror is no change of the panes' measurement's layout to show. The step goes out
/// with the next edit of the panes at rest, which sends them whole.
#[test]
fn a_link_drop_mid_gesture_keeps_its_step_on_screen_and_the_next_edit_stores_it() {
    let mut t = T::fresh();
    t.connect(rig());
    select(&mut t, 2);
    let daemons = rig().measurements[1].layout.clone().expect("a layout");
    let ratio = |l: &PaneLayout| match l {
        PaneLayout::Split { ratio, b, .. } => match &**b {
            PaneLayout::Split { ratio: inner, .. } => (*ratio, *inner),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let drag = |t: &mut T, path: Vec<Side>, ratio: f32| {
        let r = t.st.apply(Msg::DragSplit { path, ratio }, &t.keys);
        assert!(layout_calls(&r).is_empty(), "{r:?}");
    };
    let (outer, inner) = ratio(&daemons);
    let start = t.st.now_s;
    drag(&mut t, vec![], 0.7);
    assert!(t.st.rig.layout_queue.gesture.is_some());
    t.conn(ConnEvent::Failed {
        down: ac2_scene::chrome::RigDown::Unreachable,
        target: "local daemon".into(),
        error: "lost".into(),
        retry_in: std::time::Duration::from_secs(1),
    });
    assert!(t.st.rig.layout_queue.gesture.is_none());
    assert!(t.st.rig.layout_queue.due.is_none());
    let moved = (0.7, inner);
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    assert!(near(ratio(&t.st.pane_layout()), moved), "still on screen");
    let r = rest(&mut t, start);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    t.connect(rig());
    assert!(t.st.rig.layout_queue.calls.is_empty() && t.st.rig.layout_queue.queued.is_empty());
    assert!(
        near(ratio(&t.st.pane_layout()), moved),
        "kept after the reconnect"
    );
    assert_eq!(
        t.st.meas(MeasId(2)).and_then(|m| m.layout.clone()),
        Some(daemons)
    );
    assert!(outer != 0.7);
    // The next gesture, on the other split, at rest: both steps go out.
    let start = t.st.now_s;
    drag(&mut t, vec![Side::B], 0.4);
    let calls = layout_calls(&rest(&mut t, start));
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, MeasId(2));
    let sent = calls[0].1.clone().expect("a layout");
    assert!(near(ratio(&sent), (0.7, 0.4)), "{sent:?}");
}
