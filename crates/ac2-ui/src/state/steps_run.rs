//! A level-steps run from the app: Space on a Sweep / distortion pane showing a level-steps
//! measurement arms it, Enter plays it, Esc stops (the finished steps are kept). The
//! generator is armed as the daemon's `level_steps.run` needs it: a sine at the first
//! frequency at the highest level, on the measurement's outputs, so the top bar and the
//! ceiling check name the loudest the run plays. The pane's view (curves or table) and its
//! cursor are kept here too, per pane and not saved: the pane kind and its layout are the
//! sweep's.

use crate::state::*;
use ac2_proto::model::{LevelStepsConfig, LevelStepsStatus, TraceOwner};
use ac2_proto::units::LevelStepsId;
use ac2_scene::distortion::StepsLook;
use ac2_scene::missing::Missing;
use ac2_scene::stim_bar::RunStop;

/// A level-steps run armed (or arming): Enter plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct StepsPlan {
    pub meas: MeasId,
    pub name: String,
    pub config: LevelStepsConfig,
}

/// Level-steps runs as this client runs them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepsRunUi {
    pub plan: Option<StepsPlan>,
    /// The run this client started, followed until it is stored or fails.
    pub run: Option<LevelStepsId>,
    /// The last status of that run acted on.
    pub seen: Option<LevelStepsStatus>,
}

/// A level-steps pane's view: curves or table, and the level its cursor is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StepsPane {
    pub look: StepsLook,
    /// dBFS; `None` until the cursor is moved on this pane (it then starts on the highest
    /// level).
    pub cursor: Option<f64>,
}

/// What a stop leaves of a sweep of `levels`.
pub(super) fn sweep_stop(levels: &[Dbfs]) -> RunStop {
    if levels.len() > 1 {
        RunStop::KeepsLevels
    } else {
        RunStop::Discards
    }
}

impl AppState {
    /// What a stop leaves of the run this app plays.
    pub(super) fn run_stop(&self) -> RunStop {
        if self.rig.steps_run.run.is_some() {
            return RunStop::KeepsSteps;
        }
        let sweep = self.daemon().and_then(|s| s.sweep.as_ref());
        sweep
            .filter(|r| self.rig.sweep.run == Some(r.id))
            .map_or(RunStop::Discards, |r| sweep_stop(&r.levels))
    }

    /// What an empty pane says of a run of measurement `id` under way, whoever started it:
    /// it plays, or it has played and is analysed.
    pub fn run_missing(&self, id: MeasId) -> Option<Missing<'static>> {
        let d = self.daemon()?;
        if let Some(r) = d.sweep.as_ref().filter(|r| r.active() && r.meas == id) {
            return Some(match r.status {
                SweepStatus::Analysing => Missing::RunAnalysed,
                _ => Missing::RunPlays,
            });
        }
        let dynamics = d.dynamics.as_ref();
        let steps = d.level_steps.as_ref();
        (dynamics.is_some_and(|r| r.active() && r.meas == id)
            || steps.is_some_and(|r| r.active() && r.meas == id))
        .then_some(Missing::RunPlays)
    }

    /// A sweep, dynamics or level-steps run is set up.
    pub fn run_planned(&self) -> bool {
        self.rig.sweep.plan.is_some()
            || self.rig.dynamics_run.plan.is_some()
            || self.rig.steps_run.plan.is_some()
    }

    /// What Space arms on a dynamics or level-steps pane with nothing set up: the
    /// measurement, its first tone, its loudest level and its outputs. The bar shows it
    /// there before and after a run, as it shows a sweep's.
    pub(super) fn idle_run(&self) -> Option<(&Measurement, Signal, Dbfs, &[u16])> {
        if self.run_planned()
            || self.rig.stimulus.phase != StimPhase::Idle
            || !self.pane_ours(self.layout.focus)
        {
            return None;
        }
        let m = self.acted_meas()?;
        let (freq, level, outputs) = match (&m.config.kind, self.layout.focus_kind()) {
            (MeasKind::Dynamics { config: c }, PaneKind::Dynamics) => {
                let top = c.bursts.iter().map(|b| b.0).reduce(f64::max)?;
                (c.carrier, Dbfs(top), &c.outputs)
            }
            (MeasKind::LevelSteps { config: c }, PaneKind::Distortion) => {
                (*c.frequencies.first()?, c.highest()?, &c.outputs)
            }
            _ => return None,
        };
        let on_bin = false;
        Some((m, Signal::Sine { freq, on_bin }, level, outputs))
    }

    /// The level-steps measurement pane `pane` shows, if that is what it shows.
    pub fn pane_steps_meas(&self, pane: PaneId) -> Option<&Measurement> {
        (self.layout.kind(pane) == PaneKind::Distortion)
            .then(|| self.pane_meas(pane))
            .flatten()
            .filter(|m| matches!(m.config.kind, MeasKind::LevelSteps { .. }))
    }

    /// The focused pane shows a level-steps measurement.
    pub fn steps_focused(&self) -> bool {
        self.pane_steps_meas(self.layout.focus).is_some()
    }

    /// The runs of level-steps measurement `meas` with their data, oldest first.
    fn steps_runs_of(&self, meas: MeasId) -> Vec<&TraceData> {
        let ms = self.measurements();
        let mine = TraceOwner::Meas { meas };
        let mut v: Vec<&TraceData> = self
            .rig
            .traces
            .values()
            .map(|(t, _)| t.as_ref())
            .filter(|t| {
                t.meta.kind == TraceKind::LevelSteps
                    && t.level_steps.is_some()
                    && ac2_scene::meas_list::group_of(&t.meta, &ms) == mine
            })
            .collect();
        v.sort_by_key(|t| t.meta.id);
        v
    }

    /// The run level-steps pane `pane` draws: the selected trace when it is one of its
    /// measurement's runs, else the newest of them.
    pub fn pane_steps(&self, pane: PaneId) -> Option<&TraceData> {
        let m = self.pane_steps_meas(pane)?;
        let runs = self.steps_runs_of(m.id);
        self.rig
            .selected_trace
            .and_then(|id| runs.iter().find(|t| t.meta.id == id).copied())
            .or_else(|| runs.last().copied())
    }

    /// V / Shift+V on a level-steps pane: the next / previous run of its measurement,
    /// selected as a click on its row selects it.
    pub(super) fn cycle_steps(&mut self, d: i32) {
        let pane = self.layout.focus;
        let Some(m) = self.pane_steps_meas(pane) else {
            return;
        };
        let ids: Vec<TraceId> = self.steps_runs_of(m.id).iter().map(|t| t.meta.id).collect();
        if ids.is_empty() {
            let text = self.steps_missing(pane);
            self.warn(text);
            return;
        }
        let cur = self.pane_steps(pane).map(|t| t.meta.id);
        let i = cur
            .and_then(|c| ids.iter().position(|x| *x == c))
            .unwrap_or(0) as i32;
        let id = ids[(i + d).rem_euclid(ids.len() as i32) as usize];
        self.select_trace(id);
        if let Some(t) = self.pane_steps(pane) {
            let name = trace_label(&t.meta);
            self.toast(format!("{name} selected"));
        }
    }

    /// What pane `pane` says without a run of its level-steps measurement.
    pub fn steps_missing(&self, pane: PaneId) -> String {
        if let Some(m) = self.pane_steps_meas(pane)
            && let Some(run) = self.run_missing(m.id)
        {
            return ac2_scene::missing::missing_text(&m.config.name, run, "");
        }
        let key = crate::keys::RESERVED
            .iter()
            .find(|(_, c)| *c == crate::keys::CommandId::StimulusArm)
            .map_or_else(|| "the palette".to_owned(), |(chord, _)| chord.label());
        let name = self
            .pane_steps_meas(pane)
            .map_or("", |m| m.config.name.as_str());
        ac2_scene::distortion::level_steps::missing_text(name, &key)
    }

    /// G / Shift+G on a level-steps pane: curves ↔ table.
    pub(super) fn steps_look_toggle(&mut self) {
        let p = self.steps_panes.entry(self.layout.focus).or_default();
        p.look = p.look.toggled();
    }

    /// ← / → on a level-steps pane: the cursor to the next lower / higher level played;
    /// Shift+T turns it on or off as on every pane.
    pub(super) fn steps_cursor(&mut self, c: CommandId) {
        let pane = self.layout.focus;
        let mut levels: Vec<f64> = self
            .pane_steps(pane)
            .and_then(|t| t.level_steps.as_deref())
            .map(|d| d.info.steps.iter().map(|s| s.level.0).collect())
            .unwrap_or_default();
        levels.sort_by(f64::total_cmp);
        levels.dedup();
        let Some(&top) = levels.last() else {
            return;
        };
        let p = self.steps_panes.entry(pane).or_default();
        p.cursor = match (c, p.cursor) {
            (CommandId::ToggleCursor, Some(_)) => None,
            (CommandId::ToggleCursor, None) => Some(top),
            (_, None) => Some(top),
            (CommandId::CursorLeft, Some(at)) => Some(
                levels
                    .iter()
                    .rev()
                    .copied()
                    .find(|l| *l < at - 1e-9)
                    .unwrap_or(at),
            ),
            (_, Some(at)) => Some(
                levels
                    .iter()
                    .copied()
                    .find(|l| *l > at + 1e-9)
                    .unwrap_or(at),
            ),
        };
    }

    /// A click on a level-steps pane's plot at level `db`: the cursor goes there.
    pub(super) fn steps_cursor_at(&mut self, pane: PaneId, db: f64) {
        self.steps_panes.entry(pane).or_default().cursor = Some(db);
    }

    /// Opens the level-steps dialog (new measurement), or says why it cannot open.
    pub(super) fn open_steps_dialog(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        let Some(o) = self.open_stream().cloned() else {
            self.warn(format!(
                "no audio I/O to play on: {}",
                open_stream_hint(keymap)
            ));
            return;
        };
        if let Some(why) = self.two_input_refusal(true, keymap) {
            self.warn(why);
            return;
        }
        let made = self.daemon().map_or(0, |s| {
            s.measurements
                .iter()
                .filter(|m| matches!(m.config.kind, MeasKind::LevelSteps { .. }))
                .count()
        });
        let f = Form::level_steps(
            Some(&o),
            made,
            &self.stream_input_names(),
            &self.stream_output_names(),
        )
        .play_on(&self.rig.stimulus.outputs);
        let f = self.as_last_used(f);
        self.overlay = Overlay::Form(Box::new(f));
        if self.rig.devices.is_none() {
            out.push(Request::Devices);
        }
    }

    /// Space on a level-steps pane: its measurement armed for a run. One of another rig is
    /// refused: the run plays on the rig shown.
    pub(super) fn space_steps(&mut self, out: &mut Vec<Request>) {
        if self.rig.steps_run.run.is_some()
            || (self.rig.steps_run.plan.is_some() && self.rig.stimulus.phase != StimPhase::Idle)
        {
            return;
        }
        let pane = self.layout.focus;
        if !self.pane_ours(pane) {
            self.warn("this pane shows another rig's measurement: a run plays on the rig shown");
            return;
        }
        let Some(m) = self
            .acted_meas()
            .filter(|m| matches!(m.config.kind, MeasKind::LevelSteps { .. }))
            .cloned()
        else {
            return;
        };
        if !self.connected() {
            self.warn("not connected");
            return;
        }
        if self.daemon().is_some_and(|s| s.stream.open.is_none()) {
            let keymap = self.keys.clone();
            self.warn(format!(
                "no audio I/O to play on: {}",
                open_stream_hint(&keymap)
            ));
            return;
        }
        self.arm_steps(&m, out);
    }

    /// Arms the generator for a run of `m`.
    fn arm_steps(&mut self, m: &Measurement, out: &mut Vec<Request>) {
        let MeasKind::LevelSteps { config } = &m.config.kind else {
            return;
        };
        let (Some(top), Some(freq)) = (config.highest(), config.frequencies.first().copied())
        else {
            return;
        };
        self.run_again(m.id);
        if let Some(c) = self.ceiling()
            && top.0 > c.0
        {
            let why = ac2_scene::stim_rows::steps_above_max(
                &m.config.name,
                top.0,
                c,
                ac2_scene::stim_rows::BurstFix::RaiseMaxOrEdit,
            );
            self.run_refused(m.id, &why);
            self.warn(why);
            return;
        }
        match self.rig.stimulus.phase {
            StimPhase::Firing | StimPhase::FireRequested => {
                self.warn(format!(
                    "the stimulus is firing: {STOP_ANYWHERE} stops it, then arm the run"
                ));
                return;
            }
            StimPhase::Stopping => {
                self.warn("the stimulus is stopping: Space again once it has stopped");
                return;
            }
            _ => {}
        }
        // A sweep or dynamics run set up before gives way to this run.
        self.rig.sweep.plan = None;
        self.rig.dynamics_run.plan = None;
        self.rig.stimulus.signal = ac2_proto::model::Signal::Sine {
            freq,
            on_bin: false,
        };
        self.borrow_stimulus(top, config.outputs.clone());
        self.rig.steps_run.plan = Some(StepsPlan {
            meas: m.id,
            name: m.config.name.clone(),
            config: config.clone(),
        });
        self.follow_shown_gen();
        self.send_arm_meas(m.id, None, out);
        self.toast(ac2_scene::distortion::level_steps::armed_text(
            &m.config.name,
            &format::dbfs(top.0),
        ));
    }

    /// Enter while armed with a level-steps run: `level_steps.run` of its measurement.
    pub(super) fn fire_steps(&mut self, out: &mut Vec<Request>) {
        let Some(p) = &self.rig.steps_run.plan else {
            return;
        };
        let meas = p.meas;
        self.run_again(meas);
        self.run_asked(meas);
        self.rig.stimulus.phase = StimPhase::FireRequested;
        out.push(Request::LevelStepsRun { meas });
    }

    /// The run's progress for the title of a pane showing its measurement: any client's
    /// run, as the mirror says.
    pub fn steps_progress(&self, pane: PaneId) -> Option<String> {
        let m = self.pane_steps_meas(pane)?;
        let r = self.daemon()?.level_steps.as_ref()?;
        match r.status {
            LevelStepsStatus::Playing { step, steps } if r.meas == m.id => Some(
                ac2_scene::distortion::level_steps::progress_text(step, steps),
            ),
            _ => None,
        }
    }

    /// Acts on the run this client started as the mirror reports it: stored, its trace is
    /// selected (its pane draws it); failed, why is said, and a run stopped part-way keeps
    /// its finished steps as a trace, selected as a finished one is.
    pub(super) fn follow_steps(&mut self, out: &mut Vec<Request>) {
        let Some(id) = self.rig.steps_run.run else {
            return;
        };
        let Some(r) = self.daemon().and_then(|s| s.level_steps.clone()) else {
            return;
        };
        if r.id != id || self.rig.steps_run.seen.as_ref() == Some(&r.status) {
            return;
        }
        self.rig.steps_run.seen = Some(r.status.clone());
        if !r.active()
            && self.followed_run().is_some()
            && matches!(
                self.rig.stimulus.phase,
                StimPhase::Armed | StimPhase::Firing | StimPhase::FireRequested
            )
        {
            self.rig.stimulus_idle();
        }
        let stored = match &r.status {
            LevelStepsStatus::Playing { .. } => return,
            LevelStepsStatus::Done { trace } => Some(*trace),
            LevelStepsStatus::Failed { trace, .. } => *trace,
        };
        self.rig.steps_run.run = None;
        self.release_after_sweep(out);
        if let Some(trace) = stored {
            self.rig.selected = Some(r.meas);
            self.rig.choice.chosen = Some(r.meas);
            self.unfold_to(TraceOwner::Meas { meas: r.meas });
            self.rig.selected_trace = Some(trace);
            self.scroll_to_selected_row();
        }
        let kept = |t: &Option<TraceId>| {
            t.map_or_else(String::new, |_| {
                format!(" · the finished steps kept as {} (incomplete)", r.name)
            })
        };
        match &r.status {
            LevelStepsStatus::Failed {
                reason: ac2_proto::model::LevelStepsFailure::Stopped,
                msg,
                trace,
            } => {
                let text = ac2_scene::stim_bar::run_stopped("level-steps run", msg);
                self.toast(format!("{text}{}", kept(trace)));
                self.run_stopped(r.meas, own_stops::RunId::Steps(id), msg);
            }
            LevelStepsStatus::Failed { msg, trace, .. } => {
                self.run_failed(r.meas, msg);
                self.fault(format!("level-steps run failed: {msg}{}", kept(trace)));
            }
            _ => self.toast(format!("{} stored", r.name)),
        }
    }
}
