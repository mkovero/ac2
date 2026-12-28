//! Dialog submissions: forms, the calibration view, the stream dialog, the new-log and measurement offers, averaging and math operands.

use crate::state::follow::FormSent;
use crate::state::*;

impl AppState {
    pub(in crate::state) fn form_msg(&mut self, m: FormMsg, out: &mut Vec<Request>) {
        match m {
            FormMsg::Submit => self.submit_form(out),
            // As Esc: the sweep dialog leaves nothing armed behind it.
            FormMsg::Cancel => {
                if matches!(self.overlay, Overlay::Form(_)) {
                    self.close_overlay();
                }
            }
            FormMsg::Focus(i) => {
                if let Overlay::Form(f) = &mut self.overlay {
                    f.focus_field(i);
                }
            }
            FormMsg::List(i) => {
                if let Overlay::Form(f) = &mut self.overlay
                    && f.list.as_ref().is_some_and(|l| l.field == i)
                {
                    f.list = None;
                } else {
                    self.open_form_list(Some(i));
                }
            }
            FormMsg::ListPick(row) => self.pick_in_list(Some(row)),
            FormMsg::ListHover(row) => {
                if let Overlay::Form(f) = &mut self.overlay
                    && let Some(l) = &mut f.list
                    && row < l.rows.len()
                {
                    l.cursor = row;
                }
            }
            FormMsg::Cycle(i, d) => {
                if let Overlay::Form(f) = &mut self.overlay {
                    f.focus_field(i);
                }
                self.cycle_form(d);
            }
        }
    }

    /// ←/→ on the open dialog: an output field steps only over the outputs the stream
    /// connected to the device at open ([`crate::forms::Form::cycle_in`]).
    pub(in crate::state) fn cycle_form(&mut self, d: i32) {
        let playable: Option<Vec<u16>> = self
            .bar_connected()
            .map(|k| k.stimulus.iter().copied().chain(k.loopback).collect());
        if let Overlay::Form(f) = &mut self.overlay {
            f.cycle_in(d, playable.as_deref());
        }
    }

    /// Enter on a dialog: the command goes out and the dialog closes, or the dialog says
    /// what is wrong and stays.
    pub(in crate::state) fn submit_form(&mut self, out: &mut Vec<Request>) {
        let typed = match &self.overlay {
            Overlay::Form(f) => f.clone(),
            _ => return,
        };
        let from = out.len();
        self.send_form(out);
        if self.overlay == Overlay::None
            && let Some((meas, colour)) = typed.new_colour()
        {
            self.set_colour(meas, colour, out);
        }
        // A Programme pane is this app's own, made whatever the daemon says of its levels.
        if self.overlay == Overlay::None
            && typed.kind != FormKind::Programme
            && let Some(req) = out.get(from)
        {
            let made = match req {
                Request::CreateMeas { config } => self.used_now(&config.kind),
                _ => None,
            };
            self.rig.due.form_sent = Some(FormSent {
                what: crate::conn::words::asked(&crate::conn::request_name(req)).to_owned(),
                form: typed,
                made,
                starting: false,
            });
        }
    }

    fn send_form(&mut self, out: &mut Vec<Request>) {
        let open = self.open_stream().cloned();
        let ceiling = self.ceiling();
        if let Overlay::Form(f) = &mut self.overlay
            && matches!(f.kind, FormKind::Sweep | FormKind::SweepEdit)
        {
            // A sweep measurement is made (or changed) without arming: Space on the sweep
            // pane arms its run, Enter plays it.
            match f.sweep_meas(open.as_ref(), ceiling) {
                Ok(config) => {
                    let edit = f.sweep_edit;
                    if let Some(meas) = edit {
                        self.send_edit(meas, config, ": its next run uses it", out);
                    } else {
                        self.rig.due.pane_on_create = Some(config.name.clone());
                        out.push(Request::CreateMeas { config });
                    }
                    self.overlay = Overlay::None;
                    // A sweep is run from the sweep pane. A new one's pane comes with it,
                    // once made: the panes changed now would be stored as the selected
                    // measurement's own.
                    if edit.is_some() {
                        self.focus_lead(PaneKind::Distortion);
                    }
                }
                Err(e) => f.error = Some(e),
            }
            return;
        }
        if let Overlay::Form(f) = &mut self.overlay
            && (f.is_dynamics() || f.is_level_steps())
        {
            // Made (or changed) without playing, as a sweep: Space on its pane arms a run.
            let (made, pane) = if f.is_dynamics() {
                (f.dynamics_meas(open.as_ref()), PaneKind::Dynamics)
            } else {
                (f.level_steps_meas(open.as_ref()), PaneKind::Distortion)
            };
            match made {
                Ok(config) => {
                    let edit = f.sweep_edit;
                    let above = above_ceiling(&config, ceiling);
                    if let Some(meas) = edit {
                        self.send_edit(meas, config, ": its next run uses it", out);
                    } else {
                        self.rig.due.pane_on_create = Some(config.name.clone());
                        out.push(Request::CreateMeas { config });
                    }
                    self.overlay = Overlay::None;
                    if edit.is_some() {
                        self.focus_lead(pane);
                    }
                    if let Some(note) = above {
                        self.warn(note);
                    }
                }
                Err(e) => f.error = Some(e),
            }
            return;
        }
        let Overlay::Form(f) = &mut self.overlay else {
            return;
        };
        if matches!(f.kind, FormKind::Programme) {
            self.submit_meter(out);
            return;
        }
        if matches!(f.kind, FormKind::TargetTilt | FormKind::TargetLoudness) {
            match crate::target_dialog::curve(f) {
                Ok(curve) => {
                    self.overlay = Overlay::None;
                    self.add_target(curve, out);
                }
                Err(e) => f.error = Some(e),
            }
            return;
        }
        if let Some(id) = f.trace_edit() {
            self.submit_trace(id, out);
            return;
        }
        if f.kind == FormKind::IrImport {
            match crate::ir_import_dialog::request(f) {
                Ok(req) => {
                    out.push(req);
                    self.overlay = Overlay::None;
                }
                Err(e) => f.error = Some(e),
            }
            return;
        }
        let edit = f.edits();
        let transfer = f.kind == FormKind::Transfer && edit.is_none();
        let moved = f.listed_under();
        let moved = moved.filter(|o| f.math.as_ref().is_some_and(|m| m.was_under != *o));
        let own_pane = f.math.as_ref().is_some_and(|m| m.own_pane);
        let mut config = match f.meas_config(open.as_ref()) {
            Ok(c) => c,
            Err(e) => {
                f.error = Some(e);
                return;
            }
        };
        match edit {
            Some(meas) => {
                if let Some(owner) = moved {
                    self.unfold_to(owner);
                }
                self.send_edit(meas, config, "", out);
            }
            None => {
                if transfer {
                    config.stimulus = self.reference_stimulus(&config.kind);
                    self.rig.due.stack_on_create = Some(config.name.clone());
                } else if matches!(&config.kind, MeasKind::Math { config: m } if matches!(m.expr, ac2_proto::model::MathExpr::Align { .. }))
                {
                    self.rig.due.split_on_create =
                        Some((config.name.clone(), TransferView::Alignment));
                } else if own_pane {
                    self.rig.due.split_on_create =
                        Some((config.name.clone(), TransferView::Magnitude));
                } else {
                    self.rig.due.pane_on_create = Some(config.name.clone());
                }
                out.push(Request::CreateMeas { config });
            }
        }
        self.overlay = Overlay::None;
    }

    /// The edit dialog's `config` for `meas`, said as `… changed{then}`. One that is the
    /// measurement's already is not sent: the daemon would start its average over.
    fn send_edit(
        &self,
        meas: MeasId,
        config: ac2_proto::model::MeasConfig,
        then: &str,
        out: &mut Vec<Request>,
    ) {
        let what = format!("{} changed{then}", config.name);
        let cmd = self.meas_update(meas, config);
        let same = matches!(&cmd, Command::MeasUpdate { config, .. }
            if self.meas(meas).is_some_and(|m| m.config == *config));
        if !same {
            out.push(Request::Call { what, cmd });
        }
    }

    /// Enter on stored trace `id`'s dialog: its name and where it is listed, in one edit;
    /// nothing changed sends nothing.
    fn submit_trace(&mut self, id: TraceId, out: &mut Vec<Request>) {
        let Overlay::Form(f) = &self.overlay else {
            return;
        };
        let name = f.text(crate::forms::FieldId::Name).trim().to_owned();
        let owner = f.listed_under();
        let made = if name.is_empty() {
            Err("type a name".to_owned())
        } else {
            self.trace_meta(id)
        };
        let t = match made {
            Ok(t) => t,
            Err(e) => {
                if let Overlay::Form(f) = &mut self.overlay {
                    f.error = Some(e);
                }
                return;
            }
        };
        self.overlay = Overlay::None;
        let mut edit = t.edit.clone();
        let mut did = Vec::new();
        if edit.name != name {
            did.push(format!("renamed to {name}"));
            edit.name = name;
        }
        if let Some(owner) = owner.filter(|o| *o != edit.owner) {
            did.push(format!("moved to {}", self.group_name(owner)));
            edit.owner = owner;
            self.unfold_to(owner);
        }
        if !did.is_empty() {
            let what = format!("{} {}", t.edit.name, did.join(", "));
            self.call(out, Command::TraceUpdate { trace: id, edit }, what);
        }
    }

    /// Measurement `m` made: a dialog's is what its kind was last used with, once it is
    /// started too where making it starts it (one that does not start is removed again).
    pub(in crate::state) fn form_created(&mut self, m: &Measurement) {
        let what = crate::conn::request_name(&Request::CreateMeas {
            config: m.config.clone(),
        });
        let Some(mut sent) = self.rig.due.form_sent.take_if(|s| s.what == what) else {
            return;
        };
        if m.config.kind.is_job() {
            sent.what.clone_from(&m.config.name);
            sent.starting = true;
            self.rig.due.form_sent = Some(sent);
        } else {
            self.note_last_used(sent.made);
        }
    }

    /// `what` answered: `true` when it was a dialog's request, refused with nothing made or
    /// changed, and the dialog is open again as it was sent, saying why. Not over another
    /// window, nor for a rig not shown: there the refusal is a toast.
    pub(in crate::state) fn form_refused(
        &mut self,
        what: &str,
        result: &Result<(), String>,
    ) -> bool {
        use crate::conn::words;
        let asked = words::asked(what);
        let mine = |s: &mut FormSent| {
            s.what == asked || (s.starting && asked == words::made_started(&s.what))
        };
        let Some(FormSent {
            mut form,
            made,
            starting,
            ..
        }) = self.rig.due.form_sent.take_if(mine)
        else {
            return false;
        };
        let e = match result {
            Err(e) if !starting => e,
            Err(e) if let Some(e) = words::not_created(e) => e,
            // Made, whether its start is known or not.
            _ => {
                self.note_last_used(made);
                return false;
            }
        };
        if words::unconfirmed(what)
            || self.overlay != Overlay::None
            || self.others.visiting.is_some()
        {
            return false;
        }
        form.error = Some(e.strip_prefix("invalid: ").unwrap_or(e).to_owned());
        self.overlay = Overlay::Form(form);
        true
    }

    /// As [`Self::form_refused`], of a dialog's edit made on a configuration changed since:
    /// what the dialog does not show is taken from the newer one.
    pub(in crate::state) fn form_conflict(&mut self, what: &str) -> bool {
        let why = ac2_scene::osc::CHANGED_ELSEWHERE_ENTER.to_owned();
        if !self.form_refused(what, &Err(why)) {
            return false;
        }
        if let Overlay::Form(f) = &mut self.overlay
            && let Some(id) = f.meas_edit.as_ref().map(|m| m.id)
            && let Some(m) = self.rig.mirrored_meas(id)
        {
            f.meas_edit = Some(Box::new(m.clone()));
        }
        true
    }

    /// Keys of the calibrations view.
    pub(in crate::state) fn cal_view_key(
        &mut self,
        chord: Chord,
        swallow: Option<char>,
        out: &mut Vec<Request>,
    ) {
        use ac2_proto::cal::DEFAULT_ELECTRICAL_UNCERTAINTY;
        use eframe::egui::Key;
        let Some(st) = self.rig.mirror.as_ref().and_then(|m| m.state.clone()) else {
            self.overlay = Overlay::None;
            return;
        };
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let uncertainty = self.prefs.electrical_uncertainty;
        let v = &mut s.cal;
        if let Some(d) = &mut v.acoustic {
            if let Some(a) = crate::acoustic_dialog::key(d, &chord) {
                self.cal_action(a, out);
            } else {
                self.swallow_text = swallow;
            }
            return;
        }
        if let Some(d) = &mut v.electrical {
            if let Some(a) = crate::electrical_dialog::key(d, &chord) {
                self.cal_action(a, out);
            } else {
                self.swallow_text = swallow;
            }
            return;
        }
        if let Some(d) = &mut v.line {
            if let Some(a) = crate::line_dialog::key(d, &chord) {
                self.cal_action(a, out);
            } else {
                self.swallow_text = swallow;
            }
            return;
        }
        let plain = !(chord.command || chord.alt);
        let action = match chord.key {
            Key::Enter if v.edit.is_some() => v.finish(&st),
            Key::Enter => {
                v.start_uncertainty(&st, uncertainty.unwrap_or(DEFAULT_ELECTRICAL_UNCERTAINTY));
                None
            }
            Key::ArrowUp => {
                v.move_focus(&st, -1);
                None
            }
            Key::Tab if chord.shift => {
                v.move_focus(&st, -1);
                None
            }
            Key::ArrowDown | Key::Tab => {
                v.move_focus(&st, 1);
                None
            }
            Key::PageUp | Key::PageDown | Key::Home | Key::End if v.edit.is_none() => {
                let d = match chord.key {
                    Key::PageUp => -CAL_PAGE,
                    Key::PageDown => CAL_PAGE,
                    Key::Home => i32::MIN / 2,
                    _ => i32::MAX / 2,
                };
                v.jump_focus(&st, d);
                None
            }
            Key::ArrowLeft | Key::ArrowRight if v.edit.is_none() => {
                v.step_curve(&st, chord.key == Key::ArrowRight)
            }
            _ if v.edit.is_some() => {
                self.swallow_text = swallow;
                None
            }
            Key::N | Key::F2 if plain => {
                if v.start_mic_name(&st) {
                    self.swallow_text = typed_char(&chord);
                }
                None
            }
            Key::I if plain => {
                if v.start_import(&st) {
                    self.swallow_text = typed_char(&chord);
                }
                None
            }
            Key::R if plain => {
                if v.start_rename(&st) {
                    self.swallow_text = typed_char(&chord);
                }
                None
            }
            Key::E if plain => {
                if v.start_electrical(&st) {
                    if let Some(d) = &mut v.electrical {
                        d.uncertainty = uncertainty;
                    }
                    self.swallow_text = typed_char(&chord);
                }
                None
            }
            Key::C if plain => {
                if v.start_acoustic(&st) {
                    self.swallow_text = typed_char(&chord);
                }
                None
            }
            Key::Delete | Key::Backspace => v.delete(&st),
            _ => {
                self.swallow_text = swallow;
                None
            }
        };
        if let Some(a) = action {
            self.cal_action(a, out);
        }
    }

    /// A calibrations-view action as requests.
    pub(in crate::state) fn cal_action(&mut self, a: CalAction, out: &mut Vec<Request>) {
        match a {
            CalAction::Inputs(row, what) => out.push(Request::Call {
                what,
                cmd: self.inputs_cmd(vec![row]),
            }),
            CalAction::Import { path, mic, input } => {
                out.push(Request::ImportCurve { path, mic, input })
            }
            CalAction::Uncertainty(u) => {
                self.prefs.electrical_uncertainty = Some(u);
                self.prefs_dirty = true;
            }
            CalAction::Rename(id, label) => out.push(Request::Call {
                what: format!(
                    "curve {} renamed {label}",
                    ac2_scene::cal::curve_name(&id.mic, &id.label)
                ),
                cmd: Command::CalCurveRename { curve: id, label },
            }),
            CalAction::DeleteCurve(id) => out.push(Request::Call {
                what: format!(
                    "curve {} deleted",
                    ac2_scene::cal::curve_name(&id.mic, &id.label)
                ),
                cmd: Command::CalCurveDelete { curve: id },
            }),
            CalAction::Calibrate(cmd, what) => out.push(Request::Call { what, cmd: *cmd }),
            CalAction::DeleteSensitivity(key) => out.push(Request::Call {
                what: format!(
                    "sensitivity calibration of {} on input {} deleted",
                    key.mic,
                    u32::from(key.channel) + 1
                ),
                cmd: Command::CalDelete {
                    key: ac2_proto::model::CalRef::Spl(key),
                },
            }),
            CalAction::DeleteLine(key) => out.push(Request::Call {
                what: format!(
                    "line calibration of input {} deleted",
                    u32::from(key.channel) + 1
                ),
                cmd: Command::CalDelete {
                    key: ac2_proto::model::CalRef::Line(key),
                },
            }),
        }
    }

    pub(in crate::state) fn stream_msg(&mut self, m: StreamMsg, out: &mut Vec<Request>) {
        match m {
            StreamMsg::AddRemote => return self.open_remote_pick(out),
            StreamMsg::PickRemote(rig, ch) => return self.pick_remote(rig, ch, out),
            StreamMsg::RemoveRemote(slot) => return self.remove_remote(slot, out),
            _ => {}
        }
        let level = self.rig.stimulus.level_set.then_some(self.rig.level_now());
        let ceiling = self.ceiling();
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        // A row the mouse acts on takes the focus off the max level row.
        if matches!(
            m,
            StreamMsg::Focus(_)
                | StreamMsg::Cycle(..)
                | StreamMsg::Toggle(_)
                | StreamMsg::Role(..)
                | StreamMsg::EditMic(_)
        ) {
            s.leave_max();
            s.signal = Default::default();
        }
        let d = &mut s.stream;
        match m {
            StreamMsg::Focus(r) => {
                s.on_max = false;
                d.detect_cancel();
                d.focus_row(r);
            }
            StreamMsg::Cycle(r, step) => {
                d.detect_cancel();
                d.focus_row(r);
                d.cycle(step, self.prefs.of_rig(self.rig.id));
            }
            StreamMsg::Toggle(r) => {
                s.on_max = false;
                d.focus_row(r);
                d.toggle();
            }
            StreamMsg::Role(r, k) => {
                s.on_max = false;
                d.focus_row(r);
                d.assign(k);
                if k == crate::stream_dialog::RoleKey::Stimulus {
                    self.stimulus_ticks_now();
                }
                if k == crate::stream_dialog::RoleKey::DefaultInput {
                    self.default_inputs_now();
                }
            }
            StreamMsg::EditMic(r) => {
                s.on_max = false;
                d.focus_row(r);
                if matches!(r, Row::Output(_)) {
                    d.start_label_edit();
                } else {
                    d.start_mic_edit();
                }
            }
            StreamMsg::Detect => {
                if let Err(e) = d.detect_start(level) {
                    d.error = Some(e);
                }
            }
            StreamMsg::Panel => {
                if let Some((backend, device)) = d.panel_target() {
                    let what = match backend {
                        ac2_proto::model::BackendKind::CoreAudio => {
                            format!("Audio MIDI Setup for {}", device.0)
                        }
                        _ => format!("driver control panel of {}", device.0),
                    };
                    out.push(Request::Call {
                        what,
                        cmd: Command::StreamControlPanel { backend, device },
                    });
                }
            }
            StreamMsg::DetectConfirm => {
                if let Some(req) = d.detect_confirm(ceiling) {
                    out.push(Request::DetectLoopback(req));
                }
            }
            StreamMsg::DetectCancel => d.detect_cancel(),
            StreamMsg::Submit => self.submit_stream(out),
            StreamMsg::Cancel => self.overlay = Overlay::None,
            StreamMsg::AddRemote | StreamMsg::PickRemote(..) | StreamMsg::RemoveRemote(_) => {}
        }
    }

    /// Enter on the stream dialog: opens the stream its roles describe, remembers them
    /// for the device, its stimulus outputs as what a new measurement plays on (K4). The
    /// rig's own generator keeps its own among them; one of them not opened for the stimulus
    /// may reach nothing, so it then takes the marked ones.
    pub(in crate::state) fn submit_stream(&mut self, out: &mut Vec<Request>) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let new_session = s.new_session;
        let d = &mut s.stream;
        d.finish_edit();
        let plan = match d.plan() {
            Ok(p) => p,
            Err(e) => {
                d.error = Some(e);
                return;
            }
        };
        let backend = plan
            .config
            .backend
            .unwrap_or(ac2_proto::model::BackendKind::Fake);
        self.prefs.sessions.insert(
            (
                self.rig.id,
                crate::prefs::UiPrefs::device_key(backend, &plan.device_id),
            ),
            plan.roles.clone(),
        );
        if !plan.roles.stimulus.is_empty() {
            let key = (self.rig.id, plan.output_device_id.clone());
            let marked = &plan.roles.stimulus;
            let own = (self.prefs.outputs.get(&key))
                .filter(|o| o.iter().all(|c| marked.contains(c)))
                .unwrap_or(marked)
                .clone();
            self.prefs.outputs.insert(key.clone(), own.clone());
            self.prefs.default_outputs.insert(key, marked.clone());
            if self.rig.stimulus.phase == StimPhase::Idle || self.rig.stimulus.meas_owned() {
                self.set_generator_outputs(own);
                self.rig.stim_device = Some(plan.output_device_id.clone());
            }
        }
        self.prefs_dirty = true;
        self.rig.due.choose_after_open = new_session;
        out.push(Request::OpenStream {
            config: plan.config,
            inputs: plan.inputs.inputs,
            pairs: plan.inputs.pairs,
            what: format!("audio I/O open on {}", plan.device_name),
        });
        self.overlay = Overlay::None;
    }

    /// Whether `chord` starts the new SPL log in its confirmation: the key the operator
    /// gave the command, pressed again; Enter while it has none (the palette asked).
    pub(in crate::state) fn new_log_confirms(&self, chord: Chord) -> bool {
        match self.keys.key_hint(CommandId::SplNewLog, Scope::Spl) {
            Some(_) => self.keys.lookup(Scope::Spl, chord) == Some(CommandId::SplNewLog),
            None => chord == Chord::key(eframe::egui::Key::Enter),
        }
    }

    /// The confirming key as the confirmation names it ([`Self::new_log_confirms`]).
    pub(crate) fn new_log_key(&self) -> String {
        self.keys
            .key_hint(CommandId::SplNewLog, Scope::Spl)
            .unwrap_or_else(|| Chord::key(eframe::egui::Key::Enter).label())
    }

    /// The new SPL log confirmation: start it, or keep the current log.
    pub(in crate::state) fn new_log(&mut self, go: bool, out: &mut Vec<Request>) {
        let Overlay::NewLog(p) = &self.overlay else {
            return;
        };
        if go {
            let (meas, what) = (p.meas, format!("{}: new SPL log started", p.meter));
            self.call(out, Command::SplLogNew { meas }, what);
        }
        self.overlay = Overlay::None;
    }

    /// M: averages the stored transfer traces the focused transfer pane shows, phase
    /// referred to the phase reference when it is one of them, else to the first
    /// (decision 8b).
    pub(in crate::state) fn average(&mut self, method: AverageMethod, out: &mut Vec<Request>) {
        let f = self.layout.focus;
        if self.layout.kind(f) != PaneKind::Transfer {
            self.warn(self.focus_transfer_first());
            return;
        }
        let shown: Vec<&TraceMeta> = self
            .shown_transfer_traces(f)
            .into_iter()
            .filter(|t| matches!(t.kind, TraceKind::Transfer | TraceKind::Sweep))
            .collect();
        if shown.len() < 2 {
            self.warn("average: show at least two stored transfer traces (1…9)");
            return;
        }
        let ids: Vec<TraceId> = shown.iter().map(|t| t.id).collect();
        let reference = match self.pane_meas(f).and_then(|m| m.phase_reference) {
            Some(ac2_proto::model::CurveRef::Trace { trace }) if ids.contains(&trace) => trace,
            _ => ids[0],
        };
        let label = |t: &TraceMeta| {
            t.edit
                .slot
                .map_or_else(|| t.edit.name.clone(), |s| format!("S{s}"))
        };
        let name = format!(
            "avg {}",
            shown.iter().map(|t| label(t)).collect::<Vec<_>>().join("+")
        );
        let m = method.label();
        let what = format!("{name} ({m}) created");
        self.call(
            out,
            Command::TraceAverage {
                traces: ids,
                method,
                reference: DelayReference::Trace { trace: reference },
                name,
            },
            what,
        );
    }

    /// Operand `o`'s name: the measurement's or the stored trace's.
    pub fn operand_name(&self, o: Operand) -> String {
        match o {
            Operand::Meas { meas } => self
                .meas(meas)
                .map_or_else(|| format!("measurement {meas}"), |m| m.config.name.clone()),
            Operand::Trace { trace } => self
                .daemon()
                .and_then(|s| s.traces.iter().find(|t| t.id == trace))
                .map_or_else(|| format!("trace {trace}"), |t| t.edit.name.clone()),
            Operand::Eq { meas, set } => self
                .meas(meas)
                .and_then(|m| m.eq.iter().find(|s| s.id == set))
                .map_or_else(|| format!("EQ {}", set.0), |s| s.body.name.clone()),
        }
    }

    /// The delay operand `o`'s phase is referred to, seconds: a live measurement's applied
    /// delay, a stored trace's delay at capture; `None` for a curve without one.
    pub fn operand_delay(&self, o: Operand) -> Option<f64> {
        match o {
            Operand::Meas { meas } => self.delay(meas).map(|d| d.applied.0),
            Operand::Trace { trace } => self
                .daemon()?
                .traces
                .iter()
                .find(|t| t.id == trace)
                .map(|t| t.delay.0),
            // A filter shares no arrival with a curve: it is applied, not aligned.
            Operand::Eq { .. } => None,
        }
    }

    /// What a math trace can combine: the live measurements and the stored traces.
    /// What a math trace can combine; `owner`'s live curve and traces first.
    pub(in crate::state) fn math_candidates(
        &self,
        owner: Option<ac2_proto::model::TraceOwner>,
    ) -> Vec<crate::math_dialog::Candidate> {
        crate::math_dialog::Candidate::all(&self.measurements(), &self.trace_list(), owner)
    }
}

/// How a measurement louder than the max level says so: its name, its top, the max, the fix.
type AboveMax = fn(&str, f64, Dbfs, ac2_scene::stim_rows::BurstFix) -> String;

/// A dynamics or level-steps measurement louder than the max level is made all the
/// same, kept for the run the ceiling is raised for; this says so when it is made, as its
/// run would refuse it.
fn above_ceiling(config: &ac2_proto::model::MeasConfig, ceiling: Option<Dbfs>) -> Option<String> {
    let (top, text): (f64, AboveMax) = match &config.kind {
        MeasKind::Dynamics { config: d } => (
            d.bursts.iter().map(|b| b.0).reduce(f64::max)?,
            ac2_scene::stim_rows::burst_above_max,
        ),
        MeasKind::LevelSteps { config: d } => {
            (d.highest()?.0, ac2_scene::stim_rows::steps_above_max)
        }
        _ => return None,
    };
    let c = ceiling?;
    (top > c.0).then(|| {
        text(
            &config.name,
            top,
            c,
            ac2_scene::stim_rows::BurstFix::RaiseMax,
        )
    })
}
