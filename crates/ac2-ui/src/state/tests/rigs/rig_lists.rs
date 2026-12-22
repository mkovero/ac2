//! The lists of the rigs paired with the one shown: their rows are the daemon's state as it
//! is now whenever they are read, and reading is what builds them.

use super::*;
use ac2_proto::model::{MathConfig, MathDomain, MathExpr, MathOp, Operand};
use ac2_scene::meas_list::TreeKey;
use std::fmt::Write as _;
use std::sync::atomic::Ordering;

fn math(id: u32, name: &str, owner: TraceOwner) -> Measurement {
    let config = MathConfig::of(
        owner,
        MathDomain::Transfer,
        MathExpr::Binary {
            a: Operand::Meas { meas: MeasId(1) },
            op: MathOp::Divide,
            b: Operand::Trace { trace: TraceId(11) },
        },
    );
    meas(id, name, MeasKind::Math { config })
}

/// A state with every kind of group: two measurements of one name, a rig meter, a sweep and
/// its runs, math under a measurement and under an owner that is gone, slotted, hidden and
/// superseded captures, traces of one name, imported ones and one whose owner is gone.
/// Traces and measurements are listed out of the tree's order.
fn mixed(of: &str) -> State {
    let owner = |id| TraceOwner::Meas { meas: MeasId(id) };
    let mut s = with_spl();
    s.measurements[0].config.name = format!("{of} sub");
    s.measurements.extend([
        math(21, "Gone / t11", owner(99)),
        math(20, "Main / t11", owner(1)),
        meas(9, "Main L", transfer()),
        sweep_measurement(),
        math(12, "Imported / t11", TraceOwner::Imported),
        meas(8, "House", spectrum()),
    ]);
    if let Some(m) = s.measurements.iter_mut().find(|m| m.id == MeasId(8)) {
        m.config.scope = ac2_proto::model::MeasScope::Rig;
    }
    let mut hidden = captured(13, None, 0);
    hidden.edit.visible = false;
    let mut superseded = captured(14, None, 0);
    superseded.superseded = true;
    let mut late = captured(10, None, 0);
    late.edit.order = 40;
    let mut other = captured(16, Some(2), 0);
    other.edit.owner = owner(9);
    let mut orphan = captured(17, None, 0);
    orphan.edit.owner = owner(99);
    let mut twin = captured(18, None, 0);
    twin.edit.name = "t11".into();
    s.traces = vec![
        stored(30, None, 0),
        sweep_meta(41),
        twin,
        orphan,
        other,
        late,
        superseded,
        hidden,
        captured(12, Some(1), 0),
        captured(11, None, 0),
        sweep_meta(40),
        stored(29, Some(3), 0),
    ];
    s
}

/// The shown rig and pupu, each with its own [`mixed`] state; every row unfolded.
fn two_mixed() -> T {
    let mut t = two_rigs();
    t.conn(mirror(paired(mixed("Kettu"))));
    to(&mut t, PUPU, mirror(mixed("Pupu")));
    let (d, g) = sweep_data(40);
    to(&mut t, PUPU, ConnEvent::Trace(d, g));
    t
}

/// The list as drawn and what the palette searches, one row a line with all it says.
fn written(t: &mut T, what: &str, into: &mut String) {
    let _ = writeln!(into, "# {what}");
    for (rig, row) in t.st.list_rows(std::time::Instant::now()) {
        let _ = writeln!(into, "{} {row:?}", rig.0);
    }
    let _ = writeln!(into, "# {what}, palette");
    for r in t.st.palette_rows() {
        let _ = writeln!(into, "{} {:?} {}", r.rig.0, r.key, r.title());
    }
}

/// Every row of a mixed state reads as recorded, for the rig shown and for pupu beside it:
/// unfolded, with groups of either folded, and with pupu's branch folded.
#[test]
fn the_rows_of_a_mixed_state_read_as_recorded() {
    let mut t = two_mixed();
    let mut got = String::new();
    written(&mut t, "all unfolded", &mut got);
    let main_l = TraceOwner::Meas { meas: MeasId(1) };
    t.st.apply(Msg::ToggleGroup(main_l), &t.keys);
    for g in [main_l, TraceOwner::Imported] {
        t.st.update(Msg::OnRig(PUPU, Box::new(Msg::ToggleGroup(g))), &t.keys);
    }
    written(&mut t, "groups folded", &mut got);
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    written(&mut t, "pupu folded", &mut got);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/state/tests/rigs/mixed_rows.txt"
    );
    if std::env::var_os("AC2_BLESS").is_some() {
        std::fs::write(path, &got).expect("written");
    }
    let want = std::fs::read_to_string(path).expect("recorded rows");
    for (i, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        assert_eq!(g, w, "line {}", i + 1);
    }
    assert_eq!(got.lines().count(), want.lines().count());
}

/// How many trees `f` builds, of any rig.
fn builds(t: &mut T, f: impl FnOnce(&mut T)) -> usize {
    let n = |t: &T| t.st.others.tree_builds.load(Ordering::Relaxed);
    let before = n(t);
    f(t);
    n(t) - before
}

/// One drawn frame of the sidebar.
fn draw(t: &mut T) {
    t.st.list_rows(std::time::Instant::now());
}

/// The curves of a connected rig arrive as one message each, all in one drain: none builds a
/// tree. The frame after them builds the shown rig's and pupu's once each, pupu's not at all
/// with its branch folded; the palette, once open, each rig's full list.
#[test]
fn a_burst_of_messages_builds_no_tree_until_the_list_is_read() {
    let mut t = two_mixed();
    let mut s = mixed("Pupu");
    s.traces = (100..642).map(|id| captured(id, None, 0)).collect();
    to(&mut t, PUPU, mirror(s));
    draw(&mut t);
    let (d, g) = sweep_data(100);
    let burst = |t: &mut T| {
        for id in 100..642 {
            let mut d = (*d).clone();
            d.meta.id = TraceId(id);
            to(t, PUPU, ConnEvent::Trace(Arc::new(d), g.clone()));
            t.st.sync_link();
        }
    };
    assert_eq!(builds(&mut t, burst), 0, "542 curves, nothing read");
    assert_eq!(pupu(&t).traces.len(), 542, "each kept");
    assert_eq!(builds(&mut t, draw), 2, "each rig's tree once");
    assert_eq!(
        builds(&mut t, draw),
        1,
        "pupu's as the frame before read it"
    );
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    assert_eq!(builds(&mut t, burst), 0);
    assert_eq!(builds(&mut t, draw), 1, "a folded branch reads no rows");
    let palette = |t: &mut T| drop(t.st.palette_rows());
    assert_eq!(builds(&mut t, palette), 2, "every row of each rig once");
    assert_eq!(builds(&mut t, palette), 1, "pupu's kept");
}

/// The curves of a connected rig arrive as one message each, all in one drain: none is
/// scanned for its level until the last is in, and then each pane of that rig once, framed
/// for all of them. So for the rig shown and for one in the background.
#[test]
fn a_burst_of_curves_frames_each_pane_once() {
    let mut t = two_rigs();
    let panes = t.st.layout.root.leaves();
    let main_l = |rig| {
        let mut v = View::of(PaneKind::Transfer);
        (v.rig, v.meas) = (rig, Some(MeasId(1)));
        v
    };
    t.st.layout.views.insert(panes[0], main_l(PaneRig::Active));
    t.st.layout
        .views
        .insert(panes[1], main_l(PaneRig::Rig(PUPU)));
    for (rig, pane, top) in [(RIG, panes[0], 40.0), (PUPU, panes[1], 70.0)] {
        let mut s = with_spl();
        s.traces = (100..300).map(|id| captured(id, None, 0)).collect();
        t.st.update(Msg::Conn(rig, Box::new(mirror(s))), &t.keys);
        let slot = t.st.find_rig(rig).expect("held").slot;
        let scans = |t: &T| t.st.level_axes.scans.load(Ordering::Relaxed);
        let before = scans(&t);
        for id in 100..300 {
            // The loudest curve comes last.
            let peak = if id == 299 { top } else { -10.0 };
            let e = display::data(&captured(id, None, 0), vec![-20.0, peak, -20.0, -20.0]);
            t.st.update(Msg::Conn(rig, Box::new(e)), &t.keys);
        }
        assert_eq!(scans(&t) - before, 0, "nothing framed midway");
        t.st.frame_arrived_traces(slot);
        assert_eq!(scans(&t) - before, 1, "its one pane, once");
        let r = t.st.level_range(pane).expect("a level axis");
        assert!(r.hi >= f64::from(top), "{r:?}");
        t.st.frame_arrived_traces(slot);
        assert_eq!(scans(&t) - before, 1, "nothing new came");
    }
}

/// Pupu's state arrives with a rig meter `New meter` (8), which heads its rows; nothing
/// else happens after the message.
fn new_row_arrives(t: &mut T) {
    let mut s = with_spl();
    let mut m = meas(8, "New meter", spectrum());
    m.config.scope = ac2_proto::model::MeasScope::Rig;
    s.measurements.push(m);
    t.st.update(Msg::Conn(PUPU, Box::new(mirror(s))), &t.keys);
}

/// Two rigs, the list and the palette read, and then a message that gives pupu a row, with
/// no frame drawn after it.
fn new_row_undrawn() -> T {
    let (mut t, _) = two_lists();
    draw(&mut t);
    t.st.palette_rows();
    new_row_arrives(&mut t);
    t
}

/// Tab from the shown rig's last row lands on the row pupu got since the last frame.
#[test]
fn tab_between_frames_steps_onto_the_new_row() {
    let mut t = new_row_undrawn();
    let last = t.st.tree_rows().last().expect("rows").key;
    let m = t.st.row_click(RIG, last).expect("a button");
    t.st.apply(m, &t.keys);
    let tab = Chord::parse("Tab").expect("Tab");
    t.st.update(Msg::Key(tab), &t.keys);
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rig.selected, Some(MeasId(8)));
}

/// The open palette finds the row pupu got since the last frame, and Enter shows it.
#[test]
fn the_palette_between_frames_finds_the_new_row() {
    let (mut t, _) = two_lists();
    t.key("Ctrl+K");
    t.text("New meter");
    draw(&mut t);
    t.st.palette_rows();
    new_row_arrives(&mut t);
    let enter = Chord::parse("Enter").expect("Enter");
    t.st.update(Msg::Key(enter), &t.keys);
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rig.selected, Some(MeasId(8)));
}

/// A drop between frames takes the row as pupu has it now: the new one is dropped, one
/// deleted meanwhile is no drop.
#[test]
fn a_drop_between_frames_takes_the_row_as_it_is_now() {
    let mut t = new_row_undrawn();
    let p = t.st.layout.focus;
    let key = TreeKey::Meas(MeasId(8));
    assert_eq!(
        t.st.other_row_drop(PUPU, key).expect("listed").name,
        "New meter"
    );
    t.drag_drop(DragItem::Row { rig: PUPU, key }, p, None);
    let v = t.st.layout.view(p).expect("the pane");
    assert_eq!((v.rig, v.meas), (PaneRig::Rig(PUPU), Some(MeasId(8))));
    to(&mut t, PUPU, mirror(with_spl()));
    assert_eq!(t.st.other_row_drop(PUPU, key), None);
}
