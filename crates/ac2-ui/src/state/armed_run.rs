//! The run set up on a rig: which measurement Enter plays a run of (a sweep, a dynamics or a
//! level-steps run), armed or arming. It is the one word on it. Its kind and its settings are
//! the measurement's as Space read them, and nothing changes them until it ends; while it
//! stands the bar shows its level and outputs ([`RigState::level_now`]) and the generator's own
//! ([`Stimulus`]) wait untouched, so ending it is forgetting it.

use super::*;
use ac2_proto::model::SweepConfig;

/// A run armed (or arming): Enter plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct ArmedRun {
    pub meas: MeasId,
    /// The measurement's name, which it goes by once deleted.
    pub name: String,
    /// The measurement's settings as the daemon held them at Space. The mirror showing others
    /// means they changed, and Enter would play what the bar never showed.
    pub kind: MeasKind,
    /// A dynamics run: the one whose rests are replayed; `None`: adaptive rests.
    pub rests_from: Option<TraceId>,
    /// What the bar shows: the run's loudest level, on its outputs.
    pub level: Dbfs,
    pub outputs: Vec<u16>,
}

/// What a dynamics or level-steps run arms, as the daemon needs it: its first tone at its
/// loudest level on its outputs, so the bar and the max level name the loudest it plays.
pub(super) fn run_tone(kind: &MeasKind) -> Option<(Signal, Dbfs, &[u16])> {
    let (freq, level, outputs) = match kind {
        MeasKind::Dynamics { config: c } => {
            let top = c.bursts.iter().map(|b| b.0).reduce(f64::max)?;
            (c.carrier, Dbfs(top), &c.outputs)
        }
        MeasKind::LevelSteps { config: c } => (*c.frequencies.first()?, c.highest()?, &c.outputs),
        _ => return None,
    };
    let on_bin = false;
    Some((Signal::Sine { freq, on_bin }, level, outputs))
}

impl ArmedRun {
    /// A run of `m` as it is stored; `None` for a measurement that has none.
    pub(super) fn of(m: &Measurement, rests_from: Option<TraceId>) -> Option<Self> {
        let (level, outputs) = match &m.config.kind {
            MeasKind::Sweep { config } => (config.top_level(), config.outputs.as_slice()),
            k => run_tone(k).map(|(_, level, outputs)| (level, outputs))?,
        };
        Some(Self {
            meas: m.id,
            name: m.config.name.clone(),
            kind: m.config.kind.clone(),
            rests_from,
            level,
            outputs: outputs.to_vec(),
        })
    }

    pub(super) fn sweep(&self) -> Option<&SweepConfig> {
        match &self.kind {
            MeasKind::Sweep { config } => Some(config),
            _ => None,
        }
    }

    pub(super) fn dynamics(&self) -> bool {
        matches!(self.kind, MeasKind::Dynamics { .. })
    }

    /// Why it cannot play under `max`.
    fn above_max(&self, max: Dbfs) -> String {
        use ac2_scene::stim_rows::{BurstFix, burst_above_max, steps_above_max, sweep_above_max};
        let fix = BurstFix::RaiseMaxOrEdit;
        match &self.kind {
            MeasKind::Sweep { config } => sweep_above_max(&self.name, config.top_level(), max),
            MeasKind::Dynamics { .. } => burst_above_max(&self.name, self.level.0, max, fix),
            _ => steps_above_max(&self.name, self.level.0, max, fix),
        }
    }
}

impl RigState {
    /// The level the bar shows and Enter plays: the run's set up, else the generator's own.
    pub fn level_now(&self) -> Dbfs {
        (self.armed_run.as_ref()).map_or(self.stimulus.level, |r| r.level)
    }

    /// The outputs that go with [`Self::level_now`].
    pub fn outputs_now(&self) -> &[u16] {
        (self.armed_run.as_ref()).map_or(&self.stimulus.outputs, |r| &r.outputs)
    }

    /// What an arm of the run set up or of the generator's own says it plays.
    pub(super) fn settings_now(&self) -> GeneratorSettings {
        let mut g = self.stimulus.settings();
        if let Some(run) = &self.armed_run {
            (g.level, g.outputs) = (run.level, run.outputs.clone());
            if let Some((signal, ..)) = run_tone(&run.kind) {
                (g.signal, g.band) = (signal, None);
            }
        }
        g
    }

    /// The sweep set up, with its settings.
    pub(super) fn armed_sweep(&self) -> Option<(&ArmedRun, &SweepConfig)> {
        let r = self.armed_run.as_ref()?;
        Some((r, r.sweep()?))
    }
}

impl AppState {
    /// A sweep, dynamics or level-steps run is set up.
    pub fn run_planned(&self) -> bool {
        self.rig.armed_run.is_some()
    }

    /// The measurement whose run is set up.
    pub(super) fn planned_meas(&self) -> Option<MeasId> {
        self.rig.armed_run.as_ref().map(|r| r.meas)
    }

    /// `run` above the max level: refused, in words. Says whether it was.
    pub(super) fn refused_above_max(&mut self, run: &ArmedRun) -> bool {
        let max = self.ceiling().filter(|c| run.level.0 > c.0);
        if let Some(c) = max {
            let why = run.above_max(c);
            self.run_refused(run.meas, &why);
            self.warn(why);
        }
        max.is_some()
    }

    /// Arms the generator for a dynamics or level-steps run of `meas`, in place of any run
    /// set up before; Enter then plays it.
    pub(super) fn arm_run(
        &mut self,
        meas: MeasId,
        rests_from: Option<TraceId>,
        out: &mut Vec<Request>,
    ) {
        let Some(run) = self.meas(meas).and_then(|m| ArmedRun::of(m, rests_from)) else {
            return;
        };
        self.run_again(meas);
        if self.refused_above_max(&run) {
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
            StimPhase::Idle | StimPhase::Arming | StimPhase::Armed => {}
        }
        let level = format::dbfs(run.level.0);
        let said = if run.dynamics() {
            let from = rests_from.and_then(|t| self.dynamics_run_name(meas, t));
            ac2_scene::dynamics::armed_text(&run.name, &level, from.as_deref())
        } else {
            ac2_scene::distortion::level_steps::armed_text(&run.name, &level)
        };
        self.rig.armed_run = Some(run);
        // The measurement's own generator: the daemon plays the run as the measurement
        // holds it.
        self.follow_shown_gen();
        self.send_arm_meas(meas, None, out);
        self.toast(said);
    }

    /// Arms the generator for sweep `run`, in place of what was armed; Enter then plays it.
    pub(super) fn arm_sweep(&mut self, run: ArmedRun, out: &mut Vec<Request>) {
        let meas = run.meas;
        self.run_again(meas);
        self.rig.armed_run = Some(run);
        // The keys read the sweep's generator from here on.
        self.follow_shown_gen();
        match self.rig.stimulus.phase {
            // An arm while armed puts the measurement's generator in place of what was.
            StimPhase::Idle | StimPhase::Arming | StimPhase::Armed => {
                self.send_arm_meas(meas, None, out);
            }
            StimPhase::Firing | StimPhase::FireRequested => {
                self.warn(format!(
                    "the stimulus is firing: {STOP_ANYWHERE} stops it, then arm the sweep"
                ));
                self.end_sweep_mode();
            }
            // The stop before it is still on its way (stop, then the lease given back): the
            // sweep arms once it has landed, not into the lease that stop is releasing.
            StimPhase::Stopping => self.rig.sweep.arm_after_stop = true,
        }
    }

    /// Enter while a run is armed: its measurement's run.
    pub(super) fn fire_run(&mut self, out: &mut Vec<Request>) {
        let Some(run) = &self.rig.armed_run else {
            return;
        };
        let (meas, rests_from) = (run.meas, run.rests_from);
        let request = match &run.kind {
            MeasKind::Sweep { .. } => Request::Sweep {
                meas,
                label: run.name.clone(),
            },
            MeasKind::Dynamics { .. } => Request::DynamicsRun { meas, rests_from },
            _ => Request::LevelStepsRun { meas },
        };
        self.run_again(meas);
        self.run_asked(meas);
        self.rig.stimulus.phase = StimPhase::FireRequested;
        out.push(request);
    }

    /// A run set up whose measurement changed (another client, or an edit here) or went
    /// since Space: Enter would play what the daemon holds, not what the bar shows, so the
    /// set-up ends and the stimulus disarms as a stop does. A sweep still waiting for a stop
    /// is not armed yet: it takes the measurement's settings as they are now.
    pub(super) fn follow_plan_config(&mut self, out: &mut Vec<Request>) {
        let Some(run) = &self.rig.armed_run else {
            return;
        };
        let held = self.meas(run.meas);
        if held.is_some_and(|m| m.config.kind == run.kind) {
            return;
        }
        if self.rig.sweep.arm_after_stop {
            let now = held.and_then(|m| ArmedRun::of(m, None));
            if now.is_some() {
                self.rig.armed_run = now;
                return;
            }
        } else if !matches!(
            self.rig.stimulus.phase,
            StimPhase::Arming | StimPhase::Armed
        ) {
            return;
        }
        let name = run.name.clone();
        let armed = !self.rig.sweep.arm_after_stop;
        self.end_any_plan();
        if armed {
            self.stop_shown(out);
        }
        self.warn(ac2_scene::stim_rows::plan_changed(&name));
    }

    /// Nothing set up survives the lease it was armed into (a link lost or found again, a
    /// daemon restarted, an arm refused): no run set up and no arm waiting.
    pub(super) fn end_any_plan(&mut self) {
        self.rig.sweep.arm_after_stop = false;
        self.rig.sweep.releasing = false;
        self.end_sweep_mode();
    }

    /// The run set up ends: the next arm is the generator's own again, under the max level
    /// as it is now.
    pub(super) fn end_sweep_mode(&mut self) {
        if self.rig.armed_run.take().is_some() {
            let lease = &mut self.rig.due.lease;
            lease.run_until = lease.newest.as_ref().map(|g| g.rev);
            self.sync_generator_signal();
        }
        self.clamp_stim_level();
    }
}
