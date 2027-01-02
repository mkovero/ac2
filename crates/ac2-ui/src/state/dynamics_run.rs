//! A dynamics run from the app: Space on a Dynamics pane arms its lead measurement (asking
//! first, when it has runs, whether to replay one's rests), Enter plays it, Esc stops. The
//! generator is armed as the daemon's `dynamics.run` needs it: the carrier at the loudest
//! burst level, on the measurement's outputs, so the top bar and the ceiling check name
//! the loudest the programme plays.

use crate::state::*;
use ac2_proto::model::{DynamicsFailure, DynamicsStatus, TraceKind, TraceOwner};
use ac2_proto::units::DynamicsId;

/// Dynamics runs as this client runs them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DynamicsRunUi {
    /// The run this client started, followed until it is stored or fails.
    pub run: Option<DynamicsId>,
    /// The last status of that run acted on.
    pub seen: Option<DynamicsStatus>,
}

impl AppState {
    /// Opens the dynamics dialog (new measurement), or says why it cannot open.
    pub(super) fn open_dynamics_dialog(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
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
                .filter(|m| matches!(m.config.kind, MeasKind::Dynamics { .. }))
                .count()
        });
        let f = Form::dynamics(
            Some(&o),
            made,
            &self.stream_input_names(),
            &self.stream_output_names(),
        )
        .play_on(&self.default_outputs());
        let f = self.as_last_used(f);
        self.overlay = Overlay::Form(Box::new(f));
        if self.rig.devices.is_none() {
            out.push(Request::Devices);
        }
    }

    /// The runs of dynamics measurement `meas`, newest first.
    fn dynamics_runs_of(&self, meas: MeasId) -> Vec<(TraceId, String)> {
        let ms = self.measurements();
        let mine = TraceOwner::Meas { meas };
        let mut v: Vec<(TraceId, String)> = self
            .daemon()
            .map(|s| {
                s.traces
                    .iter()
                    .filter(|t| {
                        t.kind == TraceKind::Dynamics
                            && ac2_scene::meas_list::group_of(t, &ms) == mine
                    })
                    .map(|t| (t.id, t.edit.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
        v
    }

    /// The name of run `trace` of `meas`.
    pub(super) fn dynamics_run_name(&self, meas: MeasId, trace: TraceId) -> Option<String> {
        let mut runs = self.dynamics_runs_of(meas).into_iter();
        runs.find(|(id, _)| *id == trace).map(|(_, name)| name)
    }

    /// Space on a Dynamics pane: its lead measurement armed for a run. One of another rig
    /// is refused: the run plays on the rig shown.
    pub(super) fn space_dynamics(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if self.rig.dynamics_run.run.is_some()
            || (self.run_planned() && self.rig.stimulus.phase != StimPhase::Idle)
        {
            return;
        }
        let pane = self.layout.focus;
        if !self.pane_ours(pane) {
            self.warn("this pane shows another rig's measurement: a run plays on the rig shown");
            return;
        }
        let Some(m) = self
            .bar_meas()
            .filter(|m| matches!(m.config.kind, MeasKind::Dynamics { .. }))
            .cloned()
        else {
            self.open_dynamics_dialog(keymap, out);
            return;
        };
        if !self.connected() {
            self.warn("not connected");
            return;
        }
        if self.daemon().is_some_and(|s| s.stream.open.is_none()) {
            self.warn(format!(
                "no audio I/O to play on: {}",
                open_stream_hint(keymap)
            ));
            return;
        }
        let runs = self.dynamics_runs_of(m.id);
        if runs.is_empty() {
            self.arm_run(m.id, None, out);
            return;
        }
        let names: Vec<&str> = runs.iter().map(|(_, n)| n.as_str()).collect();
        let (title, choices) = ac2_scene::dynamics::rests_question(&m.config.name, &names);
        self.overlay = Overlay::Choose(Box::new(ChoicePrompt {
            purpose: ChoicePurpose::DynamicsRests {
                meas: m.id,
                runs: runs.iter().map(|(t, _)| *t).collect(),
            },
            label: title.clone(),
            title,
            lines: Vec::new(),
            choices,
            owners: Vec::new(),
            index: 0,
            hint: "Enter arms · Esc cancels".into(),
        }));
    }

    /// The rests answer: 0 adapts them, `n` replays run `runs[n − 1]`'s.
    pub(super) fn dynamics_rests_pick(
        &mut self,
        meas: MeasId,
        runs: &[TraceId],
        i: usize,
        out: &mut Vec<Request>,
    ) {
        // The question may have outlived its measurement: after a restart or a session loaded
        // meanwhile the same id can be a sweep or level steps, which it never asked about.
        let dynamics = |m: &Measurement| matches!(m.config.kind, MeasKind::Dynamics { .. });
        if !self.meas(meas).is_some_and(dynamics) {
            return;
        }
        let rests_from = i.checked_sub(1).and_then(|n| runs.get(n).copied());
        self.arm_run(meas, rests_from, out);
    }

    /// The run's progress for the title of a Dynamics pane showing its measurement: any
    /// client's run, as the mirror says.
    pub fn dynamics_progress(&self, pane: PaneId) -> Option<String> {
        let m = self.pane_meas(pane)?;
        self.daemon()?
            .dynamics
            .as_ref()
            .and_then(|r| match r.status {
                DynamicsStatus::Playing { step, steps, phase } if r.meas == m.id => {
                    Some(ac2_scene::dynamics::progress_text(step, steps, phase))
                }
                _ => None,
            })
    }

    /// Acts on the run this client started as the mirror reports it: stored, its trace is
    /// selected (its measurement's panes draw it); failed, a U1 banner says why.
    pub(super) fn follow_dynamics(&mut self, out: &mut Vec<Request>) {
        let Some(id) = self.rig.dynamics_run.run else {
            return;
        };
        let Some(r) = self.daemon().and_then(|s| s.dynamics.clone()) else {
            return;
        };
        if r.id != id || self.rig.dynamics_run.seen.as_ref() == Some(&r.status) {
            return;
        }
        self.rig.dynamics_run.seen = Some(r.status.clone());
        if !matches!(r.status, DynamicsStatus::Playing { .. })
            && self.followed_run().is_some()
            && matches!(
                self.rig.stimulus.phase,
                StimPhase::Armed | StimPhase::Firing | StimPhase::FireRequested
            )
        {
            self.rig.stimulus_idle();
        }
        match r.status {
            DynamicsStatus::Playing { .. } => {}
            DynamicsStatus::Done { trace } => {
                self.rig.dynamics_run.run = None;
                let acted = self.result_stored(r.meas, trace);
                let pane = self.pane_for_run(PaneKind::Dynamics, r.meas);
                let pane = pane.filter(|_| acted);
                if let Some(p) = pane {
                    self.layout.set_focus(p);
                }
                self.release_after_sweep(r.meas, out);
                self.say_stored(&r.name, r.meas, pane.is_some());
                self.say_clocks_lost(&r.name, &r.clocks_lost);
            }
            DynamicsStatus::Failed { reason, msg } => {
                self.rig.dynamics_run.run = None;
                self.release_after_sweep(r.meas, out);
                if reason == DynamicsFailure::Stopped {
                    self.toast(ac2_scene::stim_bar::run_stopped("dynamics run", &msg));
                    self.run_stopped(r.meas, own_stops::RunId::Dynamics(id), &msg);
                    return;
                }
                let text = ac2_scene::dynamics::failed_text(&msg);
                self.fault(format!("dynamics {text}"));
                self.run_failed(r.meas, &msg);
            }
        }
    }
}
