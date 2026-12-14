//! One row of the measurement tree beside the panes.

use ac2_proto::model::TraceOwner;
use ac2_scene::meas_list::{Mark, TreeKey, TreeRow};
use eframe::egui::{self, Color32, RichText};

use ac2_proto::units::RigId;

use crate::state::{DragItem, DragMsg, Msg};
use crate::theme::Chrome;

/// The tooltips of the tree's rows, with the keys that do the same.
pub(super) struct RowTips {
    pub(super) meas: String,
    /// The edit button's, with the key that edits the selected row.
    pub(super) edit: String,
    pub(super) select: String,
}

/// Width of a row's colour dot, which is also its show / hide toggle.
const EYE_W: f32 = 18.0;
/// How far a row under a header is indented.
const INDENT: f32 = 14.0;
/// The edit button at a measurement row's right end: as tall as the name's line, so the
/// detail lines under the name stay readable beside it.
const EDIT_SIZE: egui::Vec2 = egui::vec2(18.0, 16.0);

/// How far (points) the pointer moves with the button held on a row before the row is
/// dragged: a click that wobbles a little stays a click.
pub(crate) const ROW_DRAG_START: f32 = 6.0;

/// A fold arrow before a heading named `name`: pointing right when `folded`, down when
/// not; its hover tip and accessible label say what a click does (`Unfold Inputs`).
pub(in crate::view) fn fold_arrow(
    ui: &mut egui::Ui,
    folded: bool,
    name: &str,
    ch: &Chrome,
) -> egui::Response {
    let what = if folded { "Unfold" } else { "Fold" };
    let (rect, r) = ui.allocate_exact_size(egui::vec2(EYE_W, 22.0), egui::Sense::click());
    let label = format!("{what} {name}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    // Drawn, not a glyph: the arrow characters are missing from the UI font.
    let c = egui::pos2(rect.center().x, rect.min.y + 9.0);
    let color = if r.hovered() { ch.text } else { ch.dim };
    let points = if folded {
        vec![
            c + egui::vec2(-2.5, -4.5),
            c + egui::vec2(3.5, 0.0),
            c + egui::vec2(-2.5, 4.5),
        ]
    } else {
        vec![
            c + egui::vec2(-4.5, -2.5),
            c + egui::vec2(4.5, -2.5),
            c + egui::vec2(0.0, 3.5),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
    r.on_hover_text(label)
}

/// One row of the measurement tree: a header (its fold arrow, its tag and name over its
/// state) or a row under it (its tree line, its dot when it has a curve to show or hide,
/// its name over what it is). `reveal`: the tree scrolls the row into view. Pressed and
/// moved, a row other than a heading starts a drag onto the panes or another row (unless
/// one is `dragging` already). The row is rig `rig`'s: a click on a row of a rig other than
/// `shown` shows that rig first. Returns the message and where the row was drawn.
#[allow(clippy::too_many_arguments)]
pub(super) fn tree_row(
    ui: &mut egui::Ui,
    (rig, shown): (RigId, RigId),
    row: &TreeRow,
    tips: &RowTips,
    ch: &Chrome,
    theme: &ac2_scene::theme::Theme,
    reveal: bool,
    dragging: bool,
) -> (Option<Msg>, egui::Rect) {
    let mut click = None;
    let on_rig = |m: Msg| {
        if rig == shown {
            m
        } else {
            Msg::OnRig(rig, Box::new(m))
        }
    };
    // What the row's fold arrow toggles: a measurement's or the imported group (on the
    // row's rig), or the rig's whole branch (this app's own fold, no rig to show first).
    let fold = match row.key {
        TreeKey::Meas(meas) => Some(on_rig(Msg::ToggleGroup(TraceOwner::Meas { meas }))),
        TreeKey::Imported => Some(on_rig(Msg::ToggleGroup(TraceOwner::Imported))),
        TreeKey::RigName(r) => Some(Msg::FoldRig(r)),
        _ => None,
    };
    // A header (a rig's, a group's) sits at its depth; a row under one has its tree line
    // where its header's arrow is.
    let under = !row.key.is_heading() && row.collapsed.is_none();
    let rect = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let depth = f32::from(row.depth);
            if let (Some(folded), Some(fold)) = (row.collapsed, fold) {
                ui.add_space(INDENT * depth);
                if fold_arrow(ui, folded, &row.name, ch).clicked() {
                    click = Some(fold);
                }
            } else if !under {
                // A header with nothing to fold (the rig's monitor, the session's).
                ui.add_space(INDENT * depth + EYE_W);
            } else {
                ui.add_space(INDENT * depth);
                ui.label(
                    RichText::new(if row.last { "└" } else { "├" })
                        .color(ch.dim)
                        .monospace(),
                );
            }
            if let Some(c) = row.chip {
                super::super::rig::cue_chip(ui, c, theme)
                    .on_hover_text(format!("OSC cue {}", ac2_scene::osc::state_word(c)));
            }
            // A curve's dot: filled when shown, a ring when hidden; a click shows or hides it.
            if let Some((color, shown)) = row.dot.map(|(c, shown)| (to_color32(c), shown)) {
                let (r, eye) =
                    ui.allocate_exact_size(egui::vec2(EYE_W, 22.0), egui::Sense::click());
                let what = if shown { "Hide" } else { "Show" };
                let label = format!("{what} {}", row.name);
                eye.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label)
                });
                let centre = egui::pos2(r.center().x, r.min.y + 9.0);
                if shown {
                    ui.painter().circle_filled(centre, 5.5, color);
                } else {
                    ui.painter()
                        .circle_stroke(centre, 4.5, egui::Stroke::new(1.5, color));
                }
                if eye.hovered() {
                    ui.painter()
                        .circle_stroke(centre, 8.0, egui::Stroke::new(1.0, ch.border));
                }
                let tip = format!("{what} this curve");
                if eye.on_hover_text(tip).clicked() {
                    click = Some(on_rig(match row.key {
                        TreeKey::Trace(id) => Msg::ToggleShown(id),
                        TreeKey::Live(id) | TreeKey::Math(id) => Msg::ToggleMeasShown(id),
                        TreeKey::Meas(_)
                        | TreeKey::Imported
                        | TreeKey::Rig
                        | TreeKey::Session
                        | TreeKey::RigName(_) => {
                            return;
                        }
                    }));
                }
            }
            // The longest detail line that fits beside the name, measured as drawn.
            let room = ui.available_width() - 2.0 * ui.spacing().button_padding.x;
            let small = egui::TextStyle::Small.resolve(ui.style());
            let detail = row
                .details
                .iter()
                .find(|d| {
                    ui.painter()
                        .layout_no_wrap((*d).clone(), small.clone(), ch.dim)
                        .size()
                        .x
                        <= room
                })
                .or(row.details.last())
                .cloned()
                .unwrap_or_default();
            // A measurement whose generator is armed or plays: the badge's plate colour as
            // the row's background, its text in the plate's own text colour.
            let plate = row.gen_tone.map(|t| match t {
                ac2_scene::top_bar::Tone::Fault => (ch.fault_fill, ch.on_fault_fill),
                _ => (ch.warn_fill, ch.on_warn_fill),
            });
            let dim = plate.map_or(ch.dim, |(_, on)| on);
            let name_color = match row.dot {
                _ if plate.is_some() => dim,
                _ if row.hidden => ch.dim,
                Some((c, _)) => to_color32(c),
                None => ch.text,
            };
            let mut job = egui::text::LayoutJob::default();
            let body = egui::TextStyle::Body.resolve(ui.style());
            let mut fmt = egui::TextFormat::simple(body, name_color);
            if !under {
                fmt.font_id.size += 0.5;
            }
            job.append(&row.name, 0.0, fmt);
            job.append("\n", 0.0, egui::TextFormat::simple(small.clone(), dim));
            job.append(&detail, 0.0, egui::TextFormat::simple(small, dim));
            job.wrap.max_width = room;
            // Filled: the keys act on it. Outlined: still the selected measurement, while a
            // stored trace selected after it has the keys.
            let b = match row.mark {
                Mark::Active => egui::Button::selectable(true, job),
                Mark::Selected => egui::Button::new(job)
                    .fill(Color32::TRANSPARENT)
                    .stroke(egui::Stroke::new(1.0, ch.focus)),
                Mark::None => egui::Button::selectable(false, job),
            };
            // On a plate the selection is outlined.
            let b = match plate {
                Some((fill, _)) => {
                    let b = b.fill(fill);
                    match row.mark {
                        Mark::None => b,
                        Mark::Active | Mark::Selected => b.stroke(egui::Stroke::new(1.5, ch.focus)),
                    }
                }
                None => b,
            };
            // A heading that stands for no measurement has no row keys to offer.
            let tip = match row.key {
                TreeKey::Trace(_) => format!("{}\n{}", row.describe, tips.select),
                TreeKey::Meas(_) | TreeKey::Live(_) | TreeKey::Math(_) => {
                    format!("{}\n{}", row.describe, tips.meas)
                }
                TreeKey::Imported | TreeKey::Rig | TreeKey::Session | TreeKey::RigName(_) => {
                    row.describe.clone()
                }
            };
            let draggable = !row.key.is_heading();
            let sense = if draggable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::click()
            };
            let r = ui.add(b.wrap_mode(egui::TextWrapMode::Wrap).sense(sense));
            // No tooltip while the row is held: it would cover the drag label.
            let r = if r.is_pointer_button_down_on() {
                r
            } else {
                r.on_hover_text(tip)
            };
            if reveal {
                r.scroll_to_me(None);
            }
            let moved = ui.input(|i| {
                i.pointer
                    .press_origin()
                    .zip(i.pointer.latest_pos())
                    .map_or(0.0, |(a, b)| a.distance(b))
            });
            if draggable && !dragging && r.dragged() && moved >= ROW_DRAG_START {
                click = Some(Msg::RowDrag(DragMsg::Start(DragItem::Row {
                    rig,
                    key: row.key,
                })));
            }
            // The edit button, on the selected row and under the pointer. It is laid over the
            // row's right end, not beside it: a row whose text moved when the pointer came
            // over it would be hard to read and to hit. Only its own square takes the press,
            // so the rest of the row still drags.
            let mut edit = false;
            if row.key.has_edit_button()
                && !dragging
                && (row.mark != Mark::None || r.contains_pointer())
            {
                // Inside what is drawn of the row: the list may be narrower than its rows.
                let right = r.rect.max.x.min(ui.clip_rect().max.x) - 2.0;
                let at = egui::Rect::from_min_size(
                    egui::pos2(right - EDIT_SIZE.x, r.rect.min.y + 2.0),
                    EDIT_SIZE,
                );
                let b = ui.interact(at, r.id.with("edit"), egui::Sense::click());
                let label = format!("Edit {}", row.name);
                b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                // A plate under the pencil: the row's own text may run beneath it.
                ui.painter().rect(
                    at,
                    3.0,
                    if b.hovered() { ch.raised } else { ch.panel },
                    egui::Stroke::new(1.0, ch.border),
                    egui::StrokeKind::Inside,
                );
                pencil(
                    ui.painter(),
                    at.center(),
                    if b.hovered() { ch.text } else { ch.dim },
                );
                edit = b.on_hover_text(&tips.edit).clicked();
            }
            // A measurement's row is clicked to choose what is on screen, often twice in a
            // row: only its button opens the form, and a double click is two clicks. A
            // trace's double click renames it; its second click also reads as a click, so
            // it is checked first, or that click would deselect the trace the first selected.
            if edit {
                click = Some(on_rig(Msg::EditRow(row.key)));
            } else if let TreeKey::Trace(id) = row.key
                && r.double_clicked()
            {
                click = Some(on_rig(Msg::RenameTrace(id)));
            } else if r.clicked() {
                click = Some(match row.key {
                    TreeKey::Meas(id) => on_rig(Msg::SelectMeas(id)),
                    TreeKey::Math(id) => on_rig(Msg::SelectMath(id)),
                    TreeKey::Live(id) => on_rig(Msg::SelectLive(id)),
                    TreeKey::Trace(id) => on_rig(Msg::SelectTrace(id)),
                    TreeKey::Imported => on_rig(Msg::ToggleGroup(TraceOwner::Imported)),
                    TreeKey::Rig => on_rig(Msg::OpenRig),
                    TreeKey::RigName(r) if r != shown => Msg::ShowRig(r),
                    TreeKey::Session | TreeKey::RigName(_) => return,
                });
            }
        })
        .response
        .rect;
    (click, rect)
}

/// A pencil, tip at the lower left. Drawn, not a glyph: the UI font's coverage of the
/// pencil characters is not something the row can rely on.
fn pencil(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let (tip, neck, end) = (
        c + egui::vec2(-4.5, 4.5),
        c + egui::vec2(-2.0, 2.0),
        c + egui::vec2(3.5, -3.5),
    );
    p.line_segment([neck, end], egui::Stroke::new(2.5, color));
    let across = egui::vec2(1.25, 1.25);
    p.add(egui::Shape::convex_polygon(
        vec![tip, neck - across * 0.9, neck + across * 0.9],
        color,
        egui::Stroke::NONE,
    ));
}

fn to_color32(c: ac2_scene::primitives::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c.r * 255.0).round() as u8,
        (c.g * 255.0).round() as u8,
        (c.b * 255.0).round() as u8,
        255,
    )
}
