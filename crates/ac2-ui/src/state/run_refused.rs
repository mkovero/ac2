//! Why the last run of a measurement that plays (a sweep, a dynamics or a level-steps run)
//! was refused, failed or was stopped, kept for the heading of its panes until its next
//! run, any client's, or a change of its settings: the toast is gone while the operator
//! still looks at the rack. A stop this app itself sent leaves nothing there.

use super::own_stops::RunId;
use super::*;
use ac2_proto::model::SweepRun;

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

impl AppState {
    /// A run of `meas` was refused before anything played.
    pub(super) fn run_refused(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::refused_text(why);
        self.keep_refused(meas, text);
    }

    /// A run of `meas` failed once it had started.
    pub(super) fn run_failed(&mut self, meas: MeasId, why: &str) {
        let text = ac2_scene::dynamics::failed_text(why);
        self.keep_refused(meas, text);
    }

    /// `run` of `meas` was stopped, which is no failure. Said unless this app's own stop
    /// ended it.
    pub(super) fn run_stopped(&mut self, meas: MeasId, run: RunId, why: &str) {
        let maybe_own = self.maybe_own_stop(run, meas, why);
        self.keep_refused(meas, ac2_scene::stim_bar::run_stopped("run", why));
        if let Some(r) = self.rig.run_refused.get_mut(&meas) {
            r.maybe_own = maybe_own;
        }
    }

    /// No answer came to a run of `meas`: `text`.
    pub(super) fn run_unconfirmed(&mut self, meas: MeasId, text: String) {
        self.keep_refused(meas, text);
        if let Some(r) = self.rig.run_refused.get_mut(&meas) {
            r.unconfirmed = true;
        }
    }

    fn keep_refused(&mut self, meas: MeasId, text: String) {
        let Some(m) = self.meas(meas) else {
            return;
        };
        let r = RunRefused {
            text,
            settings: m.config.kind.clone(),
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
            m.config.kind == r.settings
        });
        let answered = waiting && !unconfirmed(&kept);
        self.rig.run_refused = kept;
        if answered {
            self.confirmed();
        }
        self.forget_past_stops();
    }

    /// `meas` is armed or run again: what stopped its last run is past.
    pub(super) fn run_again(&mut self, meas: MeasId) {
        self.rig.run_refused.remove(&meas);
    }

    /// The daemon refused `call`, which `meas`'s run needs: its arm, or the run itself.
    pub(super) fn run_call_refused(&mut self, meas: MeasId, why: StimRefusal, msg: &str) {
        if !self.meas(meas).is_some_and(|m| runs(&m.config.kind)) {
            return;
        }
        let text = self.stim_refusal(why, msg);
        self.keep_refused(meas, ac2_scene::dynamics::refused_text(&text));
    }

    /// What a run says in the heading of a pane showing its measurement: any client's
    /// progress, else why this client's last run of it was refused, failed or was stopped,
    /// with the levels a sweep that ended early has no curves of.
    pub(super) fn run_text(&self, pane: PaneId) -> Option<String> {
        self.dynamics_progress(pane)
            .or_else(|| self.steps_progress(pane))
            .or_else(|| {
                let m = self.pane_meas(pane)?;
                let sweep = self.daemon()?.sweep.as_ref().filter(|r| r.meas == m.id);
                if sweep.is_some_and(SweepRun::active) {
                    return None;
                }
                let why = (self.rig.run_refused.get(&m.id))
                    .filter(|r| !(r.maybe_own).is_some_and(|x| self.rig.own_stop_ended(x, m.id)))
                    .map(|r| r.text.clone());
                let said: Vec<String> = (why.into_iter())
                    .chain(sweep.and_then(|r| self.levels_missing(r)))
                    .collect();
                (!said.is_empty()).then(|| said.join(" · "))
            })
    }

    /// The levels `run` did not store, while any curve of it is there to be taken for the
    /// whole run. From the daemon's state, so it is said whoever ran or stopped it.
    fn levels_missing(&self, run: &SweepRun) -> Option<String> {
        let SweepStatus::Failed {
            traces, missing, ..
        } = &run.status
        else {
            return None;
        };
        let stored = &self.daemon()?.traces;
        (!missing.is_empty() && stored.iter().any(|t| traces.contains(&t.id)))
            .then(|| ac2_scene::meas_list::levels_missing(&run.name, missing))
    }
}

/// The calls only a run makes.
pub(super) fn run_call(c: StimCall) -> bool {
    matches!(
        c,
        StimCall::SweepRun | StimCall::DynamicsRun | StimCall::LevelStepsRun
    )
}
