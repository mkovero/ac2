//! The right-click menu of a pane: the pane's commands with their keys, run as a key runs
//! them; none on the stage view.

use super::*;

use ac2_ui::keys::Scope;
use egui_kittest::kittest::{By, NodeT};

/// A secondary click at `pos`, as the mouse makes it.
fn right_click(h: &mut Harness<'_, App>, pos: egui::Pos2) {
    click(h, pos, egui::PointerButton::Secondary);
}

/// A click of `which` at `pos`, press and release in passes of their own as a hand makes
/// them (kittest's node click presses and releases in one pass).
pub(super) fn click(h: &mut Harness<'_, App>, pos: egui::Pos2, which: egui::PointerButton) {
    let button = |pressed| Event::PointerButton {
        pos,
        button: which,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(pos));
    settle(h, 1);
    h.event(button(true));
    settle(h, 1);
    h.event(button(false));
    settle(h, 2);
}

/// Labels of every node on screen starting with `start`.
fn labels(h: &Harness<'_, App>, start: &'static str) -> Vec<String> {
    h.query_all(By::new().predicate(move |n| n.label().is_some_and(|l| l.starts_with(start))))
        .filter_map(|n| n.accesskit_node().label())
        .collect()
}

/// A left click on the row whose label starts with `start`.
fn row_click(h: &mut Harness<'_, App>, start: &'static str) {
    let at = h
        .get(By::new().predicate(move |n| n.label().is_some_and(|l| l.starts_with(start))))
        .rect()
        .center();
    click(h, at, egui::PointerButton::Primary);
}

/// A pane in its transfer view, where it is on screen.
fn transfer_pane(h: &Harness<'_, App>) -> (ac2_ui::state::PaneId, egui::Rect) {
    let st = &h.state().state;
    h.state()
        .pane_rects
        .iter()
        .copied()
        .find(|(p, _)| st.layout.view(*p).map(|v| v.scope(st.three_d())) == Some(Scope::Transfer))
        .expect("a transfer pane")
}

/// Right-click on the transfer pane that is not focused: it takes the focus and its menu
/// lists *Phase view* with its key; choosing it changes the phase view as Shift+P does.
/// Esc closes a menu and nothing else.
#[test]
fn right_click_menu_runs_a_pane_command() {
    if !have_gpu("right_click_menu_runs_a_pane_command") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    // Another pane focused first: the right-click moves the focus.
    let (pane, rect) = transfer_pane(&h);
    let other = h
        .state()
        .pane_rects
        .iter()
        .map(|(p, _)| *p)
        .find(|p| *p != pane)
        .expect("a second pane");
    h.state_mut().dispatch(ac2_ui::state::Msg::FocusPane(other));
    settle(&mut h, 2);
    let before = h.state().state.pane_modes(pane).phase;

    right_click(&mut h, rect.center());
    assert_eq!(
        h.state().state.layout.focus,
        pane,
        "the right-click focused it"
    );
    assert!(h.state().context_menu.is_some(), "the menu is open");
    let all = labels(&h, "All commands");
    assert_eq!(all.len(), 1, "{all:?}");
    let row = labels(&h, "Phase view");
    assert_eq!(row.len(), 1, "{row:?}");
    let key = h
        .state()
        .keymap
        .label(ac2_ui::keys::CommandId::PhaseView, Scope::Transfer);
    assert_eq!(key.as_deref(), Some("Shift+P"));
    assert!(row[0].contains("Shift+P"), "the row shows its key: {row:?}");
    // A family is a submenu, not a run of rows.
    assert!(labels(&h, "Smoothing 1/3").is_empty());
    assert_eq!(labels(&h, "Smoothing").len(), 1);

    // What works everywhere but acts on this pane folds too, or is a row of its own.
    for start in ["Grid & zoom", "Pane & window", "Compare"] {
        assert_eq!(labels(&h, start).len(), 1, "{start}");
    }
    assert!(labels(&h, "Plot chrome").is_empty());

    // Opened in the middle of an 800-point window, the menu moves up to show every row
    // above the last, which is below them all.
    let last = h
        .get(By::new().predicate(|n| n.label().is_some_and(|l| l.starts_with("All commands"))))
        .rect();
    assert!(last.max.y <= SIZE.y, "{last:?}");
    for start in ["Reset averaging", "Phase view", "Clear cursor mark"] {
        let r = h
            .get(By::new().predicate(move |n| n.label().is_some_and(|l| l.starts_with(start))))
            .rect();
        assert!(r.min.y >= 0.0 && r.max.y < last.min.y, "{start}: {r:?}");
    }
    row_click(&mut h, "Phase view");
    settle(&mut h, 3);
    assert_ne!(
        h.state().state.pane_modes(pane).phase,
        before,
        "Phase view ran"
    );
    assert!(labels(&h, "All commands").is_empty(), "the menu closed");

    // Esc closes it and does nothing else: no window opens or closes, the focus stays.
    right_click(&mut h, rect.center());
    assert!(h.state().context_menu.is_some());
    h.key_press(Key::Escape);
    settle(&mut h, 2);
    assert!(h.state().context_menu.is_none());
    assert!(labels(&h, "All commands").is_empty());
    assert_eq!(h.state().state.overlay, Overlay::None);
    assert_eq!(h.state().state.layout.focus, pane);

    // Any other key closes it too and goes no further: H would open the help overlay, as
    // Space would arm the stimulus.
    right_click(&mut h, rect.center());
    assert!(h.state().context_menu.is_some());
    h.key_press(Key::H);
    settle(&mut h, 2);
    assert!(labels(&h, "All commands").is_empty());
    assert_eq!(
        h.state().state.overlay,
        Overlay::None,
        "the key stopped at the menu"
    );

    // Its last row opens the palette.
    right_click(&mut h, rect.center());
    row_click(&mut h, "All commands");
    settle(&mut h, 2);
    assert!(matches!(h.state().state.overlay, Overlay::Palette(_)));
}

/// The stage view shows the pictures alone: a right-click opens no menu.
#[test]
fn no_menu_on_the_stage_view() {
    if !have_gpu("no_menu_on_the_stage_view") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    h.key_press(Key::F);
    h.key_press(Key::F);
    step_until(&mut h, "panes only", |a| a.state.stage_view());
    let (_, rect) = transfer_pane(&h);
    right_click(&mut h, rect.center());
    assert!(h.state().context_menu.is_none());
    assert!(labels(&h, "All commands").is_empty());
    assert!(labels(&h, "Phase view").is_empty());
}
