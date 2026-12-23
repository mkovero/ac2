//! The Settings view: the whole window below the top bar (which keeps showing what drives
//! the speakers), the pages in a sidebar, the shown page with whose its settings are, and
//! the page's keys. Every text comes from [`crate::settings`], the hosted dialogs' modules,
//! `ac2_scene::rig` or `ac2_scene::network`.

use eframe::egui::{self, RichText};

use crate::app::App;
use crate::keys::{Chord, CommandId, LabelStyle, STOP_ANYWHERE};
use crate::settings::{DisplayRow, Page, RecordingRow, Settings, display_rows, recording_rows};
use crate::state::{Msg, Overlay, SettingsMsg};
use crate::theme::Chrome;

mod connection;

/// Draws the view from `top` (the top bar's bottom edge) down.
pub(super) fn settings(app: &mut App, ctx: &egui::Context, ch: &Chrome, top: f32) {
    let Overlay::Settings(s) = &app.state.overlay else {
        return;
    };
    let s: Settings = (**s).clone();
    let reveal = std::mem::take(&mut app.state.settings_reveal);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(REVEAL), reveal));
    let screen = ctx.content_rect();
    let rect = egui::Rect::from_min_max(egui::pos2(screen.min.x, top), screen.max);
    let mut msg: Option<Msg> = None;
    egui::Area::new(egui::Id::new("ac2-settings"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(rect, 0.0, ch.panel);
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            let side_w = 220.0;
            let side = egui::Rect::from_min_size(
                rect.min + egui::vec2(12.0, 12.0),
                egui::vec2(side_w, rect.height() - 24.0),
            );
            let body = egui::Rect::from_min_max(
                egui::pos2(side.max.x + 20.0, rect.min.y + 12.0),
                rect.max - egui::vec2(16.0, 12.0),
            );
            ui.painter().line_segment(
                [
                    egui::pos2(side.max.x + 10.0, rect.min.y + 8.0),
                    egui::pos2(side.max.x + 10.0, rect.max.y - 8.0),
                ],
                egui::Stroke::new(1.0, ch.border),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
                sidebar(ui, &s, ch, &mut msg);
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                page(app, ui, &s, ch, body, &mut msg);
            });
        });
    if s.page == Page::Calibration {
        super::cal::cal_dialogs(app, ctx, ch, &s.cal);
    }
    if s.page == Page::Leq
        && let Some(t) = s.leq.as_ref().and_then(|d| d.transfer.as_ref())
    {
        super::band_transfer::dialog(app, ctx, ch, t);
    }
    if let Some(m) = msg {
        app.dispatch(m);
    }
}

/// Where this frame's "bring the focused row into view" lives for the page's rows.
const REVEAL: &str = "ac2-settings-reveal";

/// The focused row of a Settings page comes into view only when a key moved the focus (or
/// the page was just shown): scrolled every frame, it would pull the page back to it over
/// the wheel each time the mirror repaints.
pub(super) fn reveal_focused(r: &egui::Response) {
    if r.ctx
        .data(|d| d.get_temp::<bool>(egui::Id::new(REVEAL)))
        .unwrap_or(false)
    {
        r.scroll_to_me(None);
    }
}

fn sidebar(ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    ui.label(RichText::new("Settings").strong().size(20.0).color(ch.text));
    ui.add_space(10.0);
    for (i, p) in Page::ALL.iter().enumerate() {
        let on = s.page == *p;
        let t = RichText::new(p.title())
            .size(15.0)
            .color(if on { ch.focus } else { ch.text });
        // A page's key stays out of the list (a column of chords read as a second list);
        // hovering the page names it.
        let b = ui.add(egui::Button::selectable(on, t).min_size(egui::vec2(150.0, 26.0)));
        let b = match page_key(i) {
            Some(k) => b.on_hover_text(k.label()),
            None => b,
        };
        if b.clicked() {
            *msg = Some(Msg::Settings(SettingsMsg::Page(*p)));
        }
        ui.add_space(2.0);
    }
    ui.add_space(14.0);
    ui.label(
        RichText::new(pages_hint(crate::keys::label_style()))
            .small()
            .color(ch.dim),
    );
    ui.add_space(8.0);
    if ui.button("Close (Esc)").clicked() {
        *msg = Some(Msg::Settings(SettingsMsg::Close));
    }
}

/// The chord that jumps to page `i` (0-based): Alt with its digit (`state/settings_impl.rs`
/// dispatches the same seven).
fn page_key(i: usize) -> Option<Chord> {
    use egui::Key as K;
    const DIGITS: [K; 7] = [
        K::Num1,
        K::Num2,
        K::Num3,
        K::Num4,
        K::Num5,
        K::Num6,
        K::Num7,
    ];
    DIGITS.get(i).map(|k| Chord::alt(*k))
}

/// The window's fixed keys, written in `style` as the dispatch reads them (the page step is
/// the Command modifier: ⌘ on macOS).
fn pages_hint(style: LabelStyle) -> String {
    let [up, down] =
        [egui::Key::PageUp, egui::Key::PageDown].map(|k| Chord::command(k).label_in(style));
    let [left, right] =
        [egui::Key::ArrowLeft, egui::Key::ArrowRight].map(|k| Chord::alt(k).label_in(style));
    format!(
        "{up} / {down} or {left} / {right}: pages\nEsc closes · {} stops the stimulus",
        STOP_ANYWHERE.label_in(style)
    )
}

fn page(
    app: &App,
    ui: &mut egui::Ui,
    s: &Settings,
    ch: &Chrome,
    body: egui::Rect,
    msg: &mut Option<Msg>,
) {
    // Wide pages (the calibrations' grid) scroll sideways; the header and the keys wrap
    // within the page.
    ui.set_max_width(body.width());
    ui.label(
        RichText::new(s.heading())
            .strong()
            .size(20.0)
            .color(ch.text),
    );
    if let Some(whose) = s.page.whose() {
        ui.label(
            RichText::new(format!("Whose: {whose}"))
                .small()
                .color(ch.dim),
        );
    }
    ui.add_space(8.0);
    // Audio I/O ends in what Enter does, kept in view below the scrolling settings.
    let opens = s.page == Page::AudioIo && s.stream.backends.is_some();
    // The scrolling part takes what the header left, less the footer as it will lay out
    // (the separator, its spacing and the keys line, wrapped): a fixed allowance for either
    // clipped the last line behind the separator while room was left below the keys.
    let keys = s.page.keys();
    let keys_h = ui
        .painter()
        .layout(
            keys.to_owned(),
            egui::TextStyle::Small.resolve(ui.style()),
            ch.dim,
            body.width(),
        )
        .size()
        .y;
    let gap = ui.spacing().item_spacing.y;
    let footer_h = SEPARATOR_H + 2.0 * gap + keys_h + if opens { 46.0 } else { 0.0 };
    egui::ScrollArea::both()
        .id_salt(("ac2-settings-page", s.page.index()))
        .max_height((ui.available_height() - footer_h).max(120.0))
        .auto_shrink([false, false])
        .show(ui, |ui| match s.page {
            Page::AudioIo => io_page(app, ui, s, ch, msg),
            Page::Calibration => super::cal::cal_page(app, ui, &s.cal, ch),
            Page::Leq => match &s.leq {
                Some(d) => {
                    if let Some(m) = super::leq::leq_page(ui, d, ch) {
                        *msg = Some(Msg::Leq(m));
                    }
                }
                None => {
                    let new = app.keymap.reach(CommandId::NewSpl);
                    ui.label(
                        RichText::new(format!(
                            "No SPL meter: make one first ({new}); its Leq windows and limits \
                             are set here."
                        ))
                        .color(ch.dim),
                    );
                }
            },
            Page::Recording => recording_page(app, ui, s, ch),
            Page::Display => display_page(app, ui, s, ch, msg),
            Page::Connection => connection::page(app, ui, s, ch, msg),
            Page::Rig => {
                let st = &app.state;
                let theme = ac2_scene::theme::Theme::by_name(st.theme);
                super::rig::rig_page(ui, s, st.daemon(), &theme, ch, msg);
            }
        });
    if opens {
        let mut m = None;
        super::stream::open_row(app, ui, &s.stream, s.new_session, ch, &mut m);
        if let Some(m) = m {
            *msg = Some(Msg::Stream(m));
        }
    }
    ui.add(egui::Separator::default().spacing(SEPARATOR_H));
    ui.label(RichText::new(keys).small().color(ch.dim));
}

/// Height the footer's separator takes (egui's default separator spacing).
const SEPARATOR_H: f32 = 6.0;

/// A section title with whose its settings are (`whose` empty: the page header's).
pub(super) fn section(ui: &mut egui::Ui, title: &str, whose: &str, ch: &Chrome) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().size(16.0).color(ch.text));
        if !whose.is_empty() {
            ui.label(RichText::new(format!("· {whose}")).small().color(ch.dim));
        }
    });
    ui.add_space(4.0);
}

fn io_page(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    let mut m = None;
    // One focus marker on the page: the max level row's, or a stream row's.
    let focus = (!s.on_ceiling && s.signal.at().is_none()).then_some(s.stream.focus);
    section(ui, "Device", "", ch);
    let add = |ui: &mut egui::Ui, m: &mut Option<crate::state::StreamMsg>| {
        super::remote::add_row(ui, s, focus, ch, m);
    };
    super::stream::device_section(ui, &s.stream, focus, ch, &mut m, &add);
    let remote = |ui: &mut egui::Ui, m: &mut Option<crate::state::StreamMsg>| {
        super::remote::remote_section(app, ui, s, focus, ch, m);
    };
    super::stream::channels_section(app, ui, &s.stream, focus, ch, &mut m, &remote);
    if let Some(m) = m {
        *msg = Some(Msg::Stream(m));
    }
    signal_section(app, ui, s, ch, msg);
    section(ui, "System max level", crate::settings::THE_RIG, ch);
    let g = app.state.daemon().map(|d| d.generator.clone());
    let focused = s.on_ceiling && !s.on_bound;
    ui.horizontal(|ui| {
        let marker = if focused { "▸" } else { " " };
        ui.label(RichText::new(marker).color(ch.focus).monospace());
        let now = g
            .as_ref()
            .map_or_else(|| "not connected".to_owned(), ac2_scene::rig::ceiling_row);
        let shown = if focused && s.ceiling.confirm.is_none() {
            if s.ceiling.text.is_empty() {
                format!("{now}   new level: ▏")
            } else {
                format!("{now}   new level: {}▏ dBFS", s.ceiling.text)
            }
        } else {
            now
        };
        let t = RichText::new(shown)
            .monospace()
            .color(if focused { ch.focus } else { ch.text });
        if ui.add(egui::Button::selectable(focused, t)).clicked() {
            *msg = Some(Msg::Settings(SettingsMsg::Ceiling));
        }
    });
    if let Some(change) = g.as_ref().and_then(ac2_scene::rig::ceiling_change) {
        ui.label(RichText::new(change).small().color(ch.dim));
    }
    ui.label(
        RichText::new(ac2_scene::rig::LOWER_STOPS)
            .small()
            .color(ch.dim),
    );
    if let Some(c) = &s.ceiling.confirm {
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0, ch.armed))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new(ac2_scene::rig::raise_prompt(c.from, c.to)).color(ch.armed));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}▏", c.typed))
                            .monospace()
                            .size(15.0)
                            .color(ch.text),
                    );
                    if ui
                        .button("Raise")
                        .on_hover_text(super::keys_cue(&[egui::Key::Enter]))
                        .clicked()
                    {
                        *msg = Some(Msg::Settings(SettingsMsg::CeilingApply));
                    }
                });
                ui.label(
                    RichText::new("Esc keeps the level as it is")
                        .small()
                        .color(ch.dim),
                );
            });
    }
    if let Some(e) = &s.ceiling.error {
        ui.label(RichText::new(e).color(ch.fault));
    }
    if let (Some(g), Some(d)) = (&g, app.state.daemon()) {
        bound_row(ui, s, g, &d.stream, ch, msg);
    }
    // The max level is the page's last section: focused, it and its prompt stay in view.
    if s.on_ceiling {
        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
    }
}

/// The rig's bound row under the max level, with the confirmation a change asks for.
fn bound_row(
    ui: &mut egui::Ui,
    s: &Settings,
    g: &ac2_proto::model::Generator,
    stream: &ac2_proto::model::Stream,
    ch: &Chrome,
    msg: &mut Option<Msg>,
) {
    let focused = s.on_ceiling && s.on_bound;
    ui.horizontal(|ui| {
        let marker = if focused { "▸" } else { " " };
        ui.label(RichText::new(marker).color(ch.focus).monospace());
        let now = ac2_scene::rig::bound_row(g);
        let shown = if focused && s.bound.confirm.is_none() {
            if s.bound.text.is_empty() {
                format!("{now}   new bound: ▏")
            } else {
                format!("{now}   new bound: {}▏ dBFS", s.bound.text)
            }
        } else {
            now
        };
        let t = RichText::new(shown)
            .monospace()
            .color(if focused { ch.focus } else { ch.text });
        if ui.add(egui::Button::selectable(focused, t)).clicked() {
            *msg = Some(Msg::Settings(SettingsMsg::Bound));
        }
    });
    if let Some(c) = &s.bound.confirm {
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0, ch.armed))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(ac2_scene::rig::bound_prompt(g, stream, c.to)).color(ch.armed),
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}▏ dBFS", c.typed))
                            .monospace()
                            .size(15.0)
                            .color(ch.text),
                    );
                    if ui
                        .button("Apply")
                        .on_hover_text(super::keys_cue(&[egui::Key::Enter]))
                        .clicked()
                    {
                        *msg = Some(Msg::Settings(SettingsMsg::BoundApply));
                    }
                });
                ui.label(
                    RichText::new(format!(
                        "Esc keeps the bound {}",
                        ac2_scene::format::dbfs(g.ceiling_bound.0)
                    ))
                    .small()
                    .color(ch.dim),
                );
            });
    }
    if let Some(e) = &s.bound.error {
        ui.label(RichText::new(e).color(ch.fault));
    }
}

/// The stimulus signal rows of the Audio I/O page: what the generator plays, a sine's
/// frequency (and the one played, while the bin lock moves it), each with its hint line.
fn signal_section(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    use ac2_scene::stimulus as text;
    use text::SignalRow;
    let st = &app.state;
    let stim = &st.rig.stimulus;
    let played = st.sine_played();
    section(ui, text::SIGNAL_SECTION, crate::settings::THIS_APP, ch);
    for text::SignalRowText { row, title, value } in
        text::signal_rows(stim.generator, stim.sine, played)
    {
        let focused = s.signal.focus == Some(row);
        let hint = row.settings_hint();
        ui.horizontal(|ui| {
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            title_cell(ui, title, focused, ch);
            if row == SignalRow::Frequency {
                let shown = if focused {
                    format!("{value}   new frequency: {}▏", s.signal.text)
                } else {
                    value
                };
                // Monospace as the other typed row of the page: the caret is its glyph.
                let t = RichText::new(shown).monospace().color(if focused {
                    ch.focus
                } else {
                    ch.text
                });
                if ui.add(egui::Button::selectable(focused, t)).clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Signal(row, 0)));
                }
            } else {
                if ui.small_button("‹").clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Signal(row, -1)));
                }
                ui.label(RichText::new(value).color(ch.text));
                if ui.small_button("›").clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Signal(row, 1)));
                }
            }
        });
        ui.label(RichText::new(hint).small().color(ch.dim));
        if focused {
            ui.scroll_to_cursor(Some(egui::Align::Center));
        }
    }
    super::settings_stim::stim_rows(app, ui, s, ch, msg);
    if let Some(e) = &s.signal.error {
        ui.label(RichText::new(e).color(ch.fault));
    }
}

/// A line's title in a fixed-width, left-aligned column.
pub(super) fn title_cell(ui: &mut egui::Ui, title: &str, focused: bool, ch: &Chrome) {
    ui.allocate_ui_with_layout(
        egui::vec2(190.0, 20.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(190.0);
            ui.label(
                RichText::new(title)
                    .strong()
                    .color(if focused { ch.focus } else { ch.text }),
            );
        },
    );
}

fn recording_page(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome) {
    let limit = app
        .state
        .prefs
        .record_limit_min
        .unwrap_or((crate::state::RECORD_MAX_S / 60.0) as u32);
    let server = s.connection.server.as_ref().and_then(|r| r.as_ref().ok());
    for (row, value) in recording_rows(limit, server) {
        let focused = s.recording.focus == row;
        let (title, whose) = match row {
            RecordingRow::Limit => ("Record limit", crate::settings::THIS_APP),
            RecordingRow::Folder => ("Folder", crate::settings::THE_RIG),
        };
        ui.horizontal(|ui| {
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            title_cell(ui, title, focused, ch);
            let shown = if focused && row == RecordingRow::Limit && !s.recording.text.is_empty() {
                format!("{}▏ min", s.recording.text)
            } else {
                value
            };
            ui.label(RichText::new(shown).color(ch.text));
            ui.label(RichText::new(format!("· {whose}")).small().color(ch.dim));
        });
    }
    if let Some(e) = &s.recording.error {
        ui.label(RichText::new(e).color(ch.fault));
    }
}

fn display_page(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    let st = &app.state;
    let rows = display_rows(
        st.theme,
        crate::settings::DisplaySwitches {
            key_hints: st.prefs.key_hints,
            warning_toasts: st.prefs.warning_toasts,
            resolution_marker: st.view.unresolved,
            range_band: st.view.range_band,
            sim_hints: st.view.sim_hints,
            bar_ease: st.prefs.bar_ease,
            shared_scale: st.prefs.shared_scale,
            level_follow: st.prefs.level_follow,
            spec_ease: st.prefs.spec_ease,
            quality_3d: st.prefs.quality_3d,
            spike_count: st.prefs.spike_count,
            spike_at: st.spike_at(),
            invert_drag_3d: st.prefs.invert_drag_3d,
            auto_tier: st.auto_tier,
            plate_background: st.prefs.plate_background,
        },
        st.prefs.spl_hold_ms,
        st.ember_cooling(),
        crate::settings::PaneViews {
            spectrum: st.kind_modes(crate::state::PaneKind::Spectrum).spectrum,
            sweep: st.kind_modes(crate::state::PaneKind::Distortion).sweep,
            leq: st.kind_modes(crate::state::PaneKind::Spl).leq,
            distortion_unit: st
                .kind_modes(crate::state::PaneKind::Distortion)
                .distortion_unit,
            coherence: st.coherence_placement(),
        },
        st.view.jump_prominence_db,
        st.prefs.advice,
    );
    for (row, value) in rows {
        let focused = s.display == row;
        ui.horizontal(|ui| {
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            title_cell(ui, row.title(), focused, ch);
            if row == DisplayRow::LevelAxes {
                ui.label(RichText::new(value).color(ch.text));
                if ui.small_button("Reset").clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Display(row, 0)));
                }
            } else {
                if ui.small_button("‹").clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Display(row, -1)));
                }
                ui.label(RichText::new(value).color(ch.text));
                if ui.small_button("›").clicked() {
                    *msg = Some(Msg::Settings(SettingsMsg::Display(row, 1)));
                }
            }
            ui.label(
                RichText::new(format!("· {}", crate::settings::THIS_APP))
                    .small()
                    .color(ch.dim),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page keys read as the dispatch takes them: the Command modifier, ⌘ on macOS.
    #[test]
    fn settings_key_hints_use_the_label_style() {
        let pc = pages_hint(LabelStyle::Pc);
        assert!(
            pc.starts_with("Ctrl+PageUp / Ctrl+PageDown or Alt+← / Alt+→: pages"),
            "{pc}"
        );
        assert!(pc.contains("Shift+Esc stops"), "{pc}");
        let mac = pages_hint(LabelStyle::Mac);
        assert!(
            mac.starts_with("⌘PageUp / ⌘PageDown or ⌥← / ⌥→: pages"),
            "{mac}"
        );
        assert!(mac.contains("⇧Esc stops"), "{mac}");
        assert_eq!(
            page_key(0).expect("a page key").label_in(LabelStyle::Pc),
            "Alt+1"
        );
        assert_eq!(
            page_key(3).expect("a page key").label_in(LabelStyle::Mac),
            "⌥4"
        );
        assert_eq!(
            page_key(6)
                .expect("the Rig page's key")
                .label_in(LabelStyle::Pc),
            "Alt+7"
        );
    }
}
