//! The calibrations view (palette "Input setup…" / "Calibrations…"): what each input uses
//! (mic, mic curve, sensitivity calibration), every mic of the mic library with its curves,
//! and every sensitivity calibration. Keyboard-first like the other dialogs:
//!
//! - ↑/↓ move between lines, PageUp / PageDown a page, Home / End to the first / last;
//! - ←/→ on an input steps its mic curve: off → 0° → 90° … (applied at once: the
//!   correction is a display correction, so averages need no reset);
//! - C on an input opens the acoustic calibration dialog ([`crate::acoustic_dialog`]: a
//!   calibrator on the mic), E the electrical one ([`crate::electrical_dialog`]);
//! - N names the mic on an input; I imports a curve file for the focused mic (path);
//!   R renames the focused curve; Delete deletes the focused curve or sensitivity
//!   calibration (pressed twice);
//! - Enter ends a typed edit, and starts one on the electrical uncertainty; Esc closes.
//!
//! Another rig's input in the stream is listed read-only, as the Audio I/O page's remote
//! rows read it: its kind, curve and calibration are that rig's (calibrated on its device,
//! with its mic library), so every key that would change them refuses and says where they
//! are set.
//!
//! Pure data: the lines come from the mirrored state on every call, so the view always
//! shows the daemon's truth; the reducer turns [`CalAction`]s into requests.

use ac2_proto::cal;
use ac2_proto::model::{CalKey, CurveChoice, InputKind, InputSetup, LineCalKey, MicCurveId, State};

use ac2_proto::units::Db;

use crate::acoustic_dialog::AcousticDialog;
use crate::electrical_dialog::ElectricalDialog;
use crate::focus_line::{LINE_WENT, LineFocus};
use crate::line_dialog::LineDialog;

/// One line of the view.
#[derive(Clone, Debug, PartialEq)]
pub enum CalLine {
    /// An input: the stream's, or one with a mic name.
    Input(u16),
    /// A curve of the mic library.
    Curve(MicCurveId),
    /// A sensitivity calibration.
    Sensitivity(CalKey),
    /// A line calibration.
    Line(LineCalKey),
    /// The uncertainty this app states with an electrical calibration.
    Uncertainty,
}

/// The lines of `s`: inputs (the open stream's captured inputs, remote ones included, and
/// every input with a mic name; no output opened as a source), then the mic library curve by curve, then the sensitivity
/// calibrations, last this app's electrical uncertainty.
pub fn lines(s: &State) -> Vec<CalLine> {
    let mut inputs: Vec<u16> = s
        .inputs
        .iter()
        .filter(|i| i.mic().is_some())
        .map(|i| i.channel)
        .collect();
    if let Some(o) = &s.stream.open {
        inputs.extend(o.config.input_channels.iter().copied());
    }
    inputs.sort_unstable();
    inputs.dedup();
    if let Some(o) = &s.stream.open {
        inputs = crate::state::stream_order(&o.config, &inputs);
    }
    // An output opened as a source carries what the rig sends, not a mic or line: it has
    // no mic, curve or sensitivity to set.
    let names = ac2_scene::remote_inputs::StreamInputNames::of(s);
    inputs.retain(|c| !names.is_output_source(*c));
    let mut v: Vec<CalLine> = inputs.into_iter().map(CalLine::Input).collect();
    for m in &s.mics {
        v.extend(m.curves.iter().map(|c| {
            CalLine::Curve(MicCurveId {
                mic: m.name.clone(),
                label: c.label.clone(),
            })
        }));
    }
    v.extend(
        s.calibrations
            .iter()
            .map(|e| CalLine::Sensitivity(e.key.clone())),
    );
    v.extend(
        s.line_calibrations
            .iter()
            .map(|e| CalLine::Line(e.key.clone())),
    );
    v.push(CalLine::Uncertainty);
    v
}

/// What is being typed.
#[derive(Clone, Debug, PartialEq)]
pub enum EditKind {
    /// The mic name of an input.
    MicName(u16),
    /// The path of a curve file to import for `mic` (setting `input`'s mic when given).
    ImportPath { mic: String, input: Option<u16> },
    /// A new label for a curve.
    Rename(MicCurveId),
    /// The electrical uncertainty.
    Uncertainty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalEdit {
    pub kind: EditKind,
    pub text: String,
}

/// What the reducer does for the view.
#[derive(Clone, Debug, PartialEq)]
pub enum CalAction {
    /// `stream.inputs` with this row.
    Inputs(InputSetup, String),
    /// Read the file and `cal.curve_import` it.
    Import {
        path: std::path::PathBuf,
        mic: String,
        input: Option<u16>,
    },
    /// The uncertainty of this app's next electrical calibrations.
    Uncertainty(Db),
    /// `cal.curve_rename`.
    Rename(MicCurveId, String),
    /// `cal.curve_delete`.
    DeleteCurve(MicCurveId),
    /// `cal.delete` of a sensitivity calibration.
    DeleteSensitivity(CalKey),
    /// `cal.delete` of a line calibration.
    DeleteLine(LineCalKey),
    /// `cal.spl` or `cal.spl_electrical` from a calibration dialog; the reply comes back by
    /// `what`.
    Calibrate(Box<ac2_proto::Command>, String),
}

/// The view's own state: focus, a typed edit, a pending deletion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalView {
    /// The focused line, by what it is: the lines follow the daemon's state, which another
    /// client's calibration or deletion changes at any time.
    pub focus: LineFocus<CalLine>,
    pub edit: Option<CalEdit>,
    /// The line Delete was pressed on once; a second press on that same line deletes.
    pub confirm: Option<CalLine>,
    pub notice: Option<String>,
    pub error: Option<String>,
    /// The electrical calibration dialog, over the view.
    pub electrical: Option<ElectricalDialog>,
    /// The acoustic calibration dialog, over the view.
    pub acoustic: Option<AcousticDialog>,
    /// The line calibration dialog, over the view.
    pub line: Option<LineDialog>,
}

fn input_no(c: u16) -> u32 {
    u32::from(c) + 1
}

/// The name of the rig a remote stream channel's input is on; `None` when the stream does
/// not carry the channel (no rig is known for it).
fn rig_of(s: &State, i: &cal::StreamInput<'_>) -> Option<String> {
    i.remote()
        .map(|r| ac2_scene::between_rigs::rig_name(&s.remote, r))
}

/// Why nothing on remote stream channel `i` is changed here: it is set on its rig, or it is
/// not in the stream at all.
fn remote_refusal(s: &State, i: &cal::StreamInput<'_>) -> String {
    rig_of(s, i).map_or_else(
        || ac2_scene::remote_inputs::NOT_IN_STREAM.to_owned(),
        |rig| ac2_scene::remote_inputs::set_on(&rig),
    )
}

impl CalView {
    /// Opened with `focus` on the input `on` (when listed), else on the first line.
    pub fn new(s: &State, on: Option<u16>) -> Self {
        let mut focus = LineFocus::default();
        if let Some(c) = on {
            focus.set(&lines(s), CalLine::Input(c));
        }
        Self {
            focus,
            ..Self::default()
        }
    }

    /// The focused line as listed in `s`.
    pub fn focused(&self, s: &State) -> Option<CalLine> {
        self.focus.focused(&lines(s))
    }

    /// Follows the lines of `s` after each message ([`LineFocus::settle`]).
    pub fn settle(&mut self, s: &State, drawn: bool) {
        self.focus.settle(lines(s), drawn);
    }

    /// ←/→ or Delete in the pass the focused line went in ([`LineFocus::landed`]): they
    /// change or delete what the line stands for, and the line now focused is not the one
    /// the key was pressed on. The keys that open a prompt or a dialog go on: it names the
    /// line before anything is sent.
    fn held(&mut self) -> bool {
        let held = self.focus.landed();
        if held {
            self.clear();
            self.notice = Some(LINE_WENT.into());
        }
        held
    }

    fn clear(&mut self) {
        self.confirm = None;
        self.notice = None;
        self.error = None;
    }

    /// Refuses a change on input `c` when it is another rig's: its kind, mic, curve and
    /// calibration are kept by that rig, against that rig's device, and this rig's tables
    /// would never apply to it.
    fn refused_remote(&mut self, s: &State, c: u16) -> bool {
        let i = cal::stream_input(s, c);
        if !i.is_remote() {
            return false;
        }
        self.error = Some(remote_refusal(s, &i));
        true
    }

    /// ↑/↓, wrapping. Ends (drops) a typed edit.
    pub fn move_focus(&mut self, s: &State, d: i32) {
        self.clear();
        self.edit = None;
        self.focus.step(&lines(s), d, true);
    }

    /// Moves the focus `d` lines without wrapping (PageUp / PageDown, Home / End).
    pub fn jump_focus(&mut self, s: &State, d: i32) {
        self.clear();
        self.edit = None;
        self.focus.step(&lines(s), d, false);
    }

    /// ←/→ on an input: its next curve (off, then the mic's curves in import order).
    pub fn step_curve(&mut self, s: &State, forward: bool) -> Option<CalAction> {
        if self.held() {
            return None;
        }
        self.clear();
        let Some(CalLine::Input(c)) = self.focused(s) else {
            self.notice = Some("←/→ choose the mic curve on an input line".into());
            return None;
        };
        if self.refused_remote(s, c) {
            return None;
        }
        let mut row = cal::input_setup(&s.inputs, c);
        let Some(mic) = row.mic().map(str::to_owned) else {
            self.notice = Some(ac2_scene::cal_notice::no_mic_for_curve(c));
            return None;
        };
        cal::settle(&mut row, &s.mics);
        row.set_curve(cal::step(&row.curve(), cal::mic(&s.mics, &mic), forward));
        let choice = row.curve();
        let label = match &choice {
            CurveChoice::Curve { label } => Some(label.as_str()),
            _ => None,
        };
        let what = ac2_scene::cal_notice::curve_stepped(c, &mic, label);
        Some(CalAction::Inputs(row, what))
    }

    /// N on an input: types its mic name.
    pub fn start_mic_name(&mut self, s: &State) -> bool {
        self.clear();
        let Some(CalLine::Input(c)) = self.focused(s) else {
            self.notice = Some("N names the mic on an input line".into());
            return false;
        };
        if self.refused_remote(s, c) {
            return false;
        }
        self.edit = Some(CalEdit {
            kind: EditKind::MicName(c),
            text: cal::input_setup(&s.inputs, c)
                .mic()
                .unwrap_or_default()
                .to_owned(),
        });
        true
    }

    /// I: types the path of a curve file for the focused mic.
    pub fn start_import(&mut self, s: &State) -> bool {
        self.clear();
        let (mic, input) = match self.focused(s) {
            Some(CalLine::Input(c)) if self.refused_remote(s, c) => return false,
            Some(CalLine::Input(c)) => (
                cal::input_setup(&s.inputs, c).mic().map(str::to_owned),
                Some(c),
            ),
            Some(CalLine::Curve(id)) => (Some(id.mic), None),
            Some(CalLine::Sensitivity(k)) => (Some(k.mic), None),
            Some(CalLine::Line(_) | CalLine::Uncertainty) | None => (None, None),
        };
        let Some(mic) = mic else {
            self.notice = Some("name the mic first (N), then I imports its curve".into());
            return false;
        };
        self.edit = Some(CalEdit {
            kind: EditKind::ImportPath { mic, input },
            text: String::new(),
        });
        true
    }

    /// Enter on the electrical uncertainty: types it, from the one set.
    pub fn start_uncertainty(&mut self, s: &State, now: Db) {
        if self.focused(s) != Some(CalLine::Uncertainty) {
            return;
        }
        self.clear();
        self.edit = Some(CalEdit {
            kind: EditKind::Uncertainty,
            text: now.0.to_string(),
        });
    }

    /// Typing goes to a typed edit or a calibration dialog.
    pub fn typing(&self) -> bool {
        self.edit.is_some()
            || self.electrical.is_some()
            || self.acoustic.is_some()
            || self.line.is_some()
    }

    /// Closes an open calibration dialog (Esc); `false` when none was open.
    pub fn close_dialog(&mut self) -> bool {
        self.electrical.take().is_some()
            || self.acoustic.take().is_some()
            || self.line.take().is_some()
    }

    /// C on an input of the open stream: the acoustic calibration dialog (the mic named
    /// there, or typed in it).
    pub fn start_acoustic(&mut self, s: &State) -> bool {
        self.clear();
        let Some(CalLine::Input(c)) = self.focused(s) else {
            self.notice = Some("C calibrates an input with a calibrator: on an input line".into());
            return false;
        };
        if self.refused_remote(s, c) {
            return false;
        }
        let captured = s
            .stream
            .open
            .as_ref()
            .is_some_and(|o| o.config.input_channels.contains(&c));
        if !captured {
            self.notice = Some(ac2_scene::cal_notice::not_captured(c));
            return false;
        }
        self.acoustic = Some(AcousticDialog::new(s, c));
        true
    }

    /// E on an input of the open stream: the electrical calibration dialog of a named mic,
    /// the line calibration dialog of a line input. A digital input has nothing to
    /// calibrate: its reference is the word's full scale.
    pub fn start_electrical(&mut self, s: &State) -> bool {
        self.clear();
        let Some(CalLine::Input(c)) = self.focused(s) else {
            self.notice = Some("E calibrates an input electrically: on an input line".into());
            return false;
        };
        if self.refused_remote(s, c) {
            return false;
        }
        let captured = s
            .stream
            .open
            .as_ref()
            .is_some_and(|o| o.config.input_channels.contains(&c));
        if !captured {
            self.notice = Some(ac2_scene::cal_notice::not_captured(c));
            return false;
        }
        let setup = cal::input_setup(&s.inputs, c);
        match &setup.kind {
            InputKind::Line => {
                self.line = Some(LineDialog::new(c));
                return true;
            }
            InputKind::Digital => {
                self.notice = Some(ac2_scene::cal_notice::digital_not_calibrated(c));
                return false;
            }
            InputKind::Mic { .. } => {}
        }
        let Some(mic) = setup.mic().map(str::to_owned) else {
            self.notice = Some(ac2_scene::cal_notice::no_mic_for_electrical(c));
            return false;
        };
        self.electrical = Some(ElectricalDialog::new(s, c, &mic));
        true
    }

    /// A command's reply: the electrical dialog's own closes it on success and says what
    /// to do next.
    pub fn reply(&mut self, what: &str, result: &Result<(), String>) {
        if let Some(d) = &mut self.acoustic
            && d.reply(what, result)
        {
            let after = ac2_scene::cal::acoustic_after();
            self.notice = Some(ac2_scene::cal_notice::stored(what, after));
            self.acoustic = None;
        }
        if let Some(d) = &mut self.line
            && d.reply(what, result)
        {
            let after = ac2_scene::cal::line_after();
            self.notice = Some(ac2_scene::cal_notice::stored(what, after));
            self.line = None;
        }
        let Some(d) = &mut self.electrical else {
            return;
        };
        if d.reply(what, result) {
            let after = ac2_scene::cal::electrical_after(d.connection);
            self.notice = Some(ac2_scene::cal_notice::stored(what, after));
            self.electrical = None;
        }
    }

    /// R on a curve: types its new label.
    pub fn start_rename(&mut self, s: &State) -> bool {
        self.clear();
        let Some(CalLine::Curve(id)) = self.focused(s) else {
            self.notice = Some("R renames the curve on a curve line".into());
            return false;
        };
        self.edit = Some(CalEdit {
            text: id.label.clone(),
            kind: EditKind::Rename(id),
        });
        true
    }

    /// Delete: asks on the first press, deletes on the second.
    pub fn delete(&mut self, s: &State) -> Option<CalAction> {
        if self.held() {
            return None;
        }
        let line = self.focused(s);
        let what = match &line {
            Some(CalLine::Curve(id)) => ac2_scene::cal_notice::delete_curve(&id.mic, &id.label),
            Some(CalLine::Sensitivity(k)) => {
                ac2_scene::cal_notice::delete_sensitivity(&k.mic, k.channel, &k.device.0)
            }
            Some(CalLine::Line(k)) => ac2_scene::cal_notice::delete_line(k.channel, &k.device.0),
            _ => {
                self.clear();
                self.notice = Some("Delete removes a curve or a calibration".into());
                return None;
            }
        };
        if self.confirm != line {
            self.clear();
            self.confirm = line;
            self.notice = Some(ac2_scene::cal_notice::delete_again(&what));
            return None;
        }
        self.clear();
        match line {
            Some(CalLine::Curve(id)) => Some(CalAction::DeleteCurve(id)),
            Some(CalLine::Sensitivity(k)) => Some(CalAction::DeleteSensitivity(k)),
            Some(CalLine::Line(k)) => Some(CalAction::DeleteLine(k)),
            _ => None,
        }
    }

    pub fn type_text(&mut self, t: &str) {
        if let Some(d) = &mut self.acoustic {
            d.type_text(t);
        } else if let Some(d) = &mut self.electrical {
            d.type_text(t);
        } else if let Some(d) = &mut self.line {
            d.type_text(t);
        } else if let Some(e) = &mut self.edit {
            e.text.extend(t.chars().filter(|c| !c.is_control()));
            self.error = None;
        }
    }

    pub fn backspace(&mut self) {
        if let Some(d) = &mut self.acoustic {
            d.backspace();
        } else if let Some(d) = &mut self.electrical {
            d.backspace();
        } else if let Some(d) = &mut self.line {
            d.backspace();
        } else if let Some(e) = &mut self.edit {
            e.text.pop();
        }
    }

    /// Enter: the typed edit's action, or why not (the edit stays open).
    pub fn finish(&mut self, s: &State) -> Option<CalAction> {
        let e = self.edit.as_ref()?;
        let text = e.text.trim().to_owned();
        let r = match &e.kind {
            EditKind::MicName(c) if cal::stream_input(s, *c).is_remote() => {
                Err(remote_refusal(s, &cal::stream_input(s, *c)))
            }
            EditKind::MicName(c) => {
                let mut row = cal::input_setup(&s.inputs, *c);
                let mic = (!text.is_empty()).then(|| text.clone());
                if let Some(m) = &mic
                    && let Err(err) = cal::check_mic_name(m)
                {
                    Err(err)
                } else {
                    row.set_mic(mic);
                    let what = match row.mic() {
                        Some(m) => format!("input {}: mic {m}", input_no(*c)),
                        None => format!("input {}: mic name cleared", input_no(*c)),
                    };
                    Ok(CalAction::Inputs(row, what))
                }
            }
            EditKind::ImportPath { mic, input } => {
                if text.is_empty() {
                    Err("type the path of the curve file".to_owned())
                } else {
                    Ok(CalAction::Import {
                        path: std::path::PathBuf::from(&text),
                        mic: mic.clone(),
                        input: *input,
                    })
                }
            }
            EditKind::Rename(id) => {
                cal::check_label(&text).map(|()| CalAction::Rename(id.clone(), text))
            }
            EditKind::Uncertainty => {
                ac2_scene::cal::typed_uncertainty(&text).map(CalAction::Uncertainty)
            }
        };
        match r {
            Ok(a) => {
                self.edit = None;
                self.error = None;
                Some(a)
            }
            Err(err) => {
                self.error = Some(err);
                None
            }
        }
    }

    /// The prompt of the typed edit: `Mic on input 2`, `Curve file for MM1 34804 (path)`.
    pub fn edit_label(&self) -> Option<String> {
        Some(match &self.edit.as_ref()?.kind {
            EditKind::MicName(c) => format!("Mic on input {} (empty clears)", input_no(*c)),
            EditKind::ImportPath { mic, .. } => format!("Curve file for {mic} (path)"),
            EditKind::Rename(id) => format!(
                "New label for {}",
                ac2_scene::cal::curve_name(&id.mic, &id.label)
            ),
            EditKind::Uncertainty => format!("{} (± dB)", ac2_scene::cal::UNCERTAINTY_ROW),
        })
    }
}

/// The rows the view draws, every string from `ac2_scene::cal`.
#[derive(Clone, Debug, PartialEq)]
pub struct LineText {
    pub line: CalLine,
    /// `in 2 · MM1 34804`, `MM1 34804 · 90°`, `MM1 34804 on in 2 of hw:UMC`.
    pub title: String,
    /// The curve state / file details / calibrator.
    pub detail: String,
    /// The sensitivity state (inputs), the inputs using a curve, the calibration's age.
    pub extra: String,
    /// Something to look at: a chosen curve not stored, no curve chosen among several.
    pub warn: bool,
}

/// The text of every line of `s`; `now` and `offset` age the calibrations, `uncertainty` is
/// this app's.
pub fn line_texts(
    s: &State,
    now: ac2_proto::units::WallNs,
    offset: ac2_scene::time::ClockOffset,
    uncertainty: Db,
) -> Vec<LineText> {
    use ac2_proto::cal::CurveUse;
    lines(s)
        .into_iter()
        .map(|line| match &line {
            CalLine::Input(c) if ac2_proto::model::remote_slot(*c).is_some() => {
                remote_line(s, *c, now, offset, line.clone())
            }
            CalLine::Input(c) => {
                let u = cal::state_input_use(s, *c);
                let captured = s
                    .stream
                    .open
                    .as_ref()
                    .is_some_and(|o| o.config.input_channels.contains(c));
                LineText {
                    title: format!(
                        "in {} · {}{}",
                        input_no(*c),
                        u.mic.unwrap_or("no mic name"),
                        if captured {
                            ""
                        } else {
                            " (not in the audio I/O)"
                        }
                    ),
                    detail: ac2_scene::cal::curve_row(&u.curve),
                    extra: ac2_scene::cal::sensitivity_state(&u.sensitivity, now, offset),
                    warn: matches!(
                        u.curve,
                        CurveUse::Missing { .. } | CurveUse::NotChosen { .. }
                    ),
                    line,
                }
            }
            CalLine::Curve(id) => {
                let c = cal::curve(&s.mics, &id.mic, &id.label);
                let users: Vec<String> = s
                    .inputs
                    .iter()
                    .filter(|i| {
                        i.mic() == Some(id.mic.as_str())
                            && i.curve()
                                == (CurveChoice::Curve {
                                    label: id.label.clone(),
                                })
                    })
                    .map(|i| format!("in {}", input_no(i.channel)))
                    .collect();
                LineText {
                    title: ac2_scene::cal::curve_name(&id.mic, &id.label),
                    detail: c.map(ac2_scene::cal::curve_line).unwrap_or_default(),
                    extra: if users.is_empty() {
                        "not in use".into()
                    } else {
                        format!("in use on {}", users.join(", "))
                    },
                    warn: false,
                    line,
                }
            }
            CalLine::Uncertainty => LineText {
                title: ac2_scene::cal::UNCERTAINTY_ROW.to_owned(),
                detail: ac2_scene::cal::uncertainty(uncertainty),
                extra: ac2_scene::cal::UNCERTAINTY_HINT.to_owned(),
                warn: false,
                line,
            },
            CalLine::Line(k) => {
                let e = s.line_calibrations.iter().find(|e| e.key == *k);
                LineText {
                    title: format!("line in {} of {}", input_no(k.channel), k.device.0),
                    detail: e
                        .map(|e| ac2_scene::cal::line_detail(&e.line))
                        .unwrap_or_default(),
                    extra: e
                        .map(|e| {
                            format!(
                                "calibrated {}",
                                ac2_scene::format::ago(ac2_scene::time::age_s(
                                    e.line.calibrated_at,
                                    now,
                                    offset
                                ))
                            )
                        })
                        .unwrap_or_default(),
                    warn: false,
                    line,
                }
            }
            CalLine::Sensitivity(k) => {
                let e = s.calibrations.iter().find(|e| e.key == *k);
                LineText {
                    title: format!("{} on in {} of {}", k.mic, input_no(k.channel), k.device.0),
                    detail: e.map(ac2_scene::cal::method_detail).unwrap_or_default(),
                    extra: e
                        .map(|e| {
                            format!(
                                "calibrated {}",
                                ac2_scene::format::ago(ac2_scene::time::age_s(
                                    e.spl.calibrated_at,
                                    now,
                                    offset
                                ))
                            )
                        })
                        .unwrap_or_default(),
                    warn: false,
                    line,
                }
            }
        })
        .collect()
}

/// A remote input's line, read-only: named as everywhere else (its rig's mic, the rig and
/// that rig's input), what that rig says is on it with its curve, and the calibration that
/// rig applies, in the words this page gives this rig's own inputs.
fn remote_line(
    s: &State,
    c: u16,
    now: ac2_proto::units::WallNs,
    offset: ac2_scene::time::ClockOffset,
    line: CalLine,
) -> LineText {
    use ac2_scene::remote_inputs as words;
    let i = cal::stream_input(s, c);
    let rig = rig_of(s, &i);
    let role = i
        .kind()
        .map(|k| crate::stream_dialog::kind_role(crate::prefs::KindPref::of(k)));
    let curve = i.mic().map(|_| ac2_scene::cal::curve_row(&i.curve));
    let title = match (&rig, i.remote()) {
        (Some(rig), Some(r)) => words::remote_name(rig, r.channel, i.mic()),
        _ => words::StreamInputNames::of(s).name(c),
    };
    let heard = i.heard();
    LineText {
        title,
        detail: words::cal_page_kind(rig.as_deref(), role, curve.as_deref(), heard),
        // Which calibration holds depends on the open device: without one none is in use, and
        // "uncalibrated" would deny one that is stored.
        extra: if heard && s.stream.open.is_some() {
            ac2_scene::cal::readout_state(i.status, i.calibration, now, offset)
        } else {
            ac2_scene::format::NO_VALUE.to_owned()
        },
        warn: false,
        line,
    }
}
