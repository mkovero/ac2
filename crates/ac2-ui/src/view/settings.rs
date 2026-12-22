//! The Settings view: the whole window below the top bar (which keeps showing what drives
//! the speakers), the pages in a sidebar, the shown page with whose its settings are, and
//! the page's keys. Every text comes from [`crate::settings`], the hosted dialogs' modules,
//! `ac2_scene::rig` or `ac2_scene::network`.

use ac2_proto::model::NetStatusKind;
use eframe::egui::{self, AtomExt as _, RichText};

use crate::app::App;
use crate::keys::{Chord, CommandId, LabelStyle, STOP_ANYWHERE};
use crate::settings::{
    ConnLine, DisplayRow, Page, RecordingRow, Settings, conn_line_text, display_rows, link_lines,
    recording_rows, start_local_text, stop_on_quit_text,
};
use crate::state::{ConnState, Msg, Overlay, SettingsMsg};
use crate::theme::Chrome;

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
    ui.label(
        RichText::new(format!("Whose: {}", s.page.whose()))
            .small()
            .color(ch.dim),
    );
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
            Page::Connection => connection_page(app, ui, s, ch, msg),
            Page::Rig => {
                let st = &app.state;
                let theme = ac2_scene::theme::Theme::by_name(st.theme);
                super::rig::rig_page(ui, s, st.daemon(), &theme, ch, msg);
            }
        });
    if opens {
        let mut m = None;
        super::stream::open_row(ui, &s.stream, s.new_session, ch, &mut m);
        if let Some(m) = m {
            *msg = Some(Msg::Stream(m));
        }
    }
    ui.add(egui::Separator::default().spacing(SEPARATOR_H));
    ui.label(RichText::new(keys).small().color(ch.dim));
}

/// Height the footer's separator takes (egui's default separator spacing).
const SEPARATOR_H: f32 = 6.0;

/// `add` with the space it lays out in ending at `right`.
fn within<R>(ui: &mut egui::Ui, right: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let room = (right - ui.cursor().left()).max(0.0);
    ui.scope(|ui| {
        ui.set_max_width(room);
        add(ui)
    })
    .inner
}

/// How a Connection page row's text meets the page's width.
enum Fit {
    /// One line, as wide as it is.
    Line(String),
    /// Wrapped to the page: a sentence (why a rig cannot be paired) read whole.
    Wrap(String),
    /// A rig's name then its state on one line: a name too long for the page is elided,
    /// never the state.
    Named { name: String, state: String },
}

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
    super::stream::device_section(ui, &s.stream, focus, ch, &mut m);
    let remote = |ui: &mut egui::Ui, m: &mut Option<crate::state::StreamMsg>| {
        super::remote::remote_section(app, ui, s, focus, ch, m);
    };
    let add = |ui: &mut egui::Ui, m: &mut Option<crate::state::StreamMsg>| {
        super::remote::add_row(app, ui, s, focus, ch, m);
    };
    super::stream::channels_section(app, ui, &s.stream, focus, ch, &mut m, &add, &remote);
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

fn connection_page(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    let st = &app.state;
    let (target, state, server) = match &st.rig.conn {
        ConnState::Connecting { target } => (target.as_str(), "connecting…", None),
        ConnState::Connected { target, server, .. } => {
            (target.as_str(), "connected", Some(server.as_str()))
        }
        ConnState::Failed { target, error, .. } => (target.as_str(), error.as_str(), None),
    };
    let me = st.my_client_id().map(|c| c.0.clone());
    section(ui, "This app", crate::settings::THIS_APP, ch);
    let rig = st.rig_name(st.active());
    for l in link_lines(
        &st.build_id,
        &rig,
        target,
        state,
        server,
        me.as_deref(),
        st.client_key.as_ref(),
    ) {
        ui.label(RichText::new(l).color(ch.text));
    }
    // The page's right edge as laid out, before any row: a row wider than the page (it
    // scrolls sideways) widens the space every later widget is laid out in, so the rows that
    // wrap or elide, and the notes below, are held to this edge instead.
    let right = ui.max_rect().right();
    let p = &s.connection;
    let info = p.server.as_ref().and_then(|r| r.as_ref().ok());
    let lines = p.lines();
    let focus = p.focus_index();
    let mut row = |ui: &mut egui::Ui, i: usize, text: Fit, color| {
        let focused = i == focus;
        // The interface is picked from a list: ‹/› step it as ←/→ do.
        let steps = matches!(lines.get(i), Some(ConnLine::Interface));
        ui.horizontal(|ui| {
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            if steps && ui.small_button("‹").clicked() {
                *msg = Some(Msg::Settings(SettingsMsg::ConnectionStep(i, -1)));
            }
            let tone = if focused { ch.focus } else { color };
            let t = |s: String| RichText::new(s).color(tone);
            let button = match text {
                Fit::Line(s) => egui::Button::selectable(focused, t(s)),
                Fit::Wrap(s) => {
                    egui::Button::selectable(focused, t(s)).wrap_mode(egui::TextWrapMode::Wrap)
                }
                Fit::Named { name, state } => egui::Button::selectable(
                    focused,
                    (t(name).atom_shrink(true), t(format!("· {state}"))),
                )
                .wrap_mode(egui::TextWrapMode::Truncate),
            };
            let b = within(ui, right, |ui| ui.add(button));
            // A network row says its state; what that means for the rig is its tip. A paired
            // rig's row says how its two directions stand; each half in words is its tip.
            let tip = match lines.get(i) {
                Some(ConnLine::Paired(r)) => p.pairing.row(*r).map(|x| x.tip.clone()),
                Some(l) => p.net_line_tip(l).map(str::to_owned),
                None => None,
            };
            let b = match tip {
                Some(tip) => b.on_hover_text(tip),
                None => b,
            };
            if b.clicked() {
                *msg = Some(Msg::Settings(SettingsMsg::Connection(i)));
            }
            if steps && ui.small_button("›").clicked() {
                *msg = Some(Msg::Settings(SettingsMsg::ConnectionStep(i, 1)));
            }
        });
    };
    ui.add_space(4.0);
    for (i, l) in lines.iter().enumerate() {
        match l {
            ConnLine::Reconnect | ConnLine::ConnectOther => {
                row(ui, i, Fit::Line(conn_line_text(l, info)), ch.text);
            }
            ConnLine::StartLocal => {
                row(
                    ui,
                    i,
                    Fit::Line(start_local_text(st.prefs.daemon.start_local)),
                    ch.text,
                );
            }
            ConnLine::StopOnQuit => row(
                ui,
                i,
                Fit::Line(stop_on_quit_text(
                    st.prefs.daemon.stop_on_quit,
                    crate::spawn::stop_forced(),
                )),
                ch.text,
            ),
            _ => {}
        }
    }
    section(ui, "Server", crate::settings::THE_RIG, ch);
    match &p.server {
        None => {
            ui.label(RichText::new("asking the daemon…").color(ch.dim));
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("cannot ask the daemon: {e}")).color(ch.fault));
        }
        Some(Ok(info)) => {
            for l in ac2_scene::rig::local_lines(info) {
                ui.label(RichText::new(l).color(ch.text));
            }
            match crate::settings::read_only_row(info) {
                Some((t, tip)) => {
                    ui.label(RichText::new(t).color(ch.text)).on_hover_text(tip);
                }
                None => {
                    for (i, l) in lines.iter().enumerate() {
                        if matches!(l, ConnLine::Network | ConnLine::Interface | ConnLine::Port) {
                            row(ui, i, Fit::Line(p.net_line_text(l)), ch.text);
                        }
                    }
                }
            }
            let status = &info.network.status;
            let tone = match status.kind() {
                NetStatusKind::Off => ch.dim,
                NetStatusKind::Listening => ch.text,
                NetStatusKind::Waiting => ch.warn,
                NetStatusKind::Failed => ch.fault,
            };
            ui.label(RichText::new(ac2_scene::network::status_line(status)).color(tone));
            if let ac2_proto::model::NetSettingView::Host {
                setting:
                    ac2_proto::model::NetSetting::Off { saved, .. }
                    | ac2_proto::model::NetSetting::On { saved, .. },
            } = &info.network.setting
                && let Some(t) = ac2_scene::network::not_saved_line(saved)
            {
                ui.label(RichText::new(t).color(ch.warn));
            }
            for l in ac2_scene::rig::server_lines(info) {
                ui.label(RichText::new(l).color(ch.text));
            }
            if let ac2_proto::model::NetworkServer {
                server_key: Some(_),
                refused,
                authorized,
                ..
            } = &info.network
            {
                // A network client is not told who else was refused (`None`): not told is
                // not "none refused", so the list is left out rather than shown empty.
                let told = refused.is_some();
                let refused = refused.as_deref().unwrap_or_default();
                let is_rig = |n: &str| {
                    authorized
                        .iter()
                        .any(|a| a.name == n && a.role.rig_id().is_some())
                };
                for (title, rigs) in [
                    ("Authorized clients", false),
                    (ac2_scene::remote_inputs::ADMITTED, true),
                ] {
                    let mine: Vec<(usize, &ConnLine)> = lines
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| matches!(l, ConnLine::Authorized(n) if is_rig(n) == rigs))
                        .collect();
                    if rigs && mine.is_empty() {
                        continue;
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).strong().color(ch.text));
                    for (i, l) in mine {
                        let pending = matches!(l, ConnLine::Authorized(n)
                            if p.confirm.as_deref() == Some(n.as_str()));
                        row(
                            ui,
                            i,
                            Fit::Line(conn_line_text(l, Some(info))),
                            if pending { ch.fault } else { ch.text },
                        );
                    }
                }
                if told {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Refused keys").strong().color(ch.text));
                }
                if told && refused.is_empty() {
                    ui.label(RichText::new("none since the daemon started").color(ch.dim));
                }
                let now = crate::scenes::daemon_wall(st, super::now().wall);
                let mut k = 0;
                for (i, l) in lines.iter().enumerate() {
                    if let ConnLine::Refused(..) = l {
                        if let Some(r) = refused.get(k) {
                            row(
                                ui,
                                i,
                                Fit::Line(ac2_scene::rig::refused_row(
                                    r,
                                    now,
                                    ac2_scene::time::ClockOffset(0),
                                )),
                                ch.armed,
                            );
                        }
                        k += 1;
                    }
                }
                for (i, l) in lines.iter().enumerate() {
                    if let ConnLine::AddKey = l {
                        row(ui, i, Fit::Line(conn_line_text(l, Some(info))), ch.text);
                    }
                }
            }
        }
    }
    section(
        ui,
        ac2_scene::pairing::SECTION,
        ac2_scene::pairing::WHOSE,
        ch,
    );
    for (i, l) in lines.iter().enumerate() {
        match l {
            ConnLine::Paired(r) => {
                if let Some(x) = p.pairing.row(*r) {
                    let pending = p.pairing.confirm == Some(*r);
                    let tone = match (pending, x.mend()) {
                        (true, _) => ch.fault,
                        (false, true) => ch.warn,
                        (false, false) => ch.text,
                    };
                    let (name, state) = (x.name.clone(), x.state.clone());
                    row(ui, i, Fit::Named { name, state }, tone);
                }
            }
            ConnLine::PairWith => {
                row(ui, i, Fit::Line(conn_line_text(l, info)), ch.text);
                if p.pairing.offers.is_some() {
                    within(ui, right, |ui| {
                        ui.label(RichText::new(ac2_scene::pairing::PICK_HEADING).color(ch.dim))
                    });
                }
            }
            ConnLine::PairOffer(r) => {
                if let Some(o) = p.pairing.offer(*r) {
                    let tone = if o.refusal.is_some() { ch.dim } else { ch.text };
                    row(ui, i, Fit::Wrap(format!("  {}", o.text)), tone);
                }
            }
            _ => {}
        }
    }
    // Each rig one line, the facts behind it folded under it, closed until asked for.
    for (title, folds) in [
        ("Clocks", st.this_rig_clocks()),
        (ac2_scene::remote_inputs::BETWEEN_RIGS, st.between_rigs()),
    ] {
        if folds.is_empty() {
            continue;
        }
        section(ui, title, "", ch);
        for f in folds {
            let line = within(ui, right, |ui| {
                ui.add(egui::Label::new(RichText::new(&f.line).color(ch.text)).wrap())
            });
            if let Some(tip) = f.tip {
                line.on_hover_text(tip);
            }
            let shown = p.is_shown(&f.fold);
            if let Some(i) = lines.iter().position(|l| *l == f.fold) {
                row(
                    ui,
                    i,
                    Fit::Line(format!("  {}", ac2_scene::across::details_fold(shown))),
                    ch.dim,
                );
            }
            if shown {
                // Wrapped: a capture stamps' or a rule's line runs past the page's width.
                for d in &f.details {
                    within(ui, right, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.add(egui::Label::new(RichText::new(d).color(ch.text)).wrap())
                        })
                    });
                }
            }
            ui.add_space(4.0);
        }
    }
    for (i, l) in lines.iter().enumerate() {
        if let ConnLine::LinkOffset = l
            && let Some(d) = st.daemon()
        {
            let set = st.open_stream().and_then(|o| o.config.link_offset);
            row(
                ui,
                i,
                Fit::Line(format!(
                    "{} (Enter)",
                    ac2_scene::cross_rig::link_offset_line(set, &d.remote)
                )),
                ch.text,
            );
        }
    }
    if let (Some(label), Some((_, text))) = (p.edit_label(), &p.edit) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).color(ch.text));
            ui.label(
                RichText::new(format!("{text}▏"))
                    .monospace()
                    .color(ch.focus),
            );
        });
    }
    for (text, color) in [
        (p.notice.as_deref(), ch.armed),
        (p.error.as_deref(), ch.fault),
    ] {
        if let Some(t) = text {
            within(ui, right, |ui| ui.label(RichText::new(t).color(color)));
        }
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
