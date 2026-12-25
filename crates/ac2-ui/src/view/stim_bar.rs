//! The stimulus bar along the window's bottom: its widgets
//! ([`crate::state::AppState::stim_bar`] says what they show). Every string comes from the scene; this places them and turns
//! clicks and the wheel into [`BarMsg`].

use ac2_scene::stim_bar::{BarField, BarMenu, Field, OutputNote, Second, StimBar};
use eframe::egui::{self, Color32, RichText};

use crate::app::App;
use crate::keys::CommandId;
use crate::state::{BarEdit, BarMsg, Msg, Overlay};
use crate::theme::Chrome;

use super::chrome::{BAR_GAP, text_width};
use super::segment::tone_color;

/// The bar's height inside its frame: one row of body text with a button's padding.
const ROW_H: f32 = 22.0;
/// The coloured edge along the bar's top while the stimulus is armed or sounding.
const EDGE_W: f32 = 2.0;

/// Room kept between Stop and Fire: a click that misses Stop lands on nothing, never on
/// Fire.
const FIRE_GAP: f32 = 32.0;

/// What a click on the bar asks for, sent once the bar is drawn.
enum Act {
    Bar(BarMsg),
    Command(CommandId),
}

/// The bar's widgets' widths at `b`, to pick how narrow it must be.
fn width(ui: &egui::Ui, b: &StimBar) -> f32 {
    let w = |t: &str| text_width(ui, &RichText::new(t).into()) + BAR_GAP + 12.0;
    let mut sum = w(&b.badge) + w(&b.signal.text);
    if b.settings {
        sum += w(&b.level.text) + w(&b.outputs.text) + 2.0 * (ROW_H + BAR_GAP);
    }
    if b.source.is_some() {
        sum += source_cell_width(ui, b.source_chars) + BAR_GAP;
    }
    for t in [&b.rig, &b.max, &b.running, &b.hint, &b.stop]
        .into_iter()
        .flatten()
    {
        sum += w(t);
    }
    for f in [b.second.as_ref().map(|(_, f)| f), b.lock.as_ref()]
        .into_iter()
        .flatten()
    {
        sum += w(&f.text);
    }
    if b.lock.is_some() {
        // A plain label: its text and the item spacing before it, no button padding.
        sum += text_width(ui, &RichText::new(LOCK_SEP).into()) + BAR_GAP;
    }
    if let Some(t) = b.fire {
        sum += w(t);
    }
    if b.fire.is_some() {
        sum += FIRE_GAP;
    }
    let stop_w = w(CHIP_STOP);
    sum + b.chips.iter().map(|(t, _)| w(t)).sum::<f32>()
        + b.gen_chips.iter().map(|c| w(&c.text) + stop_w).sum::<f32>()
        + b.gen_more.as_ref().map_or(0.0, |m| w(&m.text))
}

/// The ■ of another generator's chip.
const CHIP_STOP: &str = "■";

/// The width of the source's cell: `chars` characters of a name, whatever it is, so the
/// fields after it never move with its length.
pub(super) fn source_cell_width(ui: &egui::Ui, chars: usize) -> f32 {
    text_width(ui, &RichText::new("n".repeat(chars)).into())
}

/// The source in its cell: elided if it is wider still, its full text on hover.
pub(super) fn source_cell(
    ui: &mut egui::Ui,
    ch: &Chrome,
    f: &Field,
    chars: usize,
) -> egui::Response {
    let w = source_cell_width(ui, chars);
    ui.allocate_ui_with_layout(
        egui::vec2(w, ROW_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(RichText::new(&f.text).color(ch.dim)).truncate())
                .on_hover_text(&f.tip)
        },
    )
    .inner
}

/// Between the sine's frequency and its lock item.
const LOCK_SEP: &str = "·";

/// The bar drawn in the bottom panel.
pub(super) fn stim_bar(app: &mut App, ui: &mut egui::Ui, ch: &Chrome) {
    let full = app.state.stim_bar();
    let room = ui.available_width();
    let b = (0..StimBar::STEPS)
        .map(|n| full.narrowed(n))
        .find(|n| width(ui, n) <= room)
        .unwrap_or_else(|| full.narrowed(StimBar::STEPS - 1));
    if let Some(t) = b.edge {
        let r = ui.max_rect().expand2(egui::vec2(10.0, 6.0));
        ui.painter().rect_filled(
            egui::Rect::from_min_size(r.min, egui::vec2(r.width(), EDGE_W)),
            0.0,
            tone_color(ch, t),
        );
    }
    if b.running.is_some() {
        // The running time counts seconds.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    let edit = match &app.state.overlay {
        Overlay::Bar(e) => Some(e.clone()),
        _ => None,
    };
    let mut acts = Vec::new();
    let mut menu_at = None;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = BAR_GAP;
        ui.set_min_height(ROW_H);
        if let Some(r) = &b.rig {
            ui.label(RichText::new(r).strong().color(ch.text));
        }
        badge(ui, ch, &b, &mut acts);
        if let Some(f) = &b.source {
            source_cell(ui, ch, f, b.source_chars);
        }
        let signal = menu_field(ui, ch, &b.signal);
        if signal.clicked() {
            acts.push(Act::Bar(BarMsg::Menu(BarMenu::Signal)));
        }
        if let Some((kind, f)) = &b.second {
            let field = match kind {
                Second::Freq => Some(BarField::Freq),
                Second::Band => Some(BarField::Band),
                Second::Period => Some(BarField::Period),
                Second::Sweep => None,
            };
            let r = text_field(ui, ch, f);
            if let Some(field) = field {
                field_acts(ui, &r, f, field, &mut acts);
            }
        }
        if let Some(f) = &b.lock {
            // The frequency and its lock read as one, `1000.49 Hz · on bin`.
            ui.label(RichText::new(LOCK_SEP).color(ch.dim));
            // A toggle, no menu: a click turns the lock on or off.
            let color = if f.editable { ch.text } else { ch.dim };
            let r = ui
                .add_enabled(
                    f.editable,
                    egui::Button::new(RichText::new(&f.text).color(color))
                        .min_size(egui::vec2(0.0, ROW_H)),
                )
                .on_hover_text(&f.tip)
                .on_disabled_hover_text(&f.tip);
            if r.clicked() {
                acts.push(Act::Bar(BarMsg::Lock));
            }
        }
        let outputs_rect = if b.settings {
            if ui
                .add_enabled(
                    b.minus,
                    egui::Button::new(b.minus_text).min_size(egui::vec2(ROW_H, ROW_H)),
                )
                .on_hover_text(b.minus_tip)
                .on_disabled_hover_text(b.minus_tip)
                .clicked()
            {
                acts.push(Act::Bar(BarMsg::Level(-1)));
            }
            let level = text_field(ui, ch, &b.level);
            field_acts(ui, &level, &b.level, BarField::Level, &mut acts);
            if ui
                .add_enabled(
                    b.plus,
                    egui::Button::new(b.plus_text).min_size(egui::vec2(ROW_H, ROW_H)),
                )
                .on_hover_text(b.plus_tip)
                .on_disabled_hover_text(b.plus_tip)
                .clicked()
            {
                acts.push(Act::Bar(BarMsg::Level(1)));
            }
            if let Some(m) = &b.max {
                ui.label(RichText::new(m).color(ch.dim));
            }
            let outputs = menu_field(ui, ch, &b.outputs);
            if outputs.clicked() {
                acts.push(Act::Bar(BarMsg::Menu(BarMenu::Outputs)));
            }
            Some(outputs.rect)
        } else {
            None
        };
        if let Some(t) = &b.running {
            ui.label(RichText::new(t).strong().color(ch.text));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(s) = &b.stop
                && ui
                    .add(egui::Button::new(RichText::new(s).strong().color(ch.fault)).frame(false))
                    .on_hover_text(&b.stop_tip)
                    .clicked()
            {
                acts.push(Act::Command(CommandId::StopAnywhere));
            }
            if b.fire.is_some() {
                ui.add_space(FIRE_GAP);
            }
            for (text, firing) in b.chips.iter().rev() {
                let c = if *firing { ch.fault } else { ch.warn };
                ui.label(RichText::new(text).strong().color(c));
            }
            gen_chips(ui, ch, &b, &mut acts);
            // Fire plays what is armed: the armed colour, as the badge has it, not Stop's.
            if let Some(f) = b.fire
                && ui
                    .add(
                        egui::Button::new(RichText::new(f).strong().color(ch.on_warn_fill))
                            .fill(ch.warn_fill),
                    )
                    .on_hover_text(ac2_scene::stim_bar::FIRE_TIP)
                    .clicked()
            {
                acts.push(Act::Bar(BarMsg::Fire));
            }
            if let Some(h) = &b.hint {
                let r = ui.label(RichText::new(h).color(ch.dim));
                if !b.hint_tip.is_empty() {
                    r.on_hover_text(&b.hint_tip);
                }
            }
        });
        menu_at = match &edit {
            Some(BarEdit::Menu {
                menu: BarMenu::Signal,
                ..
            }) => Some(signal.rect),
            Some(BarEdit::Menu {
                menu: BarMenu::Outputs,
                ..
            }) => outputs_rect,
            _ => None,
        };
    });
    let mut popup = None;
    if let (Some(at), Some(BarEdit::Menu { menu, index })) = (menu_at, &edit) {
        popup = Some(menu_popup(app, ui.ctx(), ch, at, *menu, *index, &mut acts));
    }
    // A click anywhere but the bar or its menu lets the keys go.
    let outside = edit.is_some()
        && ui.ctx().input(|i| i.pointer.any_click())
        && ui.ctx().pointer_interact_pos().is_some_and(|p| {
            !row.response.rect.contains(p) && popup.is_none_or(|r: egui::Rect| !r.contains(p))
        });
    if outside && acts.is_empty() {
        acts.push(Act::Bar(BarMsg::Leave));
    }
    for a in acts {
        match a {
            Act::Bar(m) => app.dispatch(Msg::Bar(m)),
            Act::Command(c) => app.dispatch(Msg::Command(c)),
        }
    }
}

/// The other generators of the rig shown, right to left: a chip each with its ■, or one
/// `+N` on a narrow bar (its hover names them; it takes no click). A click on a chip shows
/// its measurement; an ad-hoc generator's has none to show, only its ■ acts.
fn gen_chips(ui: &mut egui::Ui, ch: &Chrome, b: &StimBar, acts: &mut Vec<Act>) {
    if let Some(m) = &b.gen_more {
        ui.label(
            RichText::new(&m.text)
                .strong()
                .color(tone_color(ch, m.tone)),
        )
        .on_hover_text(&m.tip);
    }
    for c in b.gen_chips.iter().rev() {
        let color = tone_color(ch, c.tone);
        if ui
            .add(egui::Button::new(RichText::new(CHIP_STOP).color(color)).frame(false))
            .on_hover_text(&c.stop_tip)
            .clicked()
        {
            acts.push(Act::Bar(BarMsg::ChipStop(c.key)));
        }
        let meas = matches!(c.key, ac2_proto::model::GenKey::Meas { .. });
        let sense = if meas {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let r = ui
            .add(
                egui::Button::new(RichText::new(&c.text).strong().color(color))
                    .frame(false)
                    .sense(sense),
            )
            .on_hover_text(&c.tip);
        if meas && r.clicked() {
            acts.push(Act::Bar(BarMsg::Chip(c.key)));
        }
    }
}

/// The badge: filled while armed or sounding, a click doing what Space would.
fn badge(ui: &mut egui::Ui, ch: &Chrome, b: &StimBar, acts: &mut Vec<Act>) {
    let (fill, text) = match (b.badge_filled, b.badge_tone) {
        (true, ac2_scene::top_bar::Tone::Fault) => (ch.fault_fill, ch.on_fault_fill),
        (true, _) => (ch.warn_fill, ch.on_warn_fill),
        (false, t) => (Color32::TRANSPARENT, tone_color(ch, t)),
    };
    let button = egui::Button::new(RichText::new(&b.badge).strong().color(text))
        .fill(fill)
        .frame(b.badge_filled)
        .min_size(egui::vec2(0.0, ROW_H))
        .sense(if b.badge_clickable {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        });
    let mut r = ui.add(button);
    if b.badge_clickable {
        r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if r.on_hover_text(&b.badge_tip).clicked() && b.badge_clickable {
        acts.push(Act::Bar(BarMsg::Badge));
    }
}

/// A field that opens a menu: its text and a ▾, drawn, since the UI font has no such glyph.
fn menu_field(ui: &mut egui::Ui, ch: &Chrome, f: &Field) -> egui::Response {
    let color = if f.editable { ch.text } else { ch.dim };
    let text = if f.editable {
        format!("{}    ", f.text)
    } else {
        f.text.clone()
    };
    let r = ui.add_enabled(
        f.editable,
        egui::Button::new(RichText::new(text).color(color)).min_size(egui::vec2(0.0, ROW_H)),
    );
    if f.editable {
        let (cx, cy) = (r.rect.right() - 11.0, r.rect.center().y);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(cx - 3.5, cy - 1.5),
                egui::pos2(cx + 3.5, cy - 1.5),
                egui::pos2(cx, cy + 2.5),
            ],
            ch.dim,
            egui::Stroke::NONE,
        ));
    }
    r.on_hover_text(&f.tip).on_disabled_hover_text(&f.tip)
}

/// A field typed into: its value, or what is typed so far with a caret and a refusal.
fn text_field(ui: &mut egui::Ui, ch: &Chrome, f: &Field) -> egui::Response {
    let (text, color, stroke) = match &f.typing {
        Some((t, _)) => (
            format!("{t}{}", ac2_scene::stim_bar::CARET),
            ch.text,
            egui::Stroke::new(1.0, ch.focus),
        ),
        None => (
            f.text.clone(),
            if f.editable { ch.text } else { ch.dim },
            egui::Stroke::NONE,
        ),
    };
    let button = egui::Button::new(RichText::new(text).color(color))
        .stroke(stroke)
        .frame(f.editable || f.typing.is_some())
        .min_size(egui::vec2(48.0, ROW_H))
        .sense(if f.editable {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        });
    let r = ui.add(button);
    if let Some((_, Some(e))) = &f.typing {
        ui.label(RichText::new(e).color(ch.fault));
    }
    r.on_hover_text(&f.tip)
}

/// A typed field clicked or scrolled over.
fn field_acts(ui: &egui::Ui, r: &egui::Response, f: &Field, field: BarField, acts: &mut Vec<Act>) {
    if !f.editable {
        return;
    }
    if r.clicked() {
        acts.push(Act::Bar(BarMsg::Type(field)));
    }
    // The wheel up raises the value: rows down are steps down.
    if r.hovered()
        && let Some(rows) = super::overlays::wheel_rows(ui.ctx())
    {
        acts.push(Act::Bar(BarMsg::Wheel(field, -rows)));
    }
}

/// The open menu, above its field: the signals, or the stream's outputs with a tick each.
fn menu_popup(
    app: &App,
    ctx: &egui::Context,
    ch: &Chrome,
    at: egui::Rect,
    menu: BarMenu,
    index: usize,
    acts: &mut Vec<Act>,
) -> egui::Rect {
    let st = &app.state;
    let id = egui::Id::new("ac2-stim-menu");
    let moved =
        super::overlays::pointer_moved_over(ctx, egui::LayerId::new(egui::Order::Foreground, id));
    let mut hover = None;
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(at.left_top() - egui::vec2(0.0, 4.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(at.width().max(160.0));
                match menu {
                    BarMenu::Signal => {
                        let now = st.rig.stimulus.generator;
                        for (i, (kind, name)) in
                            ac2_scene::stim_bar::signal_menu().into_iter().enumerate()
                        {
                            let text = RichText::new(name).color(ch.text);
                            let r = ui.add(super::overlays::rest_unlit(
                                egui::Button::selectable(kind == now, text),
                                kind == now,
                                moved,
                            ));
                            keyed(ui, ch, &r, i == index);
                            if moved && r.hovered() && i != index {
                                hover = Some(i);
                            }
                            if r.clicked() {
                                acts.push(Act::Bar(BarMsg::Signal(kind)));
                            }
                        }
                    }
                    BarMenu::Outputs => {
                        let rows = st.bar_output_rows();
                        // A resting pointer lights no box: the cursor's outline is the one
                        // highlight until the pointer moves.
                        if !moved {
                            let v = ui.visuals_mut();
                            v.widgets.hovered = v.widgets.inactive;
                        }
                        for (i, row) in rows.into_iter().enumerate() {
                            let mut on = row.ticked;
                            // Not connected at open: it plays into nothing until the
                            // stream is opened with it, so it reads weak.
                            let color = if row.note == Some(OutputNote::NotConnected) {
                                ch.dim
                            } else {
                                ch.text
                            };
                            let name = match row.note {
                                Some(n) => format!("{} · {}", row.name, n.text()),
                                None => row.name,
                            };
                            // Another generator's: greyed, its owner on hover, no tick.
                            let r = match &row.owner {
                                Some(owner) => ui
                                    .add_enabled(
                                        false,
                                        egui::Checkbox::new(&mut on, RichText::new(name)),
                                    )
                                    .on_disabled_hover_text(owner),
                                None => ui.checkbox(&mut on, RichText::new(name).color(color)),
                            };
                            keyed(ui, ch, &r, i == index);
                            if r.changed() {
                                acts.push(Act::Bar(BarMsg::Output(row.channel)));
                            }
                            if moved && r.hovered() && i != index {
                                hover = Some(i);
                            }
                        }
                    }
                }
            });
        });
    if let Some(i) = hover {
        acts.push(Act::Bar(BarMsg::MenuHover(i)));
    }
    area.response.rect
}

/// The menu row ↑/↓ are on, outlined.
fn keyed(ui: &egui::Ui, ch: &Chrome, r: &egui::Response, on: bool) {
    if on {
        ui.painter().rect_stroke(
            r.rect.expand(1.0),
            2.0,
            egui::Stroke::new(1.0, ch.focus),
            egui::StrokeKind::Outside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source's cell is as wide for a 3-character name as for a 30-character one: what
    /// follows it starts at the same x.
    #[test]
    fn the_fields_after_the_source_never_move_with_its_name() {
        let ctx = egui::Context::default();
        crate::app::install_fonts(&ctx);
        let ch = crate::theme::chrome(&ac2_scene::theme::Theme::dark());
        let mut after = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for name in ["Sub", "Main left hang upper array 30"] {
                let f = ac2_scene::stim_bar::source(ac2_scene::stim_bar::BarSource::Meas(name))
                    .expect("a source");
                ui.horizontal(|ui| {
                    source_cell(ui, &ch, &f, ac2_scene::stim_bar::SOURCE_CHARS);
                    after.push(ui.cursor().min.x);
                });
            }
        });
        out.textures_delta.clear();
        assert_eq!(after.len(), 2);
        assert!((after[0] - after[1]).abs() < 0.01, "{after:?}");
    }
}
