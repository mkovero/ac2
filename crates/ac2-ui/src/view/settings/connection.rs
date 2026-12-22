//! The Connection page of the Settings view, in three groups: this app, the shown rig's
//! daemon, the rigs paired with it. Every setting is a row that says its value.

use ac2_proto::model::{
    NetSetting, NetSettingView, NetStatusKind, NetworkServer, RefusedKey, ServerInfo,
};
use eframe::egui::{self, AtomExt as _, Color32, RichText};

use super::section;
use crate::app::App;
use crate::settings::{
    ConnLine, ConnectionPage, Settings, app_lines, conn_line_text, daemon_line, start_local_text,
    stop_on_quit_text,
};
use crate::state::{ClockFold, ConnState, Msg, SettingsMsg};
use crate::theme::Chrome;

/// How far a line under a rig's row is set in, points.
const UNDER: f32 = 36.0;

/// `add` with the space it lays out in ending at `right`.
fn within<R>(ui: &mut egui::Ui, right: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let room = (right - ui.cursor().left()).max(0.0);
    ui.scope(|ui| {
        ui.set_max_width(room);
        add(ui)
    })
    .inner
}

/// How a row's text meets the page's width.
enum Fit {
    /// One line, as wide as it is.
    Line(String),
    /// Wrapped to the page: a sentence (why a rig cannot be paired) read whole.
    Wrap(String),
    /// A rig's name then its state on one line: a name too long for the page is elided,
    /// never the state.
    Named { name: String, state: String },
}

/// What the page's rows are drawn with.
struct Rows<'a> {
    p: &'a ConnectionPage,
    lines: Vec<ConnLine>,
    focus: usize,
    /// The page's right edge as laid out, before any row: a row wider than the page (it
    /// scrolls sideways) widens the space every later widget is laid out in, so the rows
    /// that wrap or elide, and the notes, are held to this edge instead.
    right: f32,
    ch: &'a Chrome,
    msg: &'a mut Option<Msg>,
}

impl Rows<'_> {
    /// The row of `line`, if the page lists it.
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        line: &ConnLine,
        text: Fit,
        color: Color32,
        tip: Option<&str>,
    ) {
        self.row_at(ui, line, text, color, tip, 0.0);
    }

    /// [`Self::row`] set in by `inset` points.
    fn row_at(
        &mut self,
        ui: &mut egui::Ui,
        line: &ConnLine,
        text: Fit,
        color: Color32,
        tip: Option<&str>,
        inset: f32,
    ) {
        let Some(i) = self.lines.iter().position(|l| l == line) else {
            return;
        };
        let focused = i == self.focus;
        // The interface is picked from a list: ‹/› step it as ←/→ do.
        let steps = matches!(line, ConnLine::Interface);
        let (ch, right) = (self.ch, self.right);
        ui.horizontal(|ui| {
            ui.add_space(inset);
            let marker = if focused { "▸" } else { " " };
            ui.label(RichText::new(marker).color(ch.focus).monospace());
            if steps && ui.small_button("‹").clicked() {
                *self.msg = Some(Msg::Settings(SettingsMsg::ConnectionStep(i, -1)));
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
            let mut b = within(ui, right, |ui| ui.add(button));
            if let Some(tip) = tip {
                b = b.on_hover_text(tip);
            }
            if focused {
                super::reveal_focused(&b);
            }
            if b.clicked() {
                *self.msg = Some(Msg::Settings(SettingsMsg::Connection(i)));
            }
            if steps && ui.small_button("›").clicked() {
                *self.msg = Some(Msg::Settings(SettingsMsg::ConnectionStep(i, 1)));
            }
        });
    }

    /// A rig's clock line `text` with its details folded under it, closed until asked for.
    fn clock(&mut self, ui: &mut egui::Ui, f: &ClockFold, text: String, inset: f32) {
        let (ch, right) = (self.ch, self.right);
        let line = ui
            .horizontal(|ui| {
                ui.add_space(inset);
                within(ui, right, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(ch.text)).wrap())
                })
            })
            .inner;
        if let Some(tip) = f.tip {
            line.on_hover_text(tip);
        }
        let shown = self.p.is_shown(&f.fold);
        let fold = Fit::Line(ac2_scene::across::details_fold(shown));
        self.row_at(ui, &f.fold, fold, ch.dim, None, (inset - 20.0).max(0.0));
        if shown {
            // Wrapped: a capture stamps' or a rule's line runs past the page's width.
            for d in &f.details {
                ui.horizontal(|ui| {
                    ui.add_space(inset + 20.0);
                    within(ui, right, |ui| {
                        ui.add(egui::Label::new(RichText::new(d).color(ch.text)).wrap())
                    })
                });
            }
        }
    }
}

/// A title over part of a group, with what its rows take.
fn heading(ui: &mut egui::Ui, title: &str, hint: &str, ch: &Chrome) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(ch.text));
        if !hint.is_empty() {
            ui.label(RichText::new(format!("· {hint}")).small().color(ch.dim));
        }
    });
}

pub(super) fn page(app: &App, ui: &mut egui::Ui, s: &Settings, ch: &Chrome, msg: &mut Option<Msg>) {
    let p = &s.connection;
    let mut rows = Rows {
        p,
        lines: p.lines(),
        focus: p.focus_index(),
        right: ui.max_rect().right(),
        ch,
        msg,
    };
    this_app(app, ui, &mut rows);
    daemon(app, ui, &mut rows);
    paired(app, ui, &mut rows);
    let right = rows.right;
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

fn this_app(app: &App, ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    let st = &app.state;
    let ch = rows.ch;
    section(ui, "This app", "", ch);
    for l in app_lines(&st.build_id, st.client_key.as_ref()) {
        ui.label(RichText::new(l).color(ch.text));
    }
    let l = ConnLine::ConnectOther;
    rows.row(ui, &l, Fit::Line(conn_line_text(&l, None)), ch.text, None);
    let d = &st.prefs.daemon;
    for (l, (text, tip)) in [
        (ConnLine::StartLocal, start_local_text(d.start_local)),
        (
            ConnLine::StopOnQuit,
            stop_on_quit_text(d.stop_on_quit, crate::spawn::stop_forced()),
        ),
    ] {
        rows.row(ui, &l, Fit::Line(text), ch.text, tip);
    }
}

fn daemon(app: &App, ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    let st = &app.state;
    let (p, ch) = (rows.p, rows.ch);
    let title = format!("Daemon of {}", st.rig_name(st.active()));
    section(ui, &title, crate::settings::THE_RIG, ch);
    let (target, state, server) = match &st.rig.conn {
        ConnState::Connecting { target } => (target.as_str(), "connecting…", None),
        ConnState::Connected { target, server, .. } => {
            (target.as_str(), "connected", Some(server.as_str()))
        }
        ConnState::Failed { target, error, .. } => (target.as_str(), error.as_str(), None),
    };
    let me = st.my_client_id().map(|c| c.0.clone());
    ui.label(RichText::new(daemon_line(target, state, me.as_deref(), server)).color(ch.text));
    let l = ConnLine::Reconnect;
    rows.row(ui, &l, Fit::Line(conn_line_text(&l, None)), ch.text, None);
    if let Some(f) = st.this_rig_clock() {
        rows.clock(ui, &f, format!("Clock: {}", f.line), 0.0);
    }
    let info = match &p.server {
        None => {
            ui.label(RichText::new("asking the daemon…").color(ch.dim));
            return;
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("cannot ask the daemon: {e}")).color(ch.fault));
            return;
        }
        Some(Ok(info)) => info,
    };
    // An app on the rig's own computer reached it there: its link's line has said where.
    if let Some((text, tip)) = ac2_scene::rig::local_line(info)
        && text.strip_prefix("Local: ") != Some(target)
    {
        let line = ui.label(RichText::new(text).color(ch.text));
        if let Some(tip) = tip {
            line.on_hover_text(tip);
        }
    }
    network(ui, rows, info);
    if let NetworkServer {
        server_key: Some(_),
        refused,
        ..
    } = &info.network
    {
        clients(app, ui, rows, info, refused.as_deref().unwrap_or_default());
    }
}

/// How the daemon serves other computers: the switch, where it binds, how it stands.
fn network(ui: &mut egui::Ui, rows: &mut Rows<'_>, info: &ServerInfo) {
    let (p, ch) = (rows.p, rows.ch);
    let status = &info.network.status;
    let read_only = crate::settings::read_only_row(info);
    match &read_only {
        Some((t, tip)) => {
            ui.label(RichText::new(t).color(ch.text))
                .on_hover_text(*tip);
        }
        None => {
            for l in [ConnLine::Network, ConnLine::Interface, ConnLine::Port] {
                let text = Fit::Line(p.net_line_text(&l));
                rows.row(ui, &l, text, ch.text, p.net_line_tip(&l));
            }
        }
    }
    let tone = match status.kind() {
        // The switch above has said it.
        NetStatusKind::Off if read_only.is_none() => None,
        NetStatusKind::Off => Some(ch.dim),
        NetStatusKind::Listening => Some(ch.text),
        NetStatusKind::Waiting => Some(ch.warn),
        NetStatusKind::Failed => Some(ch.fault),
    };
    if let Some(tone) = tone {
        ui.label(RichText::new(ac2_scene::network::status_line(status)).color(tone));
    }
    if let NetSettingView::Host {
        setting: NetSetting::Off { saved, .. } | NetSetting::On { saved, .. },
    } = &info.network.setting
        && let Some(t) = ac2_scene::network::not_saved_line(saved)
    {
        ui.label(RichText::new(t).color(ch.warn));
    }
    for l in ac2_scene::rig::server_lines(info) {
        ui.label(RichText::new(l).color(ch.text));
    }
}

/// The apps the daemon lets in over the network, and the keys it refused lately while there
/// are any (a network client is not told of them).
fn clients(
    app: &App,
    ui: &mut egui::Ui,
    rows: &mut Rows<'_>,
    info: &ServerInfo,
    refused: &[RefusedKey],
) {
    let (p, ch) = (rows.p, rows.ch);
    let listed = rows.lines.clone();
    heading(ui, "Authorized clients", "", ch);
    for l in &listed {
        if let ConnLine::Authorized(n) = l {
            let pending = p.confirm.as_deref() == Some(n.as_str());
            let tone = if pending { ch.fault } else { ch.text };
            let text = Fit::Line(conn_line_text(l, Some(info)));
            rows.row(ui, l, text, tone, None);
        }
    }
    let l = ConnLine::AddKey;
    rows.row(ui, &l, Fit::Line(conn_line_text(&l, None)), ch.text, None);
    if refused.is_empty() {
        return;
    }
    heading(ui, "Refused keys", "Enter authorizes one", ch);
    let now = crate::scenes::daemon_wall(&app.state, super::super::now().wall);
    let keys = listed
        .iter()
        .filter(|l| matches!(l, ConnLine::Refused(_)))
        .zip(refused);
    for (l, r) in keys {
        let text = ac2_scene::rig::refused_row(r, now, ac2_scene::time::ClockOffset(0));
        rows.row(ui, l, Fit::Line(text), ch.armed, None);
    }
}

fn paired(app: &App, ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    use ac2_scene::pairing as words;
    let st = &app.state;
    let (p, ch, right) = (rows.p, rows.ch, rows.right);
    section(ui, words::SECTION, words::WHOSE, ch);
    let between = st.between_rigs();
    for x in &p.pairing.rows {
        let tone = match (p.pairing.confirm == Some(x.rig), x.mend()) {
            (true, _) => ch.fault,
            (false, true) => ch.warn,
            (false, false) => ch.text,
        };
        let (name, state) = (x.name.clone(), x.state.clone());
        let l = ConnLine::Paired(x.rig);
        rows.row(ui, &l, Fit::Named { name, state }, tone, Some(&x.tip));
        if let Some(shared) = x.shared_clock {
            rows.row_at(
                ui,
                &ConnLine::SharedClock(x.rig),
                Fit::Line(words::shared_clock_row(shared)),
                ch.text,
                Some(words::shared_clock_tip(shared)),
                UNDER - 20.0,
            );
        }
        let fold = ConnLine::BetweenDetails(x.rig);
        if let Some(f) = between.iter().find(|f| f.fold == fold) {
            rows.clock(ui, f, f.line.clone(), UNDER);
        }
        ui.add_space(4.0);
    }
    for f in &between {
        if let ConnLine::BetweenDetails(r) = f.fold
            && p.pairing.row(r).is_none()
        {
            rows.clock(ui, f, format!("{}: {}", f.name, f.line), 20.0);
        }
    }
    let l = ConnLine::PairWith;
    rows.row(ui, &l, Fit::Line(conn_line_text(&l, None)), ch.text, None);
    if let Some(offers) = &p.pairing.offers {
        within(ui, right, |ui| {
            ui.label(RichText::new(words::PICK_HEADING).color(ch.dim))
        });
        for o in offers {
            let tone = if o.refusal.is_some() { ch.dim } else { ch.text };
            let l = ConnLine::PairOffer(o.rig);
            rows.row(ui, &l, Fit::Wrap(format!("  {}", o.text)), tone, None);
        }
    }
    if let Some(d) = st.daemon() {
        let set = st.open_stream().and_then(|o| o.config.link_offset);
        let text = ac2_scene::cross_rig::link_offset_line(set, &d.remote);
        rows.row(
            ui,
            &ConnLine::LinkOffset,
            Fit::Line(format!("{text} (Enter)")),
            ch.text,
            None,
        );
    }
}
