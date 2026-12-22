//! Why the last run of a measurement that plays (a sweep, a dynamics or a level-steps run)
//! was refused or failed, kept for the heading of its panes until its next run: the toast is
//! gone while the operator still looks at the rack.

use super::*;

/// A measurement that runs: what plays is a run of its own programme.
fn runs(k: &MeasKind) -> bool {
    matches!(
        k,
        MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. }
    )
}

impl AppState {
    /// A run of `meas` was refused before anything played.
    pub(super) fn run_refused(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::refused_text(why);
        self.rig.run_refused.insert(meas, text);
    }

    /// A run of `meas` failed once it had started.
    pub(super) fn run_failed(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::failed_text(why);
        self.rig.run_refused.insert(meas, text);
    }

    /// `meas` is armed or run again: what stopped its last run is past.
    pub(super) fn run_again(&mut self, meas: MeasId) {
        self.rig.run_refused.remove(&meas);
    }

    /// The measurement whose run is set up.
    pub(super) fn planned_meas(&self) -> Option<MeasId> {
        let r = &self.rig;
        (r.sweep.plan.as_ref().map(|p| p.meas))
            .or_else(|| r.dynamics_run.plan.as_ref().map(|p| p.meas))
            .or_else(|| r.steps_run.plan.as_ref().map(|p| p.meas))
    }

    /// The daemon refused `call`, which `meas`'s run needs: its arm, the run itself, or its
    /// settings stored before it.
    pub(super) fn run_call_refused(&mut self, meas: MeasId, why: StimRefusal, msg: &str) {
        let Some(m) = self.meas(meas).filter(|m| runs(&m.config.kind)) else {
            return;
        };
        let text = match why {
            StimRefusal::MeasChanged => ac2_scene::stim_rows::plan_changed(&m.config.name),
            _ => self.stim_refusal(why, msg),
        };
        self.run_refused(meas, &text);
    }

    /// What a run says in the heading of a pane showing its measurement: any client's
    /// progress, else why this client's last run of it was refused or failed.
    pub(super) fn run_text(&self, pane: PaneId) -> Option<String> {
        self.dynamics_progress(pane)
            .or_else(|| self.steps_progress(pane))
            .or_else(|| {
                let m = self.pane_meas(pane)?;
                let playing = self
                    .daemon()?
                    .sweep
                    .as_ref()
                    .is_some_and(|r| r.meas == m.id && r.active());
                (!playing)
                    .then(|| self.rig.run_refused.get(&m.id).cloned())
                    .flatten()
            })
    }
}

/// The calls only a run makes.
pub(super) fn run_call(c: StimCall) -> bool {
    matches!(
        c,
        StimCall::SweepRun | StimCall::DynamicsRun | StimCall::LevelStepsRun | StimCall::MeasUpdate
    )
}
