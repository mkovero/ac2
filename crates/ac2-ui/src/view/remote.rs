//! Remote inputs on the Audio I/O page (each under its rig's heading, with that rig's row
//! text, a meter and its state in words) and the add dialog. Every word comes from
//! `ac2-scene`.

use eframe::egui::{self, RichText};

use ac2_scene::remote_inputs as words;

use crate::app::App;
use crate::remote_inputs::PickLine;
use crate::settings::Settings;
use crate::state::StreamMsg;
use crate::stream_dialog::{Row, StreamDialog};
use crate::theme::Chrome;

/// The remote inputs in the stream, under their heading, nothing without one; then the list
/// to add one from while it is open: where the input it adds will be, below this rig's.
pub(super) fn remote_section(
    app: &App,
    ui: &mut egui::Ui,
    s: &Settings,
    focus: Option<Row>,
    ch: &Chrome,
    msg: &mut Option<StreamMsg>,
) {
    let d: &StreamDialog = &s.stream;
    if !d.remote.is_empty() {
        remote_rows(app, ui, s, focus, ch, msg);
    }
    if let Some(p) = &s.remote.pick {
        pick_window(app, ui, p, ch, msg);
    }
}

fn remote_rows(
    app: &App,
    ui: &mut egui::Ui,
    s: &Settings,
    focus: Option<Row>,
    ch: &Chrome,
    msg: &mut Option<StreamMsg>,
) {
    let d: &StreamDialog = &s.stream;
    super::settings::section(ui, words::SECTION, "set on each input's own rig", ch);
    let rows = app.state.remote_rows();
    let mut heading: Option<&str> = None;
    for (i, r) in d.remote.iter().enumerate() {
        let Some(row) = rows.iter().find(|x| x.slot == r.slot) else {
            continue;
        };
        if heading != Some(row.rig.as_str()) {
            heading = Some(row.rig.as_str());
            ui.label(RichText::new(&row.rig).strong().color(ch.text));
        }
        let focused = focus == Some(Row::Remote(i));
        let pending = s.remote.confirm == Some(r.slot);
        ui.horizontal(|ui| {
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            let t = RichText::new(&row.text).color(if focused { ch.focus } else { ch.text });
            if ui.add(egui::Button::selectable(focused, t)).clicked() {
                *msg = Some(StreamMsg::Focus(Row::Remote(i)));
            }
            super::stream::meter(ui, &row.reading, ch);
            let remove = RichText::new("Remove").color(if pending { ch.fault } else { ch.dim });
            if ui
                .add(egui::Button::new(remove).small())
                .on_hover_text("Delete (twice)")
                .clicked()
            {
                *msg = Some(StreamMsg::RemoveRemote(r.slot));
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            let tone = match row.tone {
                ac2_scene::between_rigs::InputTone::Plain => ch.dim,
                ac2_scene::between_rigs::InputTone::Warn => ch.warn,
                ac2_scene::between_rigs::InputTone::Fault => ch.fault,
            };
            ui.label(RichText::new(&row.state).small().color(tone));
        });
    }
}

/// The row that adds another rig's input. Above the channels, so the length of their list
/// never moves it.
pub(super) fn add_row(
    ui: &mut egui::Ui,
    s: &Settings,
    focus: Option<Row>,
    ch: &Chrome,
    msg: &mut Option<StreamMsg>,
) {
    let focused = focus == Some(Row::AddRemote);
    ui.horizontal(|ui| {
        let marker = if focused { "▸" } else { " " };
        ui.label(RichText::new(marker).color(ch.focus).monospace());
        let t = RichText::new(format!("{}  Enter", words::ADD)).color(if focused {
            ch.focus
        } else {
            ch.text
        });
        let r = ui.add(egui::Button::selectable(focused, t));
        if r.clicked() {
            *msg = Some(StreamMsg::AddRemote);
        }
        // While its list is open that is what the keys move in.
        if focused && s.remote.pick.is_none() {
            super::settings::reveal_focused(&r);
        }
    });
}

fn pick_window(
    app: &App,
    ui: &mut egui::Ui,
    p: &crate::remote_inputs::RemotePick,
    ch: &Chrome,
    msg: &mut Option<StreamMsg>,
) {
    let lines = app.state.remote_pick_lines();
    let n = lines.iter().filter(|l| l.pick().is_some()).count();
    let focus = p.focus.min(n.saturating_sub(1));
    let shown = egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, ch.focus))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.label(RichText::new(words::ADD).strong().color(ch.text));
            let mut k = 0;
            for l in &lines {
                match l {
                    PickLine::Text { text, problem } => {
                        ui.label(RichText::new(text).color(if *problem {
                            ch.fault
                        } else {
                            ch.dim
                        }));
                    }
                    PickLine::Input { text, added, .. } => {
                        let pick = l.pick();
                        let focused = pick.is_some() && k == focus;
                        ui.horizontal(|ui| {
                            let marker = if focused { "▸" } else { " " };
                            ui.label(RichText::new(marker).color(ch.focus).monospace());
                            let color = match (focused, added) {
                                (true, _) => ch.focus,
                                (false, true) => ch.dim,
                                (false, false) => ch.text,
                            };
                            let t = RichText::new(text).color(color);
                            let r = ui.add(egui::Button::selectable(focused, t));
                            if focused {
                                super::settings::reveal_focused(&r);
                            }
                            if r.clicked()
                                && let Some((rig, c)) = pick
                            {
                                *msg = Some(StreamMsg::PickRemote(rig, c));
                            }
                        });
                        if pick.is_some() {
                            k += 1;
                        }
                    }
                }
            }
            if let Some(e) = &p.error {
                ui.label(RichText::new(e).color(ch.fault));
            }
            ui.label(
                RichText::new("↑↓ move · Enter takes the input · Esc closes")
                    .small()
                    .color(ch.dim),
            );
        });
    // The row that opens it is above the channels: a long list of those hides it.
    super::settings::reveal_focused(&shown.response);
}
