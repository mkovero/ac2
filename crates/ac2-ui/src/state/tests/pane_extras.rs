//! The global commands a pane's right-click menu lists: only where they can act.

use super::*;
use crate::keys::CommandId as C;

fn t() -> T {
    let mut t = T::new();
    t.conn(mirror(tree_state()));
    t
}

fn listed(t: &T, p: PaneId) -> Vec<C> {
    t.st.pane_extras(p).into_iter().map(|x| x.command).collect()
}

fn state(t: &T, p: PaneId, c: C) -> Option<String> {
    let x = t.st.pane_extras(p).into_iter().find(|x| x.command == c);
    x.unwrap_or_else(|| panic!("{c:?} listed")).state
}

#[test]
fn a_transfer_pane_lists_what_acts_on_it() {
    let mut t = t();
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let p = t.pane(PaneKind::Transfer);
    t.st.apply(Msg::FocusPane(p), &t.keys);
    let has = listed(&t, p);
    for c in [
        C::PlotChrome,
        C::ResetView,
        C::LevelFit,
        C::Compare,
        C::MaximisePane,
        C::Fullscreen,
        C::PanesOnly,
        C::TransferStack,
    ] {
        assert!(has.contains(&c), "{c:?} in {has:?}");
    }
    // Nothing compared, no trace selected.
    for c in [C::ClearCompare, C::TraceSlot, C::TraceMicCurve] {
        assert!(!has.contains(&c), "{c:?} in {has:?}");
    }
    // The state is what the key changes.
    let was = state(&t, p, C::PlotChrome);
    t.key("T");
    assert_ne!(state(&t, p, C::PlotChrome), was);
    assert_eq!(state(&t, p, C::Fullscreen).as_deref(), Some("off"));
    // The trace this pane draws, once selected.
    t.st.apply(Msg::SelectTrace(TraceId(3)), &t.keys);
    assert!(t.st.selected_trace_on(p).is_some(), "drawn here");
    assert!(state(&t, p, C::TraceSlot).is_some_and(|s| s.contains("slot")));
}

#[test]
fn a_lone_pane_has_nothing_to_turn_or_close() {
    let mut t = T::fresh();
    t.connect(empty_state());
    let p = t.st.layout.focus;
    let has = listed(&t, p);
    assert!(!has.contains(&C::ClosePane) && !has.contains(&C::TurnSplit));
    assert_eq!(state(&t, p, C::MaximisePane), None);
    t.key("N");
    let p = t.st.layout.focus;
    assert!(listed(&t, p).contains(&C::ClosePane));
    let lie = state(&t, p, C::TurnSplit);
    t.key("Shift+N");
    assert_ne!(state(&t, p, C::TurnSplit), lie);
}

/// A pane without a frequency or level axis has none to reset or fit, and one that shows
/// one source has nothing to compare.
#[test]
fn a_meter_lists_no_axes() {
    let mut t = t();
    let p = t.st.layout.focus;
    if let Some(v) = t.st.layout.view_mut(p) {
        v.kind = PaneKind::Programme;
    }
    let has = listed(&t, p);
    for c in [C::ResetView, C::LevelFit, C::Compare, C::TransferStack] {
        assert!(!has.contains(&c), "{c:?} in {has:?}");
    }
    assert!(has.contains(&C::PlotChrome));
}

/// Panes only goes straight there; F leaves it.
#[test]
fn panes_only_in_one_step() {
    let mut t = t();
    t.st.apply(Msg::Command(C::PanesOnly), &t.keys);
    assert!(t.st.panes_only && t.st.stage_view());
    t.key("F");
    assert!(!t.st.panes_only && !t.st.fullscreen);
}
