//! Display edits the operator makes while comparing curves: display offsets in steps,
//! showing / hiding and deleting (after a confirmation)
//! the selected measurement or stored trace, and which pane a selection brings up. No
//! measured value changes: an offset is drawn, never applied to the stored columns.

use ac2_proto::Command;
use ac2_proto::model::{
    MeasKind, Measurement, Operand, OwnedTraces, TraceKind, TraceMeta, TraceOwner,
};
use ac2_proto::units::{Db, MeasId, TraceId};
use ac2_scene::format;

use super::{AppState, Overlay, PaneKind, trace_label};
use crate::conn::Request;

/// What the toast of a measurement just hidden goes on with.
pub(crate) const KEEPS_MEASURING: &str = ": it keeps measuring";

/// The calls of a Shift+A not yet answered, and what the answers said.
#[derive(Debug)]
pub(super) struct GroupShown {
    /// The group's name.
    name: String,
    /// "hidden" or "shown".
    verb: &'static str,
    /// The calls' words, one per call not answered.
    waiting: Vec<String>,
    done: usize,
    /// Each refusal: the call's words and the daemon's.
    refused: Vec<String>,
    /// Each call no answer came to, likewise.
    unconfirmed: Vec<String>,
}

/// What a delete confirmation would delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteTarget {
    Trace(TraceId),
    Meas(MeasId),
    /// An EQ set, from its curve's row: the set goes, its curve and predictions with it.
    EqSet {
        meas: MeasId,
        set: ac2_proto::units::EqSetId,
    },
    /// Nothing: the window says why the selection cannot go (a math trace computes from
    /// it) and only closes.
    Refused,
}

/// The confirmation before the selected measurement or stored trace is deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletePrompt {
    pub target: DeleteTarget,
    /// How toasts name it: `slot 1 (Main L S1)`, `TF 2`.
    pub label: String,
    pub confirm: ac2_scene::trace_list::DeleteConfirm,
}

/// What a question's answer acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoicePurpose {
    /// Deleting measurement `meas` that owns stored traces or math traces: keep, delete, cancel
    /// ([`ac2_scene::meas_list::KEEP`] …).
    DeleteOwned { meas: MeasId },
    /// Filing a stored trace (or a math trace) under the owner of the answer picked.
    Move(MoveWhat),
    /// Unsaved changes before `then` replaces them (New, Open, Quit): Save / Discard /
    /// Cancel ([`ac2_scene::sessions::unsaved_question`]).
    Unsaved {
        then: Vec<crate::sessions::SessionStep>,
    },
    /// Save as onto another existing session: Replace runs `rest` (the save, overwriting).
    Replace {
        rest: Vec<crate::sessions::SessionStep>,
    },
    /// A session of another format version: import its traces.
    Salvage { from: crate::sessions::Source },
    /// Deleting the daemon's saved session `name`: Delete / Cancel.
    DeleteSession { name: String },
    /// The Spatial walk window: the first answer is *New walk…*, then `walks` in order,
    /// each opening its pane.
    Walks {
        walks: Vec<ac2_proto::units::WalkId>,
    },
    /// Which of a walk's points to redo (`redo`) or skip: each answer is the points in
    /// `sets` at its place (the whole step first, then each point with its mic).
    WalkPoints {
        walk: ac2_proto::units::WalkId,
        redo: bool,
        sets: Vec<Vec<u16>>,
    },
    /// *Fit simulation to walk* on a plan with several speakers: the answer is the one in
    /// `sources` the walk was measured from.
    SimSource {
        walk: ac2_proto::units::WalkId,
        sources: Vec<String>,
    },
    /// Arming a run of dynamics measurement `meas`, which has runs: the first answer adapts
    /// the rests, each next one replays the rests of the run in `runs` at its place.
    DynamicsRests { meas: MeasId, runs: Vec<TraceId> },
    /// New measurement: the answer is a kind, in [`ac2_scene::new_meas::NewKind::ALL`]'s
    /// order; its form opens.
    NewMeasurement,
    /// A target curve: the answer is in [`ac2_scene::target_curve::TargetChoice::ALL`]'s
    /// order; a file prompt, a dialog, or (flat) the curve itself follows.
    Target,
    /// C's tick list over graph pane `pane`: each answer is a measurement in `rows` (the
    /// lead first) whose group the pane draws or not; taking one ticks or unticks it and
    /// the list stays.
    Compare {
        pane: super::PaneId,
        rows: Vec<MeasId>,
    },
}

/// What "Move to measurement…" moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveWhat {
    Trace(TraceId),
    Math(MeasId),
}

/// A question with a few answers, keyboard-driven.
#[derive(Clone, Debug, PartialEq)]
pub struct ChoicePrompt {
    pub purpose: ChoicePurpose,
    /// How toasts name what it acts on.
    pub label: String,
    pub title: String,
    pub lines: Vec<String>,
    pub choices: Vec<ac2_scene::meas_list::Choice>,
    /// Where each answer files it (Move only).
    pub owners: Vec<TraceOwner>,
    /// The answer Enter takes.
    pub index: usize,
    pub hint: String,
}

/// What the offset keys change. Made per key press and dropped at once: boxing the larger
/// variant buys nothing.
#[allow(clippy::large_enum_variant)]
enum OffsetTarget {
    Trace(TraceMeta),
    Live(Measurement),
}

/// `+3.0 dB`, `no offset`.
fn offset_words(v: f64) -> String {
    if v == 0.0 {
        "no offset".to_owned()
    } else {
        format!("offset {}", format::db_readout(v))
    }
}

/// A step in whole tenths of a dB: repeated steps never accumulate float error.
fn tenths(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The pane a stored trace of this kind is drawn in first.
pub(super) fn home_pane(kind: TraceKind) -> PaneKind {
    match kind {
        TraceKind::Spectrum { .. } | TraceKind::Rta { .. } => PaneKind::Spectrum,
        TraceKind::Sweep | TraceKind::LevelSteps => PaneKind::Distortion,
        _ => PaneKind::Transfer,
    }
}

impl AppState {
    // ----- display offsets ---------------------------------------------------------------

    /// The selected stored trace when the focused pane draws it (any kind: every curve
    /// takes an offset), else the live curve of the focused pane the keys act on
    /// ([`Self::focused_live`]), on a sweep pane the run it shows (a sweep's result is a
    /// stored run, never live). A locked trace refuses, saying so.
    fn offset_target(&mut self) -> Option<OffsetTarget> {
        if let Some(t) = self.focused_trace().or_else(|| self.pane_run()).cloned() {
            if t.edit.locked {
                self.warn(format!("{} is locked: its offset stays", trace_label(&t)));
                return None;
            }
            return Some(OffsetTarget::Trace(t));
        }
        let focus = self.layout.focus_kind();
        let live = matches!(focus, PaneKind::Transfer | PaneKind::Spectrum)
            .then(|| self.focused_live().cloned())
            .flatten();
        match live {
            Some(m) => Some(OffsetTarget::Live(m)),
            None => {
                let how = self
                    .keys
                    .label(
                        crate::keys::CommandId::NextTrace,
                        crate::keys::Scope::Global,
                    )
                    .map_or_else(
                        || "select one of its stored traces with a click".to_owned(),
                        |v| format!("select one of its stored traces with {v} or a click"),
                    );
                self.warn(format!("this pane shows no live curve to offset ({how})"));
                None
            }
        }
    }

    /// Alt+↑/↓ (±1 dB), Alt+Shift+↑/↓ (±3 dB), Alt+Home (`None`: back to 0 dB).
    pub(super) fn step_offset(&mut self, step: Option<f64>, out: &mut Vec<Request>) {
        let Some(target) = self.offset_target() else {
            return;
        };
        let new = |v: f64| step.map_or(0.0, |d| tenths(v + d));
        match target {
            OffsetTarget::Trace(t) => {
                let mut edit = t.edit.clone();
                edit.offset = Db(new(edit.offset.0));
                let what = format!("{}: {}", trace_label(&t), offset_words(edit.offset.0));
                self.call(out, Command::TraceUpdate { trace: t.id, edit }, what);
            }
            OffsetTarget::Live(m) => {
                // On what was last asked: a step pressed again before the reply steps on.
                let at = self.meas_asked(m.id).map_or(m.offset, |a| a.offset);
                let v = new(at.0);
                self.set_live_offset(m.id, v, out);
            }
        }
    }

    /// J: the typed offset of the same target as the steps.
    pub(super) fn offset_prompt(&mut self) {
        match self.offset_target() {
            Some(OffsetTarget::Trace(t)) => {
                let text = super::offset_text(t.edit.offset.0);
                self.prompt(super::PromptKind::TraceOffset(t.id), text);
            }
            Some(OffsetTarget::Live(m)) => {
                let text = super::offset_text(m.offset.0);
                self.prompt(super::PromptKind::Offset(m.id), text);
            }
            None => {}
        }
    }

    /// The offset of a live measurement, typed or stepped: the daemon keeps it with the
    /// measurement (display only, the levels it measures stay), clamped to what it takes.
    pub(super) fn set_live_offset(&mut self, id: MeasId, v: f64, out: &mut Vec<Request>) {
        let Some(name) = self.meas(id).map(|m| m.config.name.clone()) else {
            return;
        };
        let max = Measurement::OFFSET_MAX_DB;
        let v = v.clamp(-max, max);
        let what = format!("{name}: {} (display)", offset_words(v));
        self.call(
            out,
            Command::MeasOffset {
                meas: id,
                offset: Db(v),
            },
            what,
        );
    }

    // ----- the selected curve: show / hide, delete ----------------------------------------

    /// A: shows or hides the selected stored trace, else the selected measurement's live
    /// curves in every pane (it keeps measuring). The daemon keeps either.
    pub(super) fn toggle_selected(&mut self, keymap: &crate::keys::Keymap, out: &mut Vec<Request>) {
        if let Some(id) = self.rig.selected_trace.filter(|_| self.keys_on_trace()) {
            self.toggle_shown(id, out);
            return;
        }
        let Some(id) = self.selected_meas().map(|m| m.id) else {
            self.warn(self.select_first("first"));
            return;
        };
        self.toggle_meas_hidden(id, Some(keymap), out);
    }

    /// Shows or hides measurement `id`'s live curves. The daemon keeps the choice with the
    /// measurement: the curves go once its state says so, in every app showing it.
    pub(super) fn toggle_meas_hidden(
        &mut self,
        id: MeasId,
        keymap: Option<&crate::keys::Keymap>,
        out: &mut Vec<Request>,
    ) {
        // On what was last asked: a second A before the daemon's reply undoes the first.
        let Some(m) = self.meas_asked(id) else {
            return;
        };
        let (name, visible) = (m.config.name.clone(), !m.visible);
        let what = if visible {
            format!("{name} shown")
        } else {
            let key = keymap
                .and_then(|k| {
                    k.first_chord(
                        crate::keys::CommandId::ToggleSelected,
                        crate::keys::Scope::Global,
                    )
                })
                .map_or_else(|| "its dot".to_owned(), |c| c.label());
            format!("{name} hidden{KEEPS_MEASURING} · {key} shows it")
        };
        self.call(
            out,
            Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas: id, visible }),
            what,
        );
    }

    /// Shift+A: hides the selected measurement's whole group — its live curve, its stored
    /// stored traces and the math traces made on it — or, when all of it is hidden, shows it
    /// again. With a trace selected, its group.
    pub(super) fn toggle_group_shown(&mut self, out: &mut Vec<Request>) {
        let Some(group) = self.selected_group() else {
            self.warn(self.select_first("first"));
            return;
        };
        let ms = self.measurements();
        let traces: Vec<TraceMeta> = self
            .stored_traces()
            .into_iter()
            .filter(|t| ac2_scene::meas_list::group_of(t, &ms) == group)
            .cloned()
            .collect();
        let live: Vec<(MeasId, bool, String)> = ms
            .iter()
            .filter(|m| match &m.config.kind {
                MeasKind::Math { config } => config.owner == group,
                _ => group == TraceOwner::Meas { meas: m.id },
            })
            .map(|m| (m.id, m.visible, m.config.name.clone()))
            .collect();
        let name = match group {
            TraceOwner::Meas { meas } => self
                .meas(meas)
                .map_or_else(|| "the group".to_owned(), |m| m.config.name.clone()),
            TraceOwner::Imported => "Imported".to_owned(),
        };
        let any_shown =
            traces.iter().any(|t| t.edit.visible) || live.iter().any(|(_, visible, _)| *visible);
        let verb = if any_shown { "hidden" } else { "shown" };
        let mut calls = Vec::new();
        for (meas, _, live_name) in live.into_iter().filter(|(_, v, _)| *v == any_shown) {
            calls.push(Request::Call {
                what: format!("{live_name} {verb}"),
                cmd: Command::MeasVisible(ac2_proto::MeasVisibleArgs {
                    meas,
                    visible: !any_shown,
                }),
            });
        }
        for t in traces.into_iter().filter(|t| t.edit.visible == any_shown) {
            let mut edit = t.edit.clone();
            edit.visible = !any_shown;
            calls.push(Request::Call {
                what: format!("{} {verb}", t.edit.name),
                cmd: Command::TraceUpdate { trace: t.id, edit },
            });
        }
        // A viewer's calls are refused before they go, with one message of their own.
        if self.view_only() {
            out.extend(calls);
            return;
        }
        // One message for the group: this one now, and once every call is answered, one
        // more only when some were refused, saying how many and why.
        self.rig.group_shown = (!calls.is_empty()).then(|| GroupShown {
            name: name.clone(),
            verb,
            waiting: calls
                .iter()
                .filter_map(|c| match c {
                    Request::Call { what, .. } => Some(what.clone()),
                    _ => None,
                })
                .collect(),
            done: 0,
            refused: Vec::new(),
            unconfirmed: Vec::new(),
        });
        out.extend(calls);
        self.toast(if any_shown {
            format!("{name} and everything under it hidden (it keeps measuring)")
        } else {
            format!("{name} and everything under it shown")
        });
    }

    /// The answer to call `what`, when it is one of the last Shift+A's: counted, and said
    /// with the others once all are answered. Returns whether it was one.
    pub(super) fn group_shown_answered(&mut self, said: &str, result: &Result<(), String>) -> bool {
        let Some(g) = self.rig.group_shown.as_mut() else {
            return false;
        };
        let of_this = |w: &String| crate::conn::words::said_of(said, w, g.verb);
        let Some(i) = g.waiting.iter().position(of_this) else {
            return false;
        };
        let what = g.waiting.remove(i);
        match result {
            Ok(()) => g.done += 1,
            Err(e) => {
                // "could not hide <name>": the row's words without what it did not become.
                let row = what.strip_suffix(g.verb).map_or(&*what, str::trim_end);
                let missed = if crate::conn::words::unconfirmed(said) {
                    &mut g.unconfirmed
                } else {
                    &mut g.refused
                };
                missed.push(format!("{row}: {e}"));
            }
        }
        if g.waiting.is_empty()
            && let Some(g) = self.rig.group_shown.take()
            && !(g.refused.is_empty() && g.unconfirmed.is_empty())
        {
            let n = g.done + g.refused.len() + g.unconfirmed.len();
            let not = if g.verb == "hidden" { "hide" } else { "show" };
            let mut text = format!("{}: {} of {n} {}", g.name, g.done, g.verb);
            if !g.refused.is_empty() {
                let (k, which) = (g.refused.len(), g.refused.join("; "));
                text += &format!("; {k} refused — could not {not} {which}");
            }
            if !g.unconfirmed.is_empty() {
                let (k, which) = (g.unconfirmed.len(), g.unconfirmed.join("; "));
                text += &format!("; {k} not confirmed — {which}");
            }
            self.fault(text);
        }
        true
    }
    /// "Move to measurement…": asks where the selected stored trace (or math trace) is
    /// filed: under another measurement, or in the imported group.
    pub(super) fn ask_move(&mut self) {
        let (what, label, current) =
            if let Some(t) = self.selected_trace_meta().filter(|_| self.keys_on_trace()) {
                (MoveWhat::Trace(t.id), t.edit.name.clone(), t.edit.owner)
            } else if let Some(m) = self.selected_meas() {
                match &m.config.kind {
                    MeasKind::Math { config } => {
                        (MoveWhat::Math(m.id), m.config.name.clone(), config.owner)
                    }
                    _ => {
                        self.warn(
                            "select a stored trace or a math trace to move (a measurement is a \
                         group of its own)",
                        );
                        return;
                    }
                }
            } else {
                self.warn(self.select_first("first"));
                return;
            };
        let ms = self.measurements();
        let q = ac2_scene::meas_list::move_choices(&label, current, &ms);
        let index = q.default;
        self.overlay = Overlay::Choose(Box::new(ChoicePrompt {
            purpose: ChoicePurpose::Move(what),
            label,
            title: q.title,
            lines: q.lines,
            choices: q.choices,
            owners: q.owners,
            index,
            hint: q.hint,
        }));
    }

    /// What the list calls `owner`'s group.
    pub(super) fn group_name(&self, owner: TraceOwner) -> String {
        match owner {
            TraceOwner::Meas { meas } => self
                .meas(meas)
                .map_or_else(|| format!("measurement {meas}"), |m| m.config.name.clone()),
            TraceOwner::Imported => "Imported".to_owned(),
        }
    }

    /// The answer to the open question (`None`: cancel).
    pub(super) fn choose(&mut self, pick: Option<usize>, out: &mut Vec<Request>) {
        let Overlay::Choose(c) = &self.overlay else {
            return;
        };
        let c = c.as_ref().clone();
        let Some(i) = pick else {
            self.overlay = Overlay::None;
            return;
        };
        if let Some(why) = c.choices.get(i).and_then(|x| x.blocked.clone()) {
            self.warn(format!("not possible: {why}"));
            return;
        }
        self.overlay = Overlay::None;
        match c.purpose {
            ChoicePurpose::Compare { .. } => self.compare_pick(c, i, out),
            ChoicePurpose::NewMeasurement => self.new_measurement_pick(i, out),
            ChoicePurpose::DynamicsRests { meas, runs } => {
                self.dynamics_rests_pick(meas, &runs, i, out);
            }
            ChoicePurpose::Target => self.target_pick(i, out),
            ChoicePurpose::Walks { walks } => self.walks_pick(&walks, i),
            ChoicePurpose::SimSource { walk, mut sources } => {
                if i < sources.len() {
                    self.sim_fit_from(walk, sources.swap_remove(i), out);
                }
            }
            ChoicePurpose::WalkPoints { walk, redo, sets } => {
                if let Some(points) = sets.get(i) {
                    self.walk_point_sets(walk, points, redo, out);
                }
            }
            p @ (ChoicePurpose::Unsaved { .. }
            | ChoicePurpose::Replace { .. }
            | ChoicePurpose::Salvage { .. }
            | ChoicePurpose::DeleteSession { .. }) => self.session_answer(p, i, out),
            ChoicePurpose::DeleteOwned { meas } => {
                let traces = match i {
                    ac2_scene::meas_list::KEEP => OwnedTraces::Keep,
                    ac2_scene::meas_list::DELETE => OwnedTraces::Delete,
                    _ => return,
                };
                let mut what = match traces {
                    OwnedTraces::Keep => {
                        format!("{} deleted; its traces are under Imported", c.label)
                    }
                    OwnedTraces::Delete => format!("{} deleted with its traces", c.label),
                };
                self.stimulus_with_deleted(meas, &mut what, out);
                self.call(out, Command::MeasDelete { meas, traces }, what);
            }
            ChoicePurpose::Move(what) => {
                let Some(owner) = c.owners.get(i).copied() else {
                    return;
                };
                let place = self.group_name(owner);
                self.unfold_to(owner);
                match what {
                    MoveWhat::Trace(id) => {
                        let Ok(t) = self.trace_meta(id) else {
                            return;
                        };
                        let mut edit = t.edit.clone();
                        edit.owner = owner;
                        self.call(
                            out,
                            Command::TraceUpdate { trace: id, edit },
                            format!("{} moved to {place}", c.label),
                        );
                    }
                    MoveWhat::Math(id) => {
                        let Some(mut config) = self.meas(id).map(|m| m.config.clone()) else {
                            return;
                        };
                        if let MeasKind::Math { config: mc } = &mut config.kind {
                            mc.owner = owner;
                        }
                        let cmd = self.meas_update(id, config);
                        self.call(out, cmd, format!("{} moved to {place}", c.label));
                    }
                }
            }
        }
    }

    /// Delete / Backspace: asks before the selected stored trace or measurement goes (a
    /// locked trace refuses; a measurement a math trace computes from says so in the
    /// confirmation's place).
    pub(super) fn ask_delete(&mut self) {
        if self.keys_on_trace() {
            self.ask_delete_trace();
            return;
        }
        let Some(m) = self.selected_meas().cloned() else {
            self.warn(self.select_first("first"));
            return;
        };
        let operand = Operand::Meas { meas: m.id };
        let owner = TraceOwner::Meas { meas: m.id };
        let owned: Vec<TraceId> = self
            .stored_traces()
            .iter()
            .filter(|t| t.edit.owner == owner)
            .map(|t| t.id)
            .collect();
        let maths: Vec<&Measurement> = self
            .measurements()
            .into_iter()
            .filter(
                |x| matches!(&x.config.kind, MeasKind::Math { config } if config.owner == owner),
            )
            .collect();
        // Math traces it owns go (or stay) with it; the others refuse as before.
        let outside: Vec<String> = self
            .measurements()
            .iter()
            .filter(|x| matches!(&x.config.kind, MeasKind::Math { config } if config.expr.names(operand) && config.owner != owner))
            .map(|x| x.config.name.clone())
            .collect();
        if outside.is_empty() && (!owned.is_empty() || !maths.is_empty()) {
            // Keep leaves its math traces computing from it: refused if they name it.
            let keep_blocked: Vec<String> = maths
                .iter()
                .filter(|x| matches!(&x.config.kind, MeasKind::Math { config } if config.expr.names(operand)))
                .map(|x| x.config.name.clone())
                .collect();
            // Delete takes its traces: refused if a math trace elsewhere names one.
            let delete_blocked: Vec<String> = self
                .measurements()
                .iter()
                .filter(|x| {
                    matches!(&x.config.kind, MeasKind::Math { config }
                    if config.owner != owner
                        && owned.iter().any(|t| config.expr.names(Operand::Trace { trace: *t })))
                })
                .map(|x| x.config.name.clone())
                .collect();
            let q = ac2_scene::meas_list::delete_choices(
                &m,
                crate::scenes::meas_freshness(self, &m),
                owned.len(),
                maths.len(),
                &keep_blocked,
                &delete_blocked,
            );
            self.overlay = Overlay::Choose(Box::new(ChoicePrompt {
                purpose: ChoicePurpose::DeleteOwned { meas: m.id },
                label: m.config.name.clone(),
                title: q.title,
                lines: q.lines,
                choices: q.choices,
                owners: Vec::new(),
                index: q.default,
                hint: q.hint,
            }));
            return;
        }
        let users = outside;
        let (target, confirm) = if users.is_empty() {
            (
                DeleteTarget::Meas(m.id),
                ac2_scene::meas_list::delete_confirm(&m, crate::scenes::meas_freshness(self, &m)),
            )
        } else {
            (
                DeleteTarget::Refused,
                ac2_scene::meas_list::delete_refused(&m, &users),
            )
        };
        self.overlay = Overlay::Delete(Box::new(DeletePrompt {
            target,
            label: m.config.name.clone(),
            confirm,
        }));
    }

    fn ask_delete_trace(&mut self) {
        let Some(t) = self.selected_trace_meta().cloned() else {
            return;
        };
        let label = trace_label(&t);
        if let ac2_proto::model::TraceSource::Eq { meas, set, .. } = t.source {
            self.ask_delete_eq_set(meas, set);
            return;
        }
        if t.edit.locked {
            self.warn(format!("{label} is locked: it is not deleted"));
            return;
        }
        let Some(row) = self.trace_rows().into_iter().find(|r| r.id == t.id) else {
            return;
        };
        self.overlay = Overlay::Delete(Box::new(DeletePrompt {
            target: DeleteTarget::Trace(t.id),
            label,
            confirm: ac2_scene::trace_list::delete_confirm(&row),
        }));
    }

    /// The delete confirmation's answer: delete, or keep it.
    pub(super) fn delete(&mut self, go: bool, out: &mut Vec<Request>) {
        let Overlay::Delete(p) = &self.overlay else {
            return;
        };
        let (target, label) = (p.target, p.label.clone());
        self.overlay = Overlay::None;
        if !go {
            return;
        }
        match target {
            DeleteTarget::Trace(id) => self.delete_trace(id, label, out),
            DeleteTarget::Meas(meas) => {
                // It owns nothing (else the three-answer question was asked).
                let mut what = format!("{label} deleted");
                self.stimulus_with_deleted(meas, &mut what, out);
                self.call(
                    out,
                    Command::MeasDelete {
                        meas,
                        traces: OwnedTraces::Keep,
                    },
                    what,
                );
            }
            DeleteTarget::EqSet { meas, set } => self.call(
                out,
                Command::MeasEq {
                    meas,
                    edit: ac2_proto::model::EqEdit::Delete { set },
                },
                format!("{label} deleted"),
            ),
            DeleteTarget::Refused => {}
        }
    }

    /// A deleted measurement ends its measuring as a stop does: the last running transfer
    /// measurement takes the stimulus this app holds with it, and the toast `what` says so.
    fn stimulus_with_deleted(&mut self, meas: MeasId, what: &mut String, out: &mut Vec<Request>) {
        if let Some(m) = self.meas(meas).cloned()
            && self.stop_stimulus_with(&m, out)
        {
            what.push_str(super::STIMULUS_STOPPED_TOO);
        }
    }

    /// Deletes stored trace `id`; the selection moves to the next shown trace in the list,
    /// else the one before it, else the live measurement.
    fn delete_trace(&mut self, id: TraceId, label: String, out: &mut Vec<Request>) {
        let list: Vec<(TraceId, bool)> = self
            .trace_list()
            .iter()
            .map(|t| (t.id, t.edit.visible))
            .collect();
        let at = list
            .iter()
            .position(|(x, _)| *x == id)
            .unwrap_or(list.len());
        let next = list[at.min(list.len())..]
            .iter()
            .chain(list[..at.min(list.len())].iter().rev())
            .find(|(x, shown)| *x != id && *shown)
            .map(|(x, _)| *x);
        match next {
            Some(n) => self.select_trace(n),
            None => self.set_selected_trace(None),
        }
        let then = match self.selected_trace_meta() {
            Some(t) => format!(" · {} selected", trace_label(t)),
            None => " · keys act on the live measurement".to_owned(),
        };
        self.call(
            out,
            Command::TraceDelete { trace: id },
            format!("{label} deleted{then}"),
        );
    }
}
