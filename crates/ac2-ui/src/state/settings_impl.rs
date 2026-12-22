//! The reducer's side of the Settings view ([`crate::settings`]): opening it at a page, its
//! keys, typed text and mouse, and the requests its pages make.

use ac2_proto::Command;
use ac2_proto::model::OutputSetup;
use ac2_proto::{GenCeilingArgs, GenCeilingBoundArgs};
use eframe::egui::Key;

use super::{AppState, Overlay, PaneKind, StimPhase, typed_char};
use crate::cal_view::CalView;
use crate::conn::Request;
use crate::keys::{Chord, CommandId, Keymap, Scope};
use crate::leq_dialog::{Focus, LeqDialog};
use crate::settings::{
    DisplayRow, Page, RecordingRow, RigPage, RigRow, SERVER_INFO_EVERY_S, Settings,
};
use crate::stream_dialog::{Edit, RoleKey, Row, StreamDialog};
use ac2_scene::stimulus::SignalRow;

/// What the mouse does on the Settings view (the hosted pages keep their own messages).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsMsg {
    /// A page in the sidebar.
    Page(Page),
    /// The close button: as Esc.
    Close,
    /// The system max level row.
    Ceiling,
    /// Apply what is typed on the max level row (or its confirmation).
    CeilingApply,
    /// The rig's bound row.
    Bound,
    /// Apply what is typed on the bound row (or its confirmation).
    BoundApply,
    /// A stimulus signal row of the Audio I/O page: focused, and ‹/› on a choice row.
    Signal(SignalRow, i32),
    /// A row of this app's stimulus settings: focused, and ‹/› on a choice row.
    Stim(ac2_scene::stim_rows::StimRow, i32),
    /// ‹/› on a line of the Display page (0: the line's action).
    Display(DisplayRow, i32),
    /// A line of the Connection page: focused and acted on.
    Connection(usize),
    /// ‹/› on a line of the Connection page: focused, and stepped as ←/→ step it.
    ConnectionStep(usize, i32),
    /// A row of the Rig monitor page focused.
    RigFocus(RigRow),
    /// A click on a text row of the Rig monitor page: focused, the caret before its
    /// character `usize`.
    RigCaret(RigRow, usize),
    /// A row of the Rig monitor page acted on (Enter).
    RigApply(RigRow),
    /// An on/off row (monitor or resume stream at start) set.
    RigToggle(RigRow, bool),
}

impl AppState {
    /// Opens Settings at `page` (or shows `page` of the open view).
    pub(super) fn open_settings(&mut self, page: Page, out: &mut Vec<Request>) {
        self.settings_page_last = page;
        self.settings_reveal = true;
        if let Overlay::Settings(s) = &mut self.overlay {
            s.show(page);
            self.settings_entered(out);
            return;
        }
        let open = self.open_stream().cloned();
        let setup = self
            .daemon()
            .map(|s| ac2_proto::model::InputSetups {
                inputs: s.inputs.clone(),
                pairs: s.pairs.clone(),
            })
            .unwrap_or_default();
        let labels = self.daemon().map(|s| s.outputs.clone()).unwrap_or_default();
        let mut stream = StreamDialog::new(open.as_ref(), &setup);
        stream.set_labels(&labels);
        if let Some(d) = &self.rig.devices {
            stream.set_backends(d.clone(), self.prefs.of_rig(self.rig.id));
        }
        // The calibrations start on the input the selected measurement listens on.
        let on = self
            .selected_meas()
            .and_then(|m| super::meas_input(&m.config.kind));
        let cal = self
            .daemon()
            .map_or_else(CalView::default, |s| CalView::new(s, on));
        let leq = self.kind_meas(PaneKind::Spl).cloned().and_then(|m| {
            let calibrated = self.leq_calibrated(m.id);
            LeqDialog::new(&m, calibrated, self.leq_panes.cues_shown)
        });
        let mut settings = Settings::new(page, stream, cal, leq);
        settings.rig = RigPage::new(self.daemon().map(|s| &s.rig));
        self.overlay = Overlay::Settings(Box::new(settings));
        if self.connected() {
            out.push(Request::Devices);
        }
        self.settings_entered(out);
    }

    /// Settings on the Audio I/O page focused on the input device: where a fresh start
    /// on a daemon without an audio I/O, a new session and the open-stream command
    /// land.
    pub fn open_audio_setup(&mut self, out: &mut Vec<Request>) {
        self.open_settings(Page::AudioIo, out);
        if let Overlay::Settings(s) = &mut self.overlay {
            s.focus_want = None;
            s.focus_stream_row(crate::stream_dialog::Row::Device);
        }
    }

    /// The Connection page's details folds, for the rigs it lists now.
    pub(super) fn refresh_clock_folds(&mut self) {
        if !matches!(&self.overlay, Overlay::Settings(s) if s.page == Page::Connection) {
            return;
        }
        let folds: Vec<_> = self
            .this_rig_clock()
            .into_iter()
            .chain(self.between_rigs())
            .map(|f| f.fold)
            .collect();
        if let Overlay::Settings(s) = &mut self.overlay {
            s.connection.folds = folds;
        }
    }

    /// A page was shown: it asks for what it shows.
    fn settings_entered(&mut self, out: &mut Vec<Request>) {
        self.refresh_clock_folds();
        let remote = self
            .open_stream()
            .is_some_and(|o| !o.config.remote_inputs.is_empty());
        let seen = self.daemon().map(|d| d.server.clone());
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        s.connection.remote = remote;
        if matches!(s.page, Page::Connection | Page::Recording)
            && matches!(self.rig.conn, super::ConnState::Connected { .. })
        {
            s.connection.asked_s = Some(self.now_s);
            s.connection.seen = seen;
            out.push(Request::ServerInfo);
            // The paired rigs' rows read the other rigs' admissions too.
            if s.page == Page::Connection {
                self.ask_others_server_info();
            }
        }
    }

    /// Asks for the daemon's server info again while the Connection page is shown (a new
    /// client's refused key appears while the operator waits for it), and at once when
    /// `State.server` moves.
    pub(super) fn poll_settings(&mut self, out: &mut Vec<Request>) {
        let connected = self.connected();
        let now = self.now_s;
        let seen = self.daemon().map(|d| d.server.clone());
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if s.page == Page::Connection
            && connected
            && (s.connection.seen != seen
                || s.connection
                    .asked_s
                    .is_none_or(|t| now - t >= SERVER_INFO_EVERY_S))
        {
            s.connection.asked_s = Some(now);
            s.connection.seen = seen;
            out.push(Request::ServerInfo);
            self.ask_others_server_info();
        }
    }

    /// The pages a mirror change reaches: the rig's output labels, the Rig monitor page.
    pub(super) fn follow_settings(&mut self) {
        let labels = self.daemon().map(|s| s.outputs.clone()).unwrap_or_default();
        let rig = self.daemon().map(|s| s.rig.clone());
        let remote = self
            .open_stream()
            .map(|o| o.config.remote_inputs.clone())
            .unwrap_or_default();
        if let Overlay::Settings(s) = &mut self.overlay {
            s.stream.set_labels(&labels);
            s.stream.set_remote(&remote);
            s.connection.remote = !remote.is_empty();
            if let Some(r) = &rig {
                s.rig.follow(r);
            }
        }
        // A page kept after a conflict follows the meter's configuration until applied.
        let fresh = self
            .overlay
            .leq()
            .filter(|d| d.notice.is_some())
            .and_then(|d| self.meas(d.meas).cloned());
        if let (Some(m), Some(d)) = (fresh, self.overlay.leq_mut()) {
            d.rebase(&m);
        }
    }

    /// The daemon refused `what` as made on settings another client changed first. The SPL
    /// / Leq page or the Rig monitor target it came from comes back with the operator's
    /// edits, made on the newer settings so Apply again overwrites; otherwise the Rig
    /// monitor page shows the rig's settings again. A toast says which, even with the
    /// warning toasts off: the edit did not land.
    pub(super) fn conflict(&mut self, what: &str, out: &mut Vec<Request>) {
        let rig = self.daemon().map(|s| s.rig.clone());
        let (refused, what) = (what, crate::conn::words::asked(what));
        let mut kept = self.leq_conflict(what, out);
        if let (Overlay::Settings(s), Some(r)) = (&mut self.overlay, &rig)
            && !kept
        {
            kept = s.rig.rebase(what, r);
            if !kept {
                s.rig.follow(r);
            }
        }
        let text = if kept {
            ac2_scene::osc::conflict_kept_toast(what)
        } else {
            ac2_scene::osc::conflict_toast(refused)
        };
        self.notify(super::Severity::Warning, text, super::Muted::Never);
    }

    /// The SPL / Leq page whose Apply `what` the daemon refused for `why`: open again with
    /// its edits, saying why. False as [`Self::leq_conflict`], when no answer came, or for a
    /// rig not shown.
    pub(super) fn leq_refused(&mut self, what: &str, why: &str, out: &mut Vec<Request>) -> bool {
        if crate::conn::words::unconfirmed(what)
            || self.others.visiting.is_some()
            || !self.leq_conflict(crate::conn::words::asked(what), out)
        {
            return false;
        }
        if let Some(d) = self.overlay.leq_mut() {
            d.notice = None;
            d.error = Some(why.strip_prefix("invalid: ").unwrap_or(why).to_owned());
        }
        true
    }

    /// The SPL / Leq page whose Apply `what` was refused: open again with its edits, on the
    /// meter's current configuration. False when no such Apply is waiting, or another
    /// window is up.
    pub(super) fn leq_conflict(&mut self, what: &str, out: &mut Vec<Request>) -> bool {
        let Some((_, d)) = self.rig.leq.sent.take_if(|(w, _)| w == what) else {
            return false;
        };
        let Some(m) = self.meas(d.meas).cloned() else {
            return false;
        };
        if !matches!(self.overlay, Overlay::None | Overlay::Settings(_)) {
            return false;
        }
        let mut d = *d;
        d.rebase(&m);
        self.open_settings(Page::Leq, out);
        if let Overlay::Settings(s) = &mut self.overlay {
            s.leq = Some(d);
        }
        true
    }

    /// A reply's warnings, the rig meters by name: shown even with the warning toasts off,
    /// as the meters going blind or moving is what the operator did not ask for.
    pub(super) fn reply_warnings(&mut self, warnings: &[ac2_proto::Warning]) {
        for w in warnings {
            let names: Vec<String> = ac2_scene::osc::warning_meas(w)
                .iter()
                .map(|id| {
                    self.meas(*id)
                        .map_or_else(|| id.0.to_string(), |m| m.config.name.clone())
                })
                .collect();
            self.notify(
                super::Severity::Warning,
                ac2_scene::osc::reply_warning(w, &names),
                super::Muted::Never,
            );
        }
    }

    /// Enter (or a click) on a row of the Rig monitor page.
    fn rig_apply(&mut self, row: RigRow, out: &mut Vec<Request>) {
        let rig = self.daemon().map(|s| s.rig.clone()).unwrap_or_default();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        s.rig.focus_row(row);
        if let Some((cmd, what)) = s.rig.enter(&rig) {
            self.call(out, cmd, what);
        }
    }

    fn rig_toggle(&mut self, row: RigRow, on: bool, out: &mut Vec<Request>) {
        let rig = self.daemon().map(|s| s.rig.clone()).unwrap_or_default();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if let Some((cmd, what)) = s.rig.toggle(row, &rig, on) {
            self.call(out, cmd, what);
        }
    }

    fn rig_levels(&mut self, row: RigRow, d: i32, out: &mut Vec<Request>) {
        let rig = self.daemon().map(|s| s.rig.clone()).unwrap_or_default();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if let Some((cmd, what)) = s.rig.levels_step(&rig, row, d) {
            self.call(out, cmd, what);
        }
    }

    fn rig_key(&mut self, chord: Chord, swallow: Option<char>, out: &mut Vec<Request>) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let focus = s.rig.focus;
        match chord.key {
            Key::ArrowUp => s.rig.move_row(-1),
            Key::Tab if chord.shift => s.rig.move_row(-1),
            Key::ArrowDown | Key::Tab => s.rig.move_row(1),
            Key::Enter => self.rig_apply(focus, out),
            Key::ArrowLeft if focus.is_toggle() => self.rig_toggle(focus, false, out),
            Key::ArrowRight if focus.is_toggle() => self.rig_toggle(focus, true, out),
            Key::ArrowLeft if focus.is_levels() => self.rig_levels(focus, -1, out),
            Key::ArrowRight if focus.is_levels() => self.rig_levels(focus, 1, out),
            Key::ArrowLeft => s.rig.caret_step(-1),
            Key::ArrowRight => s.rig.caret_step(1),
            Key::Home => s.rig.caret_edge(false),
            Key::End => s.rig.caret_edge(true),
            Key::Delete => s.rig.delete_char(),
            _ => self.swallow_text = swallow,
        }
    }

    fn settings_page(&mut self, page: Page, out: &mut Vec<Request>) {
        self.settings_page_last = page;
        self.settings_reveal = true;
        if let Overlay::Settings(s) = &mut self.overlay {
            s.show(page);
        }
        self.settings_entered(out);
    }

    /// Keys of the Settings view. Esc never gets here: it closes the topmost window.
    pub(super) fn settings_key(
        &mut self,
        chord: Chord,
        swallow: Option<char>,
        keymap: &Keymap,
        out: &mut Vec<Request>,
    ) {
        if !matches!(self.overlay, Overlay::Settings(_)) {
            return;
        }
        self.settings_reveal = true;
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let page = s.page;
        // Pages: Ctrl+PageUp / PageDown and Alt+← / → step, Alt+digit jumps. No Ctrl+Tab:
        // desktops take it for themselves.
        let step = match chord.key {
            Key::PageUp if chord.command && !chord.alt => Some(-1),
            Key::PageDown if chord.command && !chord.alt => Some(1),
            Key::ArrowLeft if chord.alt && !chord.command && !chord.shift => Some(-1),
            Key::ArrowRight if chord.alt && !chord.command && !chord.shift => Some(1),
            _ => None,
        };
        if let Some(d) = step {
            self.settings_page(page.step(d), out);
            return;
        }
        if chord.alt && !chord.command {
            let n = match chord.key {
                Key::Num1 => Some(0),
                Key::Num2 => Some(1),
                Key::Num3 => Some(2),
                Key::Num4 => Some(3),
                Key::Num5 => Some(4),
                Key::Num6 => Some(5),
                Key::Num7 => Some(6),
                _ => None,
            };
            if let Some(&p) = n.and_then(|n| Page::ALL.get(n)) {
                self.settings_page(p, out);
                return;
            }
        }
        // The Settings key itself closes the view, as the palette's key closes the palette.
        if !s.typing() && keymap.lookup(Scope::Global, chord) == Some(CommandId::Settings) {
            self.overlay = Overlay::None;
            return;
        }
        match page {
            Page::AudioIo => self.stream_key(chord, swallow, out),
            Page::Calibration => self.cal_view_key(chord, swallow, out),
            Page::Leq => self.leq_key(chord, swallow, out),
            Page::Recording => self.recording_key(chord, swallow),
            Page::Display => self.display_key(chord),
            Page::Connection => self.connection_key(chord, swallow, out),
            Page::Rig => self.rig_key(chord, swallow, out),
        }
    }

    fn leq_key(&mut self, chord: Chord, swallow: Option<char>, out: &mut Vec<Request>) {
        let Some(d) = self.overlay.leq_mut() else {
            self.swallow_text = swallow;
            return;
        };
        if d.transfer.is_some() {
            self.band_transfer_key(chord, out);
            return;
        }
        let plain = !(chord.command || chord.alt || chord.shift);
        match chord.key {
            Key::T if plain && matches!(d.focus, Focus::Band(_)) => self.open_band_transfer(),
            // On the range row Enter adds its bands; the dialog is sent from elsewhere.
            Key::Enter if d.on_range() => d.add_range(),
            Key::Enter => self.submit_leq(out),
            Key::ArrowUp => d.move_row(-1),
            Key::ArrowDown => d.move_row(1),
            Key::Tab if chord.shift => d.move_cell(-1),
            Key::Tab => d.move_cell(1),
            // A cue line is edited in place: ←/→, Home/End and Delete work on its text.
            Key::ArrowLeft if d.on_caret_text() => d.caret_step(-1),
            Key::ArrowRight if d.on_caret_text() => d.caret_step(1),
            Key::Home if d.on_caret_text() => d.caret_edge(false),
            Key::End if d.on_caret_text() => d.caret_edge(true),
            Key::Delete if d.on_caret_text() => d.delete_char(),
            Key::ArrowLeft => d.cycle(-1),
            Key::ArrowRight => d.cycle(1),
            Key::Insert if chord.shift => d.open_range(),
            Key::Insert => d.add_window(),
            Key::Delete => d.remove_window(),
            Key::A if chord.command => d.select_all(),
            _ => self.swallow_text = swallow,
        }
    }

    fn recording_key(&mut self, chord: Chord, swallow: Option<char>) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        match chord.key {
            // Two rows: back (↑, Shift+Tab) and on (↓, Tab) both reach the other one.
            Key::ArrowUp | Key::ArrowDown | Key::Tab => s.recording_move(),
            Key::Enter => {
                if let Some(m) = s.recording.enter() {
                    self.prefs.record_limit_min = Some(m);
                    self.prefs_dirty = true;
                    self.toast(format!("the record toggle now stops after {m} min"));
                }
            }
            _ => self.swallow_text = swallow,
        }
    }

    /// Keys of the Audio I/O page (the stream model and the max level row). Esc never gets
    /// here: it closes the topmost window.
    pub(super) fn stream_key(
        &mut self,
        chord: Chord,
        swallow: Option<char>,
        out: &mut Vec<Request>,
    ) {
        if self.remote_key(chord, out) {
            return;
        }
        // The bound row is drawn, and so focused, only with a daemon to state the bound.
        let bound = self.daemon().is_some();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if s.on_ceiling {
            match chord.key {
                Key::Enter if s.on_bound => self.apply_bound(out),
                Key::Enter => self.apply_ceiling(out),
                Key::ArrowUp => s.io_move(-1, bound),
                Key::Tab if chord.shift => s.io_move(-1, bound),
                Key::ArrowDown | Key::Tab => s.io_move(1, bound),
                _ => self.swallow_text = swallow,
            }
            return;
        }
        if let Some(row) = s.signal.app {
            match chord.key {
                Key::ArrowUp => s.io_move(-1, bound),
                Key::Tab if chord.shift => s.io_move(-1, bound),
                Key::ArrowDown | Key::Tab => s.io_move(1, bound),
                _ => self.stim_row_key(row, chord, swallow, out),
            }
            return;
        }
        if let Some(row) = s.signal.focus {
            let typed = row == SignalRow::Frequency;
            match chord.key {
                Key::ArrowUp => s.io_move(-1, bound),
                Key::Tab if chord.shift => s.io_move(-1, bound),
                Key::ArrowDown | Key::Tab => s.io_move(1, bound),
                Key::Enter if typed => self.signal_row(row, 0, out),
                _ if typed => self.swallow_text = swallow,
                Key::ArrowLeft => self.signal_row(row, -1, out),
                Key::ArrowRight | Key::Space | Key::Enter => self.signal_row(row, 1, out),
                _ => self.swallow_text = swallow,
            }
            return;
        }
        let d = &mut s.stream;
        let plain = !(chord.command || chord.alt);
        match chord.key {
            Key::Enter => {
                if d.edit == Some(Edit::DetectLevel) {
                    self.stream_msg(super::StreamMsg::DetectConfirm, out);
                } else if matches!(d.edit, Some(Edit::OutputLabel(_))) {
                    match d.commit_label() {
                        Ok(Some(row)) => self.send_label(row, out),
                        Ok(None) => {}
                        Err(e) => d.error = Some(e),
                    }
                } else if matches!(d.edit, Some(Edit::Mic(_) | Edit::PairName(_))) {
                    d.finish_edit();
                } else {
                    self.submit_stream(out);
                }
            }
            Key::ArrowUp | Key::ArrowDown | Key::Tab => {
                let back = chord.key == Key::ArrowUp || (chord.key == Key::Tab && chord.shift);
                s.io_move(if back { -1 } else { 1 }, bound);
            }
            Key::ArrowLeft | Key::ArrowRight if d.edit.is_none() => {
                let forward = chord.key == Key::ArrowRight;
                if matches!(d.focus, Row::Input(_)) {
                    let st = self.rig.mirror.as_ref().and_then(|m| m.state.clone());
                    let mics = st.as_ref().map(|s| s.mics.as_slice()).unwrap_or_default();
                    let live = st.as_ref().map(|s| s.inputs.as_slice()).unwrap_or_default();
                    if let Some(row) = d.step_curve(forward, mics, live) {
                        // The stream already captures this mic: the choice applies now.
                        let what = super::curve_what(&row);
                        out.push(Request::Call {
                            what,
                            cmd: self.inputs_cmd(vec![row]),
                        });
                    }
                } else {
                    d.cycle(if forward { 1 } else { -1 }, self.prefs.of_rig(self.rig.id));
                }
            }
            // Everything below types text while a text row or edit has the keyboard.
            _ if d.text_focus() => self.swallow_text = swallow,
            Key::Space if plain => d.toggle(),
            Key::R if plain => d.assign(RoleKey::Reference),
            Key::M if plain => d.assign(RoleKey::Mic),
            Key::L if plain => d.assign(RoleKey::Line),
            Key::A if plain => d.assign(RoleKey::Digital),
            Key::P if plain && chord.shift => d.assign(RoleKey::Pair),
            Key::O if plain && !chord.shift => d.assign(RoleKey::Source),
            Key::S if plain => {
                d.assign(RoleKey::Stimulus);
                if matches!(d.focus, Row::Output(_)) {
                    self.stimulus_ticks_now(out);
                }
            }
            Key::N | Key::F2 if plain => {
                let started = if matches!(d.focus, Row::Output(_)) {
                    d.start_label_edit()
                } else {
                    d.start_mic_edit()
                };
                if started {
                    // The N that started the edit also arrives as text.
                    self.swallow_text = typed_char(&chord);
                }
            }
            Key::P if plain => self.stream_msg(super::StreamMsg::Panel, out),
            Key::D if plain => {
                self.stream_msg(super::StreamMsg::Detect, out);
                if self
                    .overlay
                    .stream()
                    .is_some_and(|d| d.edit == Some(Edit::DetectLevel))
                {
                    self.swallow_text = typed_char(&chord);
                }
            }
            _ => self.swallow_text = swallow,
        }
    }

    /// `stream.outputs` with one label.
    fn send_label(&mut self, row: OutputSetup, out: &mut Vec<Request>) {
        let what = match &row.label {
            Some(l) => format!("output {}: named {l} (every client)", row.channel + 1),
            None => format!("output {}: label cleared", row.channel + 1),
        };
        out.push(Request::Call {
            what,
            cmd: Command::StreamOutputs { outputs: vec![row] },
        });
    }

    /// S on an output: the stimulus plays on the ticked outputs from now on when the open
    /// stream already has them (no reopen: the stream carries every stream output);
    /// otherwise from the next stream open (Enter).
    pub(super) fn stimulus_ticks_now(&mut self, out: &mut Vec<Request>) {
        let open_outputs = self.open_stream().map(|o| o.config.output_channels);
        let labels = self.daemon().map(|s| s.outputs.clone()).unwrap_or_default();
        let borrowed = self.rig.stimulus.own.is_some();
        // The bar shows a measurement's stored stimulus: these are the rig's own.
        let meas = (self.rig.stimulus.meas_owned())
            .then(|| self.rig.stimulus.bound.as_ref().map(|b| b.name.clone()))
            .flatten();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let d = &mut s.stream;
        let ticked: Vec<u16> = d
            .outputs
            .iter()
            .filter(|o| o.stimulus && o.channel < d.out_count)
            .map(|o| o.channel)
            .collect();
        let device = d.output_info().map(|x| x.id.0.clone());
        let Some(n) = open_outputs.filter(|_| d.is_open_output()) else {
            d.notice = Some("the stimulus outputs apply when the audio I/O opens (Enter)".into());
            return;
        };
        if ticked.is_empty() || ticked.iter().any(|c| *c >= n) {
            d.notice = Some(
                "the stream opens again with these outputs on Enter (no output ticked, or one \
                 it does not have yet)"
                    .into(),
            );
            return;
        }
        let names = ac2_scene::rig::outputs_text(&ticked, &labels, |c| {
            d.outputs
                .iter()
                .find(|o| o.channel == c)
                .and_then(|o| o.device_name.clone())
        });
        // A measurement's stored stimulus shown: these are the rig's own, for when it is
        // shown again. A run set up plays its own outputs: these are the generator's, for
        // after it.
        d.notice = Some(match &meas {
            Some(m) => ac2_scene::stim_rows::outputs_rig_own(&names, m),
            None if borrowed => ac2_scene::stim_rows::outputs_after_run(&names),
            None => ac2_scene::stim_rows::outputs_plain(&names),
        });
        if let Some(dev) = device {
            let sent = matches!(
                self.rig.stimulus.phase,
                StimPhase::Armed | StimPhase::Firing
            );
            // Sent to the daemon, the outputs are kept once its state shows them taken; the
            // rig's own set aside are sent nowhere, so kept at once.
            if meas.is_some() || borrowed || !sent {
                self.prefs
                    .outputs
                    .insert((self.rig.id, dev.clone()), ticked.clone());
                self.prefs_dirty = true;
            }
            if meas.is_some() || self.rig.stimulus.phase == StimPhase::Idle || sent {
                if self.set_generator_outputs(ticked) {
                    self.resend_stimulus(out);
                }
                self.rig.stim_device = Some(dev);
            }
        }
    }

    /// Enter on the system max level row.
    fn apply_ceiling(&mut self, out: &mut Vec<Request>) {
        let live = self.stimulus_live();
        let level_key = self.keys.reach(CommandId::StimulusLevel);
        let g = self.daemon().map(|s| s.generator.clone());
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if let (Some((to, confirm)), Some(g)) = (s.ceiling.enter(g.as_ref(), live), &g) {
            out.push(Request::Call {
                what: ac2_scene::stim_rows::max_changed(g.ceiling, to, &level_key),
                cmd: Command::GenCeiling(GenCeilingArgs {
                    ceiling: to,
                    confirm_raise: confirm,
                }),
            });
        }
    }

    /// Enter on the rig's bound row. Whether the change may happen now is the daemon's to
    /// say: its refusal is shown as any refused call is.
    fn apply_bound(&mut self, out: &mut Vec<Request>) {
        let g = self.daemon().map(|s| s.generator.clone());
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        if let Some((to, confirm)) = s.bound.enter(g.as_ref()) {
            out.push(Request::CeilingBound(GenCeilingBoundArgs {
                ceiling_bound: to,
                confirm,
            }));
        }
    }

    /// Typed text on the Settings view.
    pub(super) fn settings_text(&mut self, t: &str) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        match s.page {
            Page::AudioIo if s.on_ceiling && s.on_bound => s.bound.type_text(t),
            Page::AudioIo if s.on_ceiling => s.ceiling.type_text(t),
            Page::AudioIo if s.signal.typed() => {
                s.signal.error = None;
                s.signal.text.push_str(t);
            }
            Page::AudioIo if s.signal.at().is_some() => {}
            Page::AudioIo => s.stream.type_text(t),
            Page::Calibration => s.cal.type_text(t),
            Page::Leq => {
                // The band transfer step takes keys, not text, but for the place's name.
                if let Some(d) = &mut s.leq {
                    match &mut d.transfer {
                        Some(step) => step.type_place(t),
                        None => d.type_text(t),
                    }
                }
            }
            Page::Recording => {
                if s.recording.focus == RecordingRow::Limit {
                    s.recording.text.push_str(t);
                    s.recording.error = None;
                }
            }
            Page::Connection => s.connection.type_text(t),
            Page::Rig => s.rig.type_text(t),
            Page::Display => {}
        }
    }

    /// Backspace on the Settings view: deletes typed text, or (not typing) acts as Delete
    /// where Delete deletes.
    pub(super) fn settings_backspace(&mut self, out: &mut Vec<Request>) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        match s.page {
            Page::AudioIo if s.on_ceiling && s.on_bound => s.bound.backspace(),
            Page::AudioIo if s.on_ceiling => s.ceiling.backspace(),
            Page::AudioIo if s.signal.at().is_some() => {
                s.signal.text.pop();
            }
            Page::AudioIo => s.stream.backspace(),
            Page::Calibration if s.cal.typing() => s.cal.backspace(),
            Page::Calibration => self.cal_view_key(Chord::key(Key::Delete), None, out),
            Page::Leq if s.leq.as_ref().is_some_and(|d| d.transfer.is_some()) => {
                match s.leq.as_mut().and_then(|d| d.transfer.as_mut()) {
                    Some(step) if step.on_place => step.backspace_place(),
                    _ => self.band_transfer_key(Chord::key(Key::Delete), out),
                }
            }
            Page::Leq => {
                if let Some(d) = &mut s.leq {
                    d.backspace();
                }
            }
            Page::Recording => {
                s.recording.text.pop();
            }
            Page::Connection if s.connection.typing() => s.connection.backspace(),
            Page::Connection => {
                if let Some(a) = s.connection.delete() {
                    self.connection_action(a, out);
                }
            }
            Page::Rig => s.rig.backspace(),
            Page::Display => {}
        }
    }

    /// The mouse on the Settings view.
    pub(super) fn settings_msg(&mut self, m: SettingsMsg, out: &mut Vec<Request>) {
        match m {
            SettingsMsg::Page(p) => self.settings_page(p, out),
            SettingsMsg::Close => self.close_overlay(),
            SettingsMsg::Ceiling => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.focus_ceiling();
                }
            }
            SettingsMsg::Signal(row, d) => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    if s.signal.focus != Some(row) {
                        s.focus_signal(row);
                    }
                    // A click on the frequency row only focuses it: it is typed.
                    if row == SignalRow::Frequency {
                        return;
                    }
                }
                self.signal_row(row, d, out);
            }
            SettingsMsg::Stim(row, d) => self.stim_row_click(row, d),
            SettingsMsg::CeilingApply => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.focus_ceiling();
                }
                self.apply_ceiling(out);
            }
            SettingsMsg::Bound => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.focus_bound();
                }
            }
            SettingsMsg::BoundApply => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.focus_bound();
                }
                self.apply_bound(out);
            }
            SettingsMsg::Display(row, d) => self.display_change(row, d),
            SettingsMsg::Connection(i) => {
                let a = match &mut self.overlay {
                    Overlay::Settings(s) => {
                        s.connection.focus_row(i);
                        s.connection.enter()
                    }
                    _ => None,
                };
                if let Some(a) = a {
                    self.connection_action(a, out);
                }
            }
            SettingsMsg::ConnectionStep(i, d) => {
                let a = match &mut self.overlay {
                    Overlay::Settings(s) => {
                        s.connection.focus_row(i);
                        s.connection.toggle(d)
                    }
                    _ => None,
                };
                if let Some(a) = a {
                    self.connection_action(a, out);
                }
            }
            SettingsMsg::RigFocus(row) => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.rig.focus_row(row);
                }
            }
            SettingsMsg::RigCaret(row, n) => {
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.rig.caret_at(row, n);
                }
            }
            SettingsMsg::RigApply(row) => self.rig_apply(row, out),
            SettingsMsg::RigToggle(row, on) => self.rig_toggle(row, on, out),
        }
    }
}
