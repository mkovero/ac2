//! The band transfer step over the Leq settings: what to do next, whether the attenuation is
//! measured or typed, the place's name, then the three spans with their times, coverage and
//! table of band averages, or the bands to type. Every text comes from
//! `ac2_scene::band_transfer` and `ac2_scene::band_leq`.

use eframe::egui::{self, RichText};

use ac2_proto::model::{BAND_COUNT, BAND_NOMINAL_HZ};
use ac2_scene::band_leq::band_label;
use ac2_scene::band_transfer::{self as bt, SpanRole, SpanState, TransferRow};

use crate::app::App;
use crate::leq_dialog::{BANDS_DOWN, StepMsg, StepRow, TransferStep};
use crate::state::{LeqMsg, Msg};
use crate::theme::Chrome;

use super::leq::typed_cell;
use super::overlays::card;

/// Width of the row titles, and of what stands under a row's values: past the mark too.
const TITLE: f32 = 130.0;
const INDENT: f32 = 150.0;

pub(super) fn dialog(
    app: &App,
    ctx: &egui::Context,
    ch: &Chrome,
    t: &TransferStep,
    msg: &mut Option<Msg>,
) {
    let mut step = None;
    egui::Area::new(egui::Id::new("ac2-band-transfer"))
        .order(egui::Order::Tooltip)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 60.0))
        .show(ctx, |ui| {
            card(ch).show(ui, |ui| {
                ui.set_width(760.0);
                ui.label(
                    RichText::new(format!("Band transfer — {}", t.meter))
                        .strong()
                        .size(16.0),
                );
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(t.next_step()).color(ch.text)).wrap());
                ui.add_space(6.0);
                method_row(ui, t, ch, &mut step);
                place_row(ui, t, ch, &mut step);
                ui.add_space(2.0);
                if t.estimated {
                    bands(ui, t, ch, &mut step);
                } else {
                    for r in SpanRole::ALL {
                        span_row(app, ui, t, r, ch, &mut step);
                    }
                    let rows = t.table();
                    if !rows.is_empty() {
                        ui.add_space(4.0);
                        table(ui, &rows, t.place_name(), ch);
                    }
                }
                if let Some(r) = t.result() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(r).strong().color(ch.text)).wrap());
                }
                for (text, color) in [
                    (t.storing.then_some("storing the band transfer…"), ch.dim),
                    (t.error.as_deref(), ch.fault),
                ] {
                    if let Some(text) = text {
                        ui.label(RichText::new(text).color(color));
                    }
                }
                ui.add_space(4.0);
                ui.label(RichText::new(bt::keys(t.estimated)).small().color(ch.dim));
            });
        });
    if let Some(m) = step {
        *msg = Some(Msg::Leq(LeqMsg::Step(m)));
    }
}

/// `w` wide, its content from the `side`.
fn sized(ui: &mut egui::Ui, w: f32, side: egui::Align, add: impl FnOnce(&mut egui::Ui)) {
    let layout = match side {
        egui::Align::Max => egui::Layout::right_to_left(egui::Align::Center),
        _ => egui::Layout::left_to_right(egui::Align::Center),
    };
    ui.allocate_ui_with_layout(egui::vec2(w, 20.0), layout, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        add(ui);
    });
}

/// A row's mark and title; a click puts the focus on it.
fn head(
    ui: &mut egui::Ui,
    title: &str,
    row: StepRow,
    t: &TransferStep,
    ch: &Chrome,
    step: &mut Option<StepMsg>,
) {
    let focused = t.at == row;
    let mark = RichText::new(if focused { "▸" } else { " " });
    ui.label(mark.color(ch.focus).monospace());
    sized(ui, TITLE, egui::Align::Min, |ui| {
        let title = RichText::new(title).color(if focused { ch.focus } else { ch.text });
        let r = ui.add(
            egui::Label::new(title)
                .truncate()
                .sense(egui::Sense::click()),
        );
        if r.clicked() {
            *step = Some(StepMsg::Focus(row));
        }
    });
}

fn method_row(ui: &mut egui::Ui, t: &TransferStep, ch: &Chrome, step: &mut Option<StepMsg>) {
    ui.horizontal(|ui| {
        head(ui, "Attenuation", StepRow::Method, t, ch, step);
        if ui.small_button("‹").clicked() {
            *step = Some(StepMsg::Method(-1));
        }
        let text = RichText::new(bt::method_text(t.estimated)).color(ch.text);
        let value = egui::Button::selectable(t.at == StepRow::Method, text);
        if ui.add_sized([170.0, 20.0], value).clicked() {
            *step = Some(StepMsg::Focus(StepRow::Method));
        }
        if ui.small_button("›").clicked() {
            *step = Some(StepMsg::Method(1));
        }
    });
}

fn place_row(ui: &mut egui::Ui, t: &TransferStep, ch: &Chrome, step: &mut Option<StepMsg>) {
    ui.horizontal(|ui| {
        head(ui, "Limits are for", StepRow::Place, t, ch, step);
        let shown = if t.at == StepRow::Place {
            format!("{}▏", t.place)
        } else {
            t.place_name().to_owned()
        };
        let name = RichText::new(shown).monospace().color(ch.text);
        if ui
            .add(egui::Label::new(name).sense(egui::Sense::click()))
            .clicked()
        {
            *step = Some(StepMsg::Focus(StepRow::Place));
        }
        ui.label(
            RichText::new("the place's name: ↑ here and type")
                .small()
                .color(ch.dim),
        );
    });
}

/// A span: its meter and times, what is measured over it, how much of it is logged.
fn span_row(
    app: &App,
    ui: &mut egui::Ui,
    t: &TransferStep,
    r: SpanRole,
    ch: &Chrome,
    step: &mut Option<StepMsg>,
) {
    let st = &app.state;
    let place = t.place_name();
    let s = t.span(r);
    let now = st.meter_now(s.meas).unwrap_or(match s.state {
        SpanState::Marking { from } | SpanState::Marked { from, .. } => from,
        SpanState::Unmarked => ac2_proto::units::WallNs(0),
    });
    let at = match s.state {
        SpanState::Marking { from } | SpanState::Marked { from, .. } => from,
        SpanState::Unmarked => now,
    };
    let offset = st.local_zone.offset_s(at);
    ui.horizontal(|ui| {
        head(ui, &r.title(place), StepRow::Span(r), t, ch, step);
        ui.label(RichText::new(&s.meter).color(ch.text));
        ui.label(
            RichText::new(bt::span_time_text(s.state, now, offset))
                .monospace()
                .color(ch.text),
        );
    });
    let note = |ui: &mut egui::Ui, text: String, color| {
        ui.horizontal(|ui| {
            ui.add_space(INDENT);
            ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
        });
    };
    note(ui, r.what(place), ch.dim);
    if let (SpanState::Marked { from, until }, Some(a)) = (s.state, &s.average) {
        note(ui, bt::coverage_text(a, from, until), ch.dim);
    }
    if let Some(e) = &s.error {
        note(ui, e.clone(), ch.fault);
    }
    ui.add_space(2.0);
}

/// The averages of the spans side by side and the attenuations from them, a row per band:
/// numbers from the right, so their points stand under each other.
fn table(ui: &mut egui::Ui, rows: &[TransferRow], place: &str, ch: &Chrome) {
    const WIDTHS: [f32; 6] = [70.0, 80.0, 130.0, 90.0, 100.0, 210.0];
    let line = |ui: &mut egui::Ui, cells: [RichText; 6]| {
        ui.horizontal(|ui| {
            for (i, (text, w)) in cells.into_iter().zip(WIDTHS).enumerate() {
                let side = if i == 5 {
                    egui::Align::Min
                } else {
                    egui::Align::Max
                };
                sized(ui, w, side, |ui| {
                    ui.add(egui::Label::new(text).truncate());
                });
            }
        });
    };
    ui.label(RichText::new(bt::TABLE_NOTE).small().color(ch.dim));
    line(
        ui,
        bt::table_head(place).map(|h| RichText::new(h).small().color(ch.dim)),
    );
    // What the window leaves under the spans and over the result and the keys.
    let room = (ui.ctx().content_rect().bottom() - ui.cursor().top() - 110.0).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("ac2-band-transfer-table")
        .max_height(room)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for r in rows {
                let [a, b, c] = &r.levels;
                let number = |t: &str| RichText::new(t).monospace().color(ch.text);
                line(
                    ui,
                    [
                        RichText::new(&r.band).color(ch.text),
                        number(a),
                        number(b),
                        number(c),
                        number(&r.attenuation).strong(),
                        RichText::new(&r.status).small().color(ch.dim),
                    ],
                );
            }
        });
}

/// The typed attenuation of every band, down the columns low to high.
fn bands(ui: &mut egui::Ui, t: &TransferStep, ch: &Chrome, step: &mut Option<StepMsg>) {
    ui.label(
        RichText::new("Attenuation per band (dB)")
            .small()
            .color(ch.dim),
    );
    for down in 0..BANDS_DOWN {
        ui.horizontal(|ui| {
            for b in (down..BAND_COUNT).step_by(BANDS_DOWN) {
                let row = StepRow::Band(b);
                let focused = t.at == row;
                sized(ui, 80.0, egui::Align::Max, |ui| {
                    let name = format!("{} Hz", band_label(BAND_NOMINAL_HZ[b]));
                    ui.label(RichText::new(name).color(if focused { ch.focus } else { ch.text }));
                });
                let r = typed_cell(ui, 80.0, &t.typed[b], t.selected, "—", focused, ch);
                if r.clicked() {
                    *step = Some(StepMsg::Focus(row));
                }
            }
        });
    }
}
