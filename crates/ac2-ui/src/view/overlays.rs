//! Command palette, text prompt, notifications and toasts; the frame the help shares.

use eframe::egui::{self, Color32, RichText, text::LayoutJob};

use super::keys_cue;
use crate::app::App;
use crate::forms::Value;
use crate::keys::{CommandId, Keymap, LabelStyle, STOP_ANYWHERE, Scope};
use crate::state::{FormMsg, HELP_LINE, Msg, Overlay};
use crate::theme::{Chrome, c32};

use crate::palette::{PALETTE_ROWS, Pick};

/// Draws the open window; a full-window view (Settings) starts at `top`, under the bars
/// that say what drives the speakers.
pub(super) fn draw(app: &mut App, ctx: &egui::Context, ch: &Chrome, top: f32) {
    match app.state.overlay.clone() {
        // The stimulus bar draws its own field and menus.
        Overlay::None | Overlay::Bar(_) => {}
        Overlay::Help => super::help::help(app, ctx, ch),
        Overlay::Notifications => notifications(app, ctx, ch),
        Overlay::Palette(_) => palette(app, ctx, ch),
        Overlay::Prompt(_) => prompt(app, ctx, ch),
        Overlay::DelayPick(_) => delay_pick(app, ctx, ch),
        Overlay::Form(_) => form(app, ctx, ch),
        Overlay::Settings(_) => super::settings::settings(app, ctx, ch, top),
        Overlay::NewLog(_) => super::leq::new_log(app, ctx, ch),
        Overlay::Delete(_) => delete(app, ctx, ch),
        Overlay::Choose(_) => choose(app, ctx, ch),
        Overlay::Sessions(_) => super::sessions::sessions(app, ctx, ch),
        Overlay::Eq(_) => super::eq::eq(app, ctx, ch),
        Overlay::WalkSetup(_) => super::walk::setup(app, ctx, ch),
        Overlay::PlanEditor(_) => super::walk::editor(app, ctx, ch),
        Overlay::RigMenu(_) => super::chrome::rig_menu(app, ctx, ch),
    }
    toasts(app, ctx, top);
}

/// The confirmation before the selected measurement or stored trace is deleted: which
/// one, and what deleting it means; or why it cannot be.
fn delete(app: &mut App, ctx: &egui::Context, ch: &Chrome) {
    let Overlay::Delete(p) = &app.state.overlay else {
        return;
    };
    let k = p.confirm.clone();
    backdrop(ctx);
    let mut msg = None;
    egui::Area::new(egui::Id::new("ac2-delete"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(480.0);
                ui.label(RichText::new(&k.title).strong().size(16.0));
                ui.add_space(6.0);
                for (i, l) in k.lines.iter().enumerate() {
                    let t = RichText::new(l);
                    ui.label(if i == 0 {
                        t.color(ch.dim)
                    } else {
                        t.color(ch.warn)
                    });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if k.refused {
                        if ui
                            .button("Close")
                            .on_hover_text(keys_cue(&[egui::Key::Enter, egui::Key::Escape]))
                            .clicked()
                        {
                            msg = Some(false);
                        }
                        return;
                    }
                    if ui
                        .button(RichText::new("Delete").strong())
                        .on_hover_text(keys_cue(&[egui::Key::Delete, egui::Key::Backspace]))
                        .clicked()
                    {
                        msg = Some(true);
                    }
                    if ui
                        .button("Keep it")
                        .on_hover_text(keys_cue(&[egui::Key::N, egui::Key::Escape]))
                        .clicked()
                    {
                        msg = Some(false);
                    }
                });
                ui.label(RichText::new(&k.hint).small().color(ch.dim));
            });
        });
    if let Some(m) = msg {
        app.dispatch(Msg::Delete(m));
    }
}

/// A question with a few answers: what deleting a measurement does with its traces, where
/// a trace moves. The highlighted answer is what Enter takes; one that cannot be taken says
/// why under it.
fn choose(app: &mut App, ctx: &egui::Context, ch: &Chrome) {
    let Overlay::Choose(p) = &app.state.overlay else {
        return;
    };
    let p = p.as_ref().clone();
    backdrop(ctx);
    let mut msg = None;
    let mut hover = None;
    let id = egui::Id::new("ac2-choose");
    let moved = pointer_moved_over(ctx, egui::LayerId::new(egui::Order::Foreground, id));
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                // The New measurement rows carry a line of description each: room for it
                // on one line.
                let wide = matches!(p.purpose, crate::state::ChoicePurpose::NewMeasurement);
                ui.set_width(if wide { 640.0 } else { 520.0 });
                ui.label(RichText::new(&p.title).strong().size(16.0));
                ui.add_space(6.0);
                for (i, l) in p.lines.iter().enumerate() {
                    let t = RichText::new(l);
                    ui.label(if i == 0 {
                        t.color(ch.dim)
                    } else {
                        t.color(ch.warn)
                    });
                }
                ui.add_space(8.0);
                for (i, c) in p.choices.iter().enumerate() {
                    let mut text = RichText::new(&c.label);
                    if c.blocked.is_some() {
                        text = text.color(ch.dim);
                    } else if i == p.index {
                        text = text.strong();
                    }
                    // Full width to click, text read from the left edge like a list.
                    let r = ui.add(rest_unlit(
                        egui::Button::selectable(i == p.index, text)
                            .min_size(egui::vec2(ui.available_width(), 24.0)),
                        i == p.index,
                        moved,
                    ));
                    if r.clicked() {
                        msg = Some(Some(i));
                    }
                    if moved && r.hovered() && i != p.index {
                        hover = Some(i);
                    }
                    if let Some(why) = &c.blocked {
                        ui.label(
                            RichText::new(format!("    not possible: {why}"))
                                .small()
                                .color(ch.dim),
                        );
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    // A question whose answers include Cancel needs no second one.
                    if !p.choices.iter().any(|c| c.label == "Cancel")
                        && ui
                            .button("Cancel")
                            .on_hover_text(keys_cue(&[egui::Key::Escape]))
                            .clicked()
                    {
                        msg = Some(None);
                    }
                    ui.label(RichText::new(&p.hint).small().color(ch.dim));
                });
            });
        });
    if let Some(m) = msg {
        app.dispatch(Msg::Choose(m));
    } else if let Some(i) = hover {
        app.dispatch(Msg::ChooseHover(i));
    }
}

/// Whether the pointer has moved over the list on layer `layer` since it opened (it was not
/// drawn the frame before). A list opened under a resting pointer lights no row there: a
/// second highlight beside the cursor's would read as two choices. Once the pointer moves,
/// the row under it takes the cursor, and there is one highlight again.
pub(super) fn pointer_moved_over(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let opened = !ctx.memory(|m| m.areas().visible_last_frame(&layer));
    let over = ctx.memory(|m| m.area_rect(layer.id)).is_some_and(|r| {
        ctx.input(|i| {
            i.pointer.delta() != egui::Vec2::ZERO
                && i.pointer.hover_pos().is_some_and(|p| r.contains(p))
        })
    });
    let key = layer.id.with("pointer moved");
    ctx.data_mut(|d| {
        let moved = d.get_temp_mut_or_default::<bool>(key);
        if opened {
            *moved = false;
        }
        *moved |= over && !opened;
        *moved
    })
}

/// A list row that paints no hover fill until the pointer has `moved` over the list (the
/// cursor's own row, `on`, keeps its highlight).
pub(super) fn rest_unlit(b: egui::Button<'_>, on: bool, moved: bool) -> egui::Button<'_> {
    if on || moved {
        b
    } else {
        b.fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE)
    }
}

pub(super) fn backdrop(ctx: &egui::Context) {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("ac2-backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(140));
        });
}

/// Inside a card's edge, pixels.
pub(super) const CARD_MARGIN: i8 = 14;

pub(super) fn card(ch: &Chrome) -> egui::Frame {
    egui::Frame::new()
        .fill(ch.raised)
        .stroke(egui::Stroke::new(1.0, ch.border))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(CARD_MARGIN))
}

fn palette(app: &mut App, ctx: &egui::Context, ch: &Chrome) {
    if !matches!(app.state.overlay, Overlay::Palette(_)) {
        return;
    }
    let rows = app.state.palette_rows();
    let Overlay::Palette(p) = &app.state.overlay else {
        return;
    };
    let active = app.state.scope();
    let unsearched = app.state.palette_unsearched();
    let entries = p.items(&app.keymap, active, &rows);
    let selected = p.selected.min(entries.len().saturating_sub(1));
    let query = p.query.clone();
    backdrop(ctx);
    let mut run = None;
    egui::Area::new(egui::Id::new("ac2-palette"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 70.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(560.0);
                caret_line(ui, &format!("› {query}"), 16.0, ch);
                ui.separator();
                if entries.is_empty() {
                    ui.label(RichText::new("no matching command or row").color(ch.dim));
                }
                if crate::palette::notes_unsearched(&query, &entries) {
                    for note in &unsearched {
                        ui.label(RichText::new(note).color(ch.dim));
                    }
                }
                let first = selected.saturating_sub(PALETTE_ROWS - 1);
                for (i, e) in entries.iter().enumerate().skip(first).take(PALETTE_ROWS) {
                    let mut job = LayoutJob::default();
                    let base = egui::TextFormat {
                        font_id: egui::FontId::proportional(14.0),
                        color: ch.text,
                        ..Default::default()
                    };
                    let hit = egui::TextFormat {
                        color: ch.focus,
                        underline: egui::Stroke::new(1.0, ch.focus),
                        ..base.clone()
                    };
                    for (ci, c) in e.title().chars().enumerate() {
                        let f = if e.positions().contains(&ci) {
                            hit.clone()
                        } else {
                            base.clone()
                        };
                        job.append(&c.to_string(), 0.0, f);
                    }
                    let r = ui
                        .horizontal(|ui| {
                            ui.set_min_width(540.0);
                            let resp = ui.add(egui::Button::selectable(i == selected, job));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if let Some(k) = e.key() {
                                        ui.label(RichText::new(k).monospace().color(ch.dim));
                                    }
                                },
                            );
                            resp
                        })
                        .inner;
                    if r.clicked() {
                        run = Some(e.pick());
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "↑↓ PgUp PgDn choose · Enter runs · Esc closes · {} stops the stimulus",
                        STOP_ANYWHERE.label()
                    ))
                    .small()
                    .color(ch.dim),
                );
            });
        });
    // The wheel moves the highlight as ↑/↓ do (the list shows a window of it).
    if let Some(rows) = wheel_rows(ctx) {
        app.dispatch(Msg::Wheel { rows });
    }
    match run {
        Some(Pick::Command(c)) => app.dispatch(Msg::Command(c)),
        Some(Pick::Row { rig, key }) => {
            app.state.overlay = Overlay::None;
            app.dispatch(Msg::FindRow { rig, key });
        }
        None => {}
    }
}

fn prompt(app: &App, ctx: &egui::Context, ch: &Chrome) {
    let Overlay::Prompt(p) = &app.state.overlay else {
        return;
    };
    backdrop(ctx);
    egui::Area::new(egui::Id::new("ac2-prompt"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 120.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(p.kind.label()).strong());
                ui.add_space(4.0);
                caret_line(ui, &p.text, 18.0, ch);
                if let Some(e) = &p.error {
                    ui.label(RichText::new(e).color(ch.fault));
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Enter applies · Esc cancels")
                        .small()
                        .color(ch.dim),
                );
            });
        });
}

/// The colour a colour row stands on, as the curves are drawn in it.
fn swatch(ui: &mut egui::Ui, c: ac2_scene::primitives::Color, ch: &Chrome) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 12.0), egui::Sense::hover());
    let fill = crate::theme::c32(c);
    ui.painter().rect(
        r,
        2.0,
        fill,
        egui::Stroke::new(1.0, ch.dim),
        egui::StrokeKind::Inside,
    );
}

/// The new-measurement dialogs: one row per field, the focused row highlighted; inputs by
/// name with their meters; keys drive it, the mouse can too.
fn form(app: &mut App, ctx: &egui::Context, ch: &Chrome) {
    let Overlay::Form(f) = &app.state.overlay else {
        return;
    };
    let f = f.clone();
    let meters = app.state.input_meters();
    let families = app.state.families(&app.state.scene_theme());
    backdrop(ctx);
    let mut msg = None;
    // Where the open list hangs: under its field's value.
    let mut list_at: Option<egui::Rect> = None;
    let id = egui::Id::new("ac2-form");
    super::fixed_top::area(id, 90.0).show(ctx, |ui| {
        card(ch).show(ui, |ui| {
            ui.set_width(600.0);
            ui.label(RichText::new(f.kind.title()).strong().size(16.0));
            ui.add_space(8.0);
            let grid = |ui: &mut egui::Ui| {
                let mut in_focus = None;
                egui::Grid::new("ac2-form-grid")
                    .num_columns(3)
                    .spacing(egui::vec2(12.0, 6.0))
                    .min_col_width(0.0)
                    .show(ui, |ui| {
                        for (i, field) in f.fields.iter().enumerate() {
                            if let Some(h) = f.heading(field.id) {
                                ui.label(RichText::new(h).strong().color(ch.dim));
                                ui.end_row();
                            }
                            let focused = i == f.focus;
                            let label = RichText::new(field.label.as_str()).color(if focused {
                                ch.text
                            } else {
                                ch.dim
                            });
                            let name = ui.add(egui::Label::new(label).sense(egui::Sense::click()));
                            if name.clicked() {
                                msg = Some(FormMsg::Focus(i));
                            }
                            // Where a text field's value ends: the free space after it is the
                            // field's too, or an empty one is only as wide as its dash.
                            let mut text_end = None;
                            let cell = ui.horizontal(|ui| {
                                ui.set_min_width(250.0);
                                match &field.value {
                                    Value::Text(t) => {
                                        let selected = focused && f.selected && !t.is_empty();
                                        let shown = if selected {
                                            t.clone()
                                        } else if focused {
                                            format!("{t}▏")
                                        } else if t.is_empty() {
                                            "—".to_owned()
                                        } else {
                                            t.clone()
                                        };
                                        let mut text = RichText::new(shown).monospace();
                                        // Selected: typing replaces it, shown inverted.
                                        text = if selected {
                                            text.color(ch.panel).background_color(ch.focus)
                                        } else {
                                            text.color(ch.text)
                                        };
                                        let r = ui.add(egui::Button::selectable(focused, text));
                                        if r.clicked() {
                                            msg = Some(FormMsg::Focus(i));
                                        }
                                        text_end = Some(r.rect.right());
                                    }
                                    Value::Choice { options, .. }
                                    | Value::Channel { options, .. } => {
                                        let shown = field.display();
                                        let shown = if options.is_empty() {
                                            "—".to_owned()
                                        } else {
                                            shown
                                        };
                                        if ui.small_button("‹").clicked() {
                                            msg = Some(FormMsg::Cycle(i, -1));
                                        }
                                        let channel = matches!(field.value, Value::Channel { .. });
                                        let shown = if channel && !options.is_empty() {
                                            format!("{shown}  ▾")
                                        } else {
                                            shown
                                        };
                                        let text = RichText::new(shown).color(ch.text);
                                        let b = egui::Button::selectable(focused, text);
                                        let r = if channel {
                                            // Fixed width: the meters line up.
                                            ui.add_sized([170.0, 20.0], b)
                                        } else {
                                            ui.add(b)
                                        };
                                        if f.list.as_ref().is_some_and(|l| l.field == i) {
                                            list_at = Some(r.rect);
                                        }
                                        if r.clicked() {
                                            // A channel is picked from its list; a choice
                                            // of a few steps on.
                                            msg = Some(if channel {
                                                FormMsg::List(i)
                                            } else {
                                                FormMsg::Cycle(i, 1)
                                            });
                                        }
                                        if field.id == crate::forms::FieldId::Colour
                                            && let Some(c) = f.colour_now()
                                        {
                                            swatch(ui, families.family(c).base, ch);
                                        }
                                        if ui.small_button("›").clicked() {
                                            msg = Some(FormMsg::Cycle(i, 1));
                                        }
                                        for c in f.field_meters(i) {
                                            let m = meters.get(&c).cloned().unwrap_or_else(
                                                ac2_scene::meter::MeterReading::none,
                                            );
                                            super::stream::meter(ui, &m, ch);
                                        }
                                    }
                                }
                            });
                            if let Some(x) = text_end {
                                let mut free = cell.response.rect;
                                free.min.x = x.min(free.max.x);
                                let id = ui.id().with(("text-field", i));
                                if ui.interact(free, id, egui::Sense::click()).clicked() {
                                    msg = Some(FormMsg::Focus(i));
                                }
                            }
                            ui.label(RichText::new(&field.hint).small().color(ch.dim));
                            if focused {
                                let mut row = name.rect.union(cell.response.rect);
                                if i == 0 {
                                    // With the heading over it.
                                    row.min.y = ui.min_rect().top();
                                }
                                in_focus = Some(row);
                            }
                            ui.end_row();
                        }
                    });
                in_focus
            };
            let mut pressed = None;
            let under = |ui: &mut egui::Ui| {
                if let Some(e) = &f.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(ch.fault));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let verb = f.kind.verb();
                    if ui
                        .button(verb)
                        .on_hover_text(keys_cue(&[egui::Key::Enter]))
                        .clicked()
                    {
                        pressed = Some(FormMsg::Submit);
                    }
                    if ui
                        .button("Cancel")
                        .on_hover_text(keys_cue(&[egui::Key::Escape]))
                        .clicked()
                    {
                        pressed = Some(FormMsg::Cancel);
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(f.keys_hint()).small().color(ch.dim));
                if let Some(note) = f.kind.close_note() {
                    ui.label(RichText::new(note).small().color(ch.armed));
                }
            };
            let (id, focus) = (id.with(f.kind.title()), (f.focus, f.fields.len()));
            super::fixed_top::rows_and_under(ui, id, focus, grid, under);
            msg = pressed.or(msg.take());
        });
    });
    if let (Some(l), Some(at)) = (&f.list, list_at)
        && let Some(row) = channel_list(ctx, ch, l, at, &meters)
    {
        msg = Some(row);
    }
    if let Some(m) = msg {
        app.dispatch(Msg::Form(m));
    }
}

/// The open list of a dialog's channel field, hung under the field's value: one line per
/// channel, inputs with their meters, the cursor's line highlighted and kept in view. The
/// line clicked, else the line the moved pointer is on, if any.
fn channel_list(
    ctx: &egui::Context,
    ch: &Chrome,
    l: &crate::forms::ChannelList,
    at: egui::Rect,
    meters: &std::collections::BTreeMap<u16, ac2_scene::meter::MeterReading>,
) -> Option<FormMsg> {
    let mut clicked = None;
    let mut hover = None;
    let id = egui::Id::new("ac2-form-list");
    let moved = pointer_moved_over(ctx, egui::LayerId::new(egui::Order::Tooltip, id));
    egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .fixed_pos(at.left_bottom() + egui::vec2(0.0, 2.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(300.0);
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for (i, r) in l.rows.iter().enumerate() {
                            if let Some(h) = l.heading(i) {
                                ui.label(RichText::new(h).small().color(ch.dim));
                            }
                            ui.horizontal(|ui| {
                                let on = i == l.cursor;
                                let text = RichText::new(r.name.as_str()).color(ch.text);
                                let b = ui.add_sized(
                                    [170.0, 20.0],
                                    rest_unlit(egui::Button::selectable(on, text), on, moved),
                                );
                                if moved && b.hovered() && !on {
                                    hover = Some(i);
                                }
                                // Brought into view when the cursor moves to it, not
                                // every frame: the wheel can still scroll away from it.
                                let seen = egui::Id::new("ac2-form-list-cursor");
                                if on && ui.data(|d| d.get_temp::<usize>(seen)) != Some(i) {
                                    b.scroll_to_me(None);
                                    ui.data_mut(|d| d.insert_temp(seen, i));
                                }
                                if b.clicked() {
                                    clicked = Some(i);
                                }
                                if let Some(c) = r.channel.filter(|_| l.inputs) {
                                    let m = meters
                                        .get(&c)
                                        .cloned()
                                        .unwrap_or_else(ac2_scene::meter::MeterReading::none);
                                    super::stream::meter(ui, &m, ch);
                                }
                            });
                        }
                    });
            });
        });
    clicked
        .map(FormMsg::ListPick)
        .or(hover.map(FormMsg::ListHover))
}

/// The candidate list of an ambiguous delay finding, over the top of the transfer pane. No
/// backdrop: the IR and transfer plots it is chosen from stay visible.
fn delay_pick(app: &App, ctx: &egui::Context, ch: &Chrome) {
    let Overlay::DelayPick(c) = &app.state.overlay else {
        return;
    };
    egui::Area::new(egui::Id::new("ac2-delay-pick"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 72.0))
        .interactable(false)
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(format!("{}: pick the delay", c.name)).strong());
                ui.label(
                    RichText::new(ac2_scene::finding::outcome_text(&c.finding.outcome))
                        .small()
                        .color(ch.armed),
                );
                if let Some(note) = ac2_scene::finding::ambiguity_note(&c.finding.outcome) {
                    ui.label(RichText::new(note).small().color(ch.text));
                }
                ui.add_space(6.0);
                let rows = c.rows();
                for (i, r) in rows.iter().enumerate() {
                    let on = i == c.selected;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if on { "▸" } else { " " })
                                .monospace()
                                .color(ch.focus),
                        );
                        ui.label(RichText::new(&r.key).monospace().strong().color(ch.focus));
                        ui.label(RichText::new(&r.text).monospace().color(if on {
                            ch.focus
                        } else {
                            ch.text
                        }));
                    });
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "{} · {}",
                        ac2_scene::finding::band_text(c.finding.band),
                        ac2_scene::finding::confidence_text(&c.finding.confidence)
                    ))
                    .small()
                    .color(ch.dim),
                );
                ui.label(
                    RichText::new(delay_pick_keys(
                        &app.keymap,
                        app.state.scope(),
                        rows.len(),
                        crate::keys::label_style(),
                    ))
                    .small()
                    .color(ch.dim),
                );
            });
        });
}

/// The delay candidates' key line: the fixed picks, then the strongest peak by whatever
/// chord runs it with the view's keys (none when it is unbound: the window takes the
/// remaining keys only while it is open, so the palette is no way to it then).
fn delay_pick_keys(keymap: &Keymap, scope: Scope, rows: usize, style: LabelStyle) -> String {
    let strongest = keymap
        .first_chord(CommandId::InsertStrongest, scope)
        .map(|c| format!(" · {} strongest", c.label_in(style)))
        .unwrap_or_default();
    format!(
        "{} or ↑↓ Enter inserts{strongest} · Esc closes",
        ac2_scene::finding::pick_keys(rows)
    )
}

/// Whole rows the wheel moved this frame (down positive), for lists that show a window of
/// their rows: a row per line of a wheel notch, at least one when it moved at all so a
/// touchpad moves the list too.
pub(super) fn wheel_rows(ctx: &egui::Context) -> Option<i32> {
    let lines: f32 = ctx.input(|i| {
        i.raw
            .events
            .iter()
            .map(|e| match e {
                egui::Event::MouseWheel { unit, delta, .. } => match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Point => delta.y / 50.0,
                    egui::MouseWheelUnit::Page => delta.y * PALETTE_ROWS as f32,
                },
                _ => 0.0,
            })
            .sum()
    });
    if lines == 0.0 {
        return None;
    }
    // Content moving down (positive) is the list scrolling up.
    let rows = (lines.abs().round() as i32).max(1);
    Some(if lines > 0.0 { -rows } else { rows })
}

/// Text followed by a caret.
fn caret_line(ui: &mut egui::Ui, text: &str, size: f32, ch: &Chrome) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let r = ui.label(RichText::new(text).size(size).color(ch.text));
        let x = r.rect.right() + 2.0;
        let (y0, y1) = (r.rect.top() + 2.0, r.rect.bottom() - 2.0);
        ui.painter().line_segment(
            [egui::pos2(x, y0), egui::pos2(x, y1)],
            egui::Stroke::new(1.5, ch.focus),
        );
    });
}

/// Under the toasts: the panes' bottom margin (6) and the hint strip's inset (2) around the
/// focused pane's key-hint line.
const TOAST_BOTTOM_RESERVED: f32 = super::panes::HINT_H + 8.0;

/// The toasts, laid out by [`ac2_scene::toast`] with the drawn font's measures: a click
/// dismisses one, the pointer resting on them holds them all.
fn toasts(app: &mut App, ctx: &egui::Context, top: f32) {
    let mut held = false;
    let mut dismiss = None;
    // The naked stage is the data alone: a toast would be the one word on it. Its time
    // runs unheld as anywhere, so none waits to show when the step changes.
    if !app.state.toasts.list.is_empty() && !app.state.naked_stage() {
        let theme = app.theme();
        let screen = ctx.content_rect();
        let font = egui::FontId::proportional(theme.font_size + 1.0);
        let line_h = ctx.fonts_mut(|f| f.row_height(&font));
        let measure = |s: &str| {
            ctx.fonts_mut(|f| {
                f.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE)
                    .size()
                    .x
            })
        };
        let area = ac2_scene::toast::area(
            screen.width(),
            screen.height(),
            top - screen.min.y,
            TOAST_BOTTOM_RESERVED,
        );
        let texts: Vec<&str> = app
            .state
            .toasts
            .list
            .iter()
            .map(|t| t.text.as_str())
            .collect();
        let boxes = ac2_scene::toast::stack(&texts, area, line_h, &measure);
        let n = boxes.len();
        for (k, b) in boxes.into_iter().enumerate() {
            let t = &app.state.toasts.list[b.index];
            let c = ac2_scene::toast::colors(t.severity, &theme);
            let min = screen.min + egui::vec2(b.rect.x, b.rect.y);
            let size = egui::vec2(b.rect.w, b.rect.h);
            let text = t.text.clone();
            let id = t.id;
            // Keyed by place from the newest, not by toast: an area egui has not seen
            // before is drawn invisibly for a pass to measure it, and a toast must show
            // the moment it comes.
            let resp = egui::Area::new(egui::Id::new(("ac2-toast", n - 1 - k)))
                .order(egui::Order::Tooltip)
                .fixed_pos(min)
                .fade_in(false)
                .show(ctx, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                    let p = ui.painter();
                    p.rect_filled(rect, 4.0, c32(c.background));
                    p.rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(1.0, c32(c.border)),
                        egui::StrokeKind::Inside,
                    );
                    for (i, line) in b.lines.iter().enumerate() {
                        p.text(
                            rect.min
                                + egui::vec2(
                                    ac2_scene::toast::PAD_X,
                                    ac2_scene::toast::PAD_Y + i as f32 * line_h,
                                ),
                            egui::Align2::LEFT_TOP,
                            line,
                            font.clone(),
                            c32(c.text),
                        );
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text)
                    });
                    resp
                })
                .inner;
            held |= resp.hovered();
            if resp.clicked() {
                dismiss = Some(id);
            }
        }
    }
    if let Some(id) = dismiss {
        app.dispatch(Msg::DismissToast(id));
    } else if held != app.state.toasts.held {
        app.dispatch(Msg::ToastsHeld(held));
    }
}

/// The recent notifications, newest first, each with its severity and how long ago it
/// came; scrolled by the keys like the help.
fn notifications(app: &mut App, ctx: &egui::Context, ch: &Chrome) {
    backdrop(ctx);
    let theme = app.theme();
    let screen = ctx.content_rect();
    let width = (screen.width() - 40.0).clamp(320.0, 760.0);
    let left = screen.center().x - width / 2.0;
    let now = app.state.now_s;
    egui::Area::new(egui::Id::new("ac2-notifications"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(left.max(screen.min.x), screen.min.y + 40.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(width - 28.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Recent notifications").strong().size(16.0));
                    ui.label(
                        RichText::new(format!(
                            "newest first · the last {} · ↑↓ PgUp PgDn scroll · Esc closes",
                            ac2_scene::toast::LOG_LEN
                        ))
                        .color(ch.dim),
                    );
                });
                ui.add_space(6.0);
                if app.state.notices.is_empty() {
                    ui.label(RichText::new("nothing yet").color(ch.dim));
                }
                let out = egui::ScrollArea::vertical()
                    .max_height((screen.height() - 150.0).max(120.0))
                    .auto_shrink([false, true])
                    .vertical_scroll_offset(app.state.help_scroll)
                    .show(ui, |ui| {
                        for n in app.state.notices.iter().rev() {
                            notice_row(ui, n, now, &theme, ch);
                        }
                    });
                let max = (out.content_size.y - out.inner_rect.height()).max(0.0);
                app.state.help_scroll = out.state.offset.y.clamp(0.0, max);
                app.state.help_page = (out.inner_rect.height() - HELP_LINE).max(HELP_LINE);
            });
        });
}

fn notice_row(
    ui: &mut egui::Ui,
    n: &crate::state::Notice,
    now: f64,
    theme: &ac2_scene::Theme,
    ch: &Chrome,
) {
    use ac2_scene::banner::Severity;
    let c = ac2_scene::toast::colors(n.severity, theme);
    let word = match n.severity {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Fault => "error",
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(" {word} "))
                .small()
                .color(c32(c.text))
                .background_color(c32(c.background)),
        );
        let mut when = ac2_scene::format::ago(now - n.at_s);
        if n.count > 1 {
            when.push_str(&format!(" · ×{}", n.count));
        }
        ui.label(RichText::new(when).small().color(ch.dim));
    });
    ui.add(egui::Label::new(RichText::new(&n.text).color(ch.text)).wrap());
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The strongest-peak hint names the chord the keymap runs it by, and goes with it.
    #[test]
    fn delay_pick_hint_follows_the_insert_strongest_binding() {
        let (t, pc) = (Scope::Transfer, LabelStyle::Pc);
        let default = delay_pick_keys(&Keymap::default(), t, 3, pc);
        assert!(default.contains(" · Shift+X strongest · "), "{default}");
        let mac = delay_pick_keys(&Keymap::default(), t, 3, LabelStyle::Mac);
        assert!(mac.contains(" · ⇧X strongest · "), "{mac}");
        let moved = Keymap::from_toml("[transfer]\ninsert_strongest = \"Alt+J\"\n").expect("valid");
        let moved = delay_pick_keys(&moved, t, 3, pc);
        assert!(moved.contains(" · Alt+J strongest · "), "{moved}");
        assert!(!moved.contains("Shift+X"), "{moved}");
        let gone = Keymap::from_toml("[transfer]\ninsert_strongest = []\n").expect("valid");
        let gone = delay_pick_keys(&gone, t, 3, pc);
        assert!(!gone.contains("strongest"), "{gone}");
        assert!(gone.ends_with("Enter inserts · Esc closes"), "{gone}");
    }
}

#[cfg(test)]
mod list_tests;
