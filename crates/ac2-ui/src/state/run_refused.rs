//! Why the last run of a measurement that plays (a sweep, a dynamics or a level-steps run)
//! was refused, failed or was stopped, kept for the heading of its panes until its next
//! run, any client's, or a change of its settings: the toast is gone while the operator
//! still looks at the rack. A stop this app itself sent leaves nothing there.

use super::own_stops::RunId;
use super::*;

/// A measurement that runs: what plays is a run of its own programme.
fn runs(k: &MeasKind) -> bool {
    matches!(
        k,
        MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. }
    )
}

/// Why a run was refused, failed or was stopped, and what the measurement was then.
#[derive(Clone, Debug)]
pub(super) struct RunRefused {
    text: String,
    settings: MeasKind,
    /// The daemon holds other settings than the mirror showed then: the next ones mirrored
    /// are those, not a change made since.
    behind: bool,
    /// The measurement's newest run then.
    run: Option<u32>,
    /// The run a stop ended that may be this app's own: said unless it is.
    maybe_own: Option<RunId>,
    /// Nobody answered it: past once the daemon shows the measurement playing.
    unconfirmed: bool,
}

impl RunRefused {
    pub(super) fn maybe_own(&self) -> Option<RunId> {
        self.maybe_own
    }
}

/// The settings a sweep's Enter sent with its run, for as long as the mirror may not show
/// them.
#[derive(Clone, Debug)]
pub(super) struct SentWithRun {
    pub meas: MeasId,
    pub settings: MeasKind,
    /// The daemon said it took them.
    pub stored: bool,
}

impl AppState {
    /// A run of `meas` was refused before anything played.
    pub(super) fn run_refused(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::refused_text(why);
        self.keep_refused(meas, text, false);
    }

    /// A run of `meas` failed once it had started.
    pub(super) fn run_failed(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::failed_text(why);
        self.keep_refused(meas, text, false);
    }

    /// `run` of `meas` was stopped, which is no failure. Said unless this app's own stop
    /// ended it.
    pub(super) fn run_stopped(&mut self, meas: MeasId, run: RunId, why: &str) {
        let maybe_own = self.maybe_own_stop(run, meas, why);
        self.keep_refused(meas, ac2_scene::stim_bar::run_stopped("run", why), false);
        if let Some(r) = self.rig.run_refused.get_mut(&meas) {
            r.maybe_own = maybe_own;
        }
    }

    /// No answer came to a run of `meas`, or to the settings sent before it: `text`.
    pub(super) fn run_unconfirmed(&mut self, meas: MeasId, text: String) {
        // The settings it sent may still come: no change made since.
        let behind = (self.rig.run_sent.as_ref()).is_some_and(|s| {
            s.meas == meas && self.meas(meas).is_some_and(|m| m.config.kind != s.settings)
        });
        self.keep_refused(meas, text, behind);
        if let Some(r) = self.rig.run_refused.get_mut(&meas) {
            r.unconfirmed = true;
        }
    }

    fn keep_refused(&mut self, meas: MeasId, text: String, behind: bool) {
        let Some(m) = self.meas(meas) else {
            return;
        };
        let settings = m.config.kind.clone();
        let sent = self.rig.run_sent.as_ref();
        let behind =
            behind || sent.is_some_and(|s| s.meas == meas && s.stored && s.settings != settings);
        let r = RunRefused {
            text,
            settings,
            behind,
            run: self.newest_run(meas),
            maybe_own: None,
            unconfirmed: false,
        };
        self.rig.run_refused.insert(meas, r);
    }

    /// The newest run of `meas` the daemon lists, whoever started it.
    pub(super) fn newest_run(&self, meas: MeasId) -> Option<u32> {
        let s = self.daemon()?;
        (s.sweep.as_ref().filter(|r| r.meas == meas))
            .map(|r| r.id.0)
            .or_else(|| {
                let r = s.dynamics.as_ref().filter(|r| r.meas == meas);
                r.map(|r| r.id.0)
            })
            .or_else(|| {
                let r = s.level_steps.as_ref().filter(|r| r.meas == meas);
                r.map(|r| r.id.0)
            })
    }

    /// The mirror moved on: what is said of a run is past once its measurement was run
    /// again, by any client, or its settings changed.
    pub(super) fn follow_run_refused(&mut self) {
        let mut kept = std::mem::take(&mut self.rig.run_refused);
        let unconfirmed = |k: &BTreeMap<MeasId, RunRefused>| k.values().any(|r| r.unconfirmed);
        let waiting = unconfirmed(&kept);
        kept.retain(|meas, r| {
            let Some(m) = self.meas(*meas) else {
                return false;
            };
            if self.newest_run(*meas).is_some_and(|n| r.run != Some(n)) {
                return false;
            }
            if r.unconfirmed && self.meas_gen(*meas).1 {
                return false;
            }
            let same = m.config.kind == r.settings;
            if !same && r.behind {
                r.settings = m.config.kind.clone();
                r.behind = false;
                return true;
            }
            same
        });
        let answered = waiting && !unconfirmed(&kept);
        self.rig.run_refused = kept;
        if answered {
            self.confirmed();
        }
        self.forget_past_stops();
        // Shown now: the next change is somebody's own.
        let shown = self.rig.run_sent.as_ref().is_some_and(|s| {
            self.meas(s.meas)
                .is_none_or(|m| m.config.kind == s.settings)
        });
        if shown {
            self.rig.run_sent = None;
        }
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
        let mut behind = false;
        let text = match why {
            StimRefusal::MeasChanged => {
                // The change this names is still to come when the mirror shows the settings
                // the run was set up with.
                behind = self.planned_kind(meas).is_none_or(|k| k == m.config.kind);
                ac2_scene::stim_rows::plan_changed(&m.config.name)
            }
            _ => self.stim_refusal(why, msg),
        };
        self.keep_refused(meas, ac2_scene::dynamics::refused_text(&text), behind);
    }

    /// The settings the run of `meas` was set up with.
    fn planned_kind(&self, meas: MeasId) -> Option<MeasKind> {
        let r = &self.rig;
        let sweep = r.sweep.plan.as_ref().filter(|p| p.meas == meas);
        let dynamics = r.dynamics_run.plan.as_ref().filter(|p| p.meas == meas);
        let steps = r.steps_run.plan.as_ref().filter(|p| p.meas == meas);
        sweep
            .map(|p| MeasKind::Sweep {
                config: p.config.clone(),
            })
            .or_else(|| {
                dynamics.map(|p| MeasKind::Dynamics {
                    config: p.config.clone(),
                })
            })
            .or_else(|| {
                steps.map(|p| MeasKind::LevelSteps {
                    config: p.config.clone(),
                })
            })
    }

    /// What a run says in the heading of a pane showing its measurement: any client's
    /// progress, else why this client's last run of it was refused, failed or was stopped.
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
                    .then(|| self.rig.run_refused.get(&m.id))
                    .flatten()
                    .filter(|r| !(r.maybe_own).is_some_and(|x| self.rig.own_stop_ended(x, m.id)))
                    .map(|r| r.text.clone())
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
