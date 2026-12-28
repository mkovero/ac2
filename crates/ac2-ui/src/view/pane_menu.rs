//! The right-click menu of a pane or an Inputs row: what [`crate::pane_menu`] lists for
//! its scope, each row with its key at the right, and the palette last for the rest.

use eframe::egui::{self, RichText};

use crate::app::App;
use crate::keys::{CommandId, Scope};
use crate::pane_menu::{MenuEntry, MenuItem, menu};
use crate::state::{Msg, PaneId};
use crate::theme::Chrome;

/// What was right-clicked: the menu's commands act on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Pane(PaneId),
    Input(u16),
}

/// A menu row's pitch (button and spacing), for placing the menu before it is laid out.
const ROW_H: f32 = 21.0;
/// What a group adds beside its rows: its heading and the separator above it.
const GROUP_H: f32 = 28.0;
/// The menu's distance from the window's edge.
const EDGE: f32 = 8.0;

/// About how tall the menu's rows are (the last row aside).
fn menu_height(groups: &[crate::pane_menu::MenuGroup]) -> f32 {
    groups
        .iter()
        .map(|g| GROUP_H + ROW_H * g.items.len() as f32)
        .sum()
}

/// The last row: every other command, in the palette.
pub(crate) const ALL_COMMANDS: &str = "All commands…";

/// Opens the menu of `scope` on a right-click of `resp`, and runs what is chosen from it.
/// A right-click first does what a left click does there (focuses the pane, picks the
/// row), so the menu's commands act on what was clicked.
pub(super) fn context_menu(
    app: &mut App,
    resp: &egui::Response,
    target: Target,
    scope: Scope,
    ch: &Chrome,
) {
    // A window over the panes owns the mouse.
    if app.state.window_over_panes() {
        return;
    }
    if resp.secondary_clicked() {
        select(app, target);
    }
    let id = resp.id.with("ac2-context-menu");
    if !resp.secondary_clicked() && !egui::Popup::is_id_open(&resp.ctx, id) {
        return;
    }
    let extras = match target {
        Target::Pane(p) => app.state.pane_extras(p),
        Target::Input(_) => Vec::new(),
    };
    let groups = menu(&app.keymap, scope, &extras);
    let palette_key = app.keymap.label(CommandId::Palette, Scope::Global);
    let mut run = None;
    let ctx = resp.ctx.clone();
    let screen = ctx.content_rect();
    // A short window scrolls the commands; the last row stays in view below them.
    let max_h = (screen.height() - 2.0 * EDGE - ROW_H).max(120.0);
    // Where the right-click was, kept while the menu is open.
    if resp.secondary_clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        ctx.data_mut(|d| d.insert_temp(id, p));
    }
    let at = ctx
        .data(|d| d.get_temp::<egui::Pos2>(id))
        .unwrap_or(resp.rect.center());
    // Opened low on the screen, the menu moves up so its rows are in view rather than
    // scrolled under the bottom edge.
    let tall = (menu_height(&groups) + ROW_H).min(max_h + ROW_H);
    let top =
        at.y.min(screen.bottom() - EDGE - tall)
            .max(screen.top() + EDGE);
    let shown = egui::Popup::context_menu(resp)
        .id(id)
        .at_position(egui::pos2(at.x, top))
        .show(|ui| {
            ui.set_min_width(240.0);
            // Asked for its whole height at once: else the area grows to it a step per pass.
            egui::ScrollArea::vertical()
                .max_height(max_h)
                .min_scrolled_height(menu_height(&groups).min(max_h))
                .show(ui, |ui| {
                    for (i, g) in groups.iter().enumerate() {
                        if i > 0 {
                            ui.separator();
                        }
                        ui.label(RichText::new(g.title).small().color(ch.dim));
                        for item in &g.items {
                            match item {
                                MenuItem::Entry(e) => row(ui, e, ch, &mut run),
                                MenuItem::Submenu { title, entries } => {
                                    ui.menu_button(*title, |ui| {
                                        ui.set_min_width(200.0);
                                        for e in entries {
                                            row(ui, e, ch, &mut run);
                                        }
                                    });
                                }
                            }
                        }
                    }
                });
            if !groups.is_empty() {
                ui.separator();
            }
            let all = MenuEntry {
                command: CommandId::Palette,
                title: ALL_COMMANDS,
                state: None,
                key: palette_key,
            };
            row(ui, &all, ch, &mut run);
        });
    if shown.is_some() {
        app.context_menu = Some(id);
    }
    if let Some(c) = run {
        // The target again: the focus or the pick may have moved since the menu opened.
        select(app, target);
        app.dispatch(Msg::Command(c));
    }
}

/// One command: its title, what it is set to and its key at the right in the palette's
/// style.
fn row(ui: &mut egui::Ui, e: &MenuEntry, ch: &Chrome, run: &mut Option<CommandId>) {
    let mut b = egui::Button::new(RichText::new(e.title).color(ch.text));
    let right: Vec<&str> = (e.state.iter().chain(&e.key)).map(String::as_str).collect();
    if !right.is_empty() {
        b = b.shortcut_text(RichText::new(right.join("  ")).monospace().color(ch.dim));
    }
    if ui.add(b).clicked() {
        *run = Some(e.command);
    }
}

fn select(app: &mut App, target: Target) {
    match target {
        Target::Pane(id) if app.state.layout.focus != id => app.dispatch(Msg::FocusPane(id)),
        Target::Input(c) if app.state.rig.input_pick != Some(c) => {
            app.dispatch(Msg::InputPick(c));
        }
        _ => {}
    }
}
