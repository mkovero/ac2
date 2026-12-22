//! Dialogs whose top edge stays where it is: what would run past the window's lower edge
//! scrolls, and what is under it (the error, the buttons, the keys) stays in the window.

use eframe::egui;

/// Kept free under a dialog, pixels.
const MARGIN: f32 = 8.0;

/// The least height the scrolled part is given, however low the window.
const LEAST: f32 = 60.0;

/// The dialog's area, its top edge `top` pixels down. Not moved up to fit the window: a
/// dialog that grew past the lower edge would take its rows with it.
pub(super) fn area(id: egui::Id, top: f32) -> egui::Area {
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top))
        .constrain(false)
}

/// What the scrolled part remembers between frames.
#[derive(Clone, Copy, Debug, Default)]
struct Kept {
    /// The height of what is under it, the card's margin included.
    under: f32,
    /// The frame it was last drawn in: not the one before means the dialog was opened anew.
    frame: u64,
    /// What the row in focus was last brought into view for.
    seen: Option<(usize, usize, i32)>,
}

/// Draws `rows` (which returns the rectangle of the one in focus), scrolled when the window
/// has no room for them and for `under`, which goes below them and always shows. `focus`:
/// the row in focus and how many there are.
pub(super) fn rows_and_under(
    ui: &mut egui::Ui,
    id: egui::Id,
    focus: (usize, usize),
    rows: impl FnOnce(&mut egui::Ui) -> Option<egui::Rect>,
    under: impl FnOnce(&mut egui::Ui),
) {
    let ctx = ui.ctx().clone();
    let frame = ctx.cumulative_frame_nr();
    let mut kept: Kept = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let bottom = ctx.content_rect().bottom() - MARGIN;
    let room = (bottom - ui.cursor().top() - kept.under).max(LEAST);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, true])
        // Where a row is drawn never depends on how long ago the focus moved.
        .animated(false)
        .max_height(room)
        // In its first frame the area offers the height of the dialog last drawn in it: the
        // rows take what the window has, never less than that because the last was shorter.
        .min_scrolled_height(room);
    if frame > kept.frame + 1 {
        scroll = scroll.vertical_scroll_offset(0.0);
        kept.seen = None;
    }
    // Brought into view when the focus, the rows or the room change, not every frame: the
    // wheel can still scroll away from it.
    let now = (focus.0, focus.1, room as i32);
    scroll.show_viewport(ui, |ui, shown| {
        if let Some(r) = rows(ui)
            && kept.seen != Some(now)
        {
            ui.scroll_to_rect(r, None);
        }
        // Rows gone from under a scrolled view would pull the rest down with them.
        if shown.min.y > 0.0 {
            ui.set_min_height(shown.max.y);
        }
    });
    kept.seen = Some(now);
    let from = ui.min_rect().bottom();
    under(ui);
    let margin = f32::from(super::overlays::CARD_MARGIN);
    let height = ui.min_rect().bottom() - from + margin;
    if (height - kept.under).abs() > 0.5 {
        // Another line under the rows: they give it room before this is seen.
        ctx.request_discard("the lines under a dialog's rows changed");
    }
    kept.under = height;
    kept.frame = frame;
    ctx.data_mut(|d| d.insert_temp(id, kept));
}
