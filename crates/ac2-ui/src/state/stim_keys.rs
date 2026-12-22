//! Space and Enter as stop keys, and what this app's own stop takes with it.
//!
//! The key that started something stops it: while the generator the bar shows plays (or a
//! fire is on its way) Space and Enter stop it alone, and while it is armed Space disarms
//! it; Esc stops every generator of the rig. A stop is only ever easier to reach this way: arming and firing stay two
//! separate keys, and while a stop is on its way Space and Enter do nothing, so a key
//! pressed twice (or held, whether or not the platform flags the repeat) that stopped the
//! sound never starts it again.

use super::*;
use ac2_scene::stim_bar::{StimKeys, StimState};

/// The generator the bar shows, as Space, Enter and the bar read it: whoever armed or
/// fired it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnStim {
    /// Neither armed nor playing (another generator may be).
    Idle,
    Arming,
    Armed,
    /// The generator's noise or sine, fire requested or playing.
    Playing,
    /// A sweep or dynamics run, fire requested or playing: a second Enter or Space must
    /// not discard what a first one started, so only Esc ends it.
    Run,
    /// This app's stop has gone out, or has landed while the mirror still shows the
    /// generator as this client left it.
    Stopping,
}

/// Why Space or Enter starts nothing between a connection and the daemon's first state.
const STATE_NOT_HERE: &str = "nothing started: the rig's state has not arrived yet";

impl AppState {
    /// The one source of what Space and Enter do, and so of the keys the bar offers.
    pub fn own_stim(&self) -> OwnStim {
        let phase = self.rig.stimulus.phase;
        if phase == StimPhase::Stopping
            || (phase == StimPhase::Idle && self.rig.stimulus.stopped_unmirrored)
        {
            return OwnStim::Stopping;
        }
        let run_planned = self.run_planned();
        if self.followed_run().is_some() {
            return OwnStim::Run;
        }
        match phase {
            StimPhase::Arming => OwnStim::Arming,
            StimPhase::Armed => OwnStim::Armed,
            StimPhase::FireRequested | StimPhase::Firing if run_planned => OwnStim::Run,
            StimPhase::FireRequested | StimPhase::Firing => OwnStim::Playing,
            StimPhase::Idle | StimPhase::Stopping => OwnStim::Idle,
        }
    }

    /// What Space and Enter do now, as the stimulus bar offers them: from
    /// [`Self::own_stim`], as the keys themselves act. A window has the keys while
    /// anything of this app's is live.
    pub fn stim_keys(&self) -> StimKeys {
        let window = self.overlay != Overlay::None;
        match self.own_stim() {
            // A detection's burst is the detection's: Space would arm over it, so no key
            // is offered until it ends.
            OwnStim::Idle
                if self
                    .daemon()
                    .is_some_and(|s| gen_mirror::detection_only(&s.generator)) =>
            {
                StimKeys::None
            }
            OwnStim::Idle => StimKeys::Off,
            _ if window => StimKeys::None,
            OwnStim::Arming | OwnStim::Stopping => StimKeys::None,
            OwnStim::Armed => StimKeys::Armed,
            OwnStim::Playing => StimKeys::Playing,
            // Done playing, the run analyses: nothing plays for a key to stop.
            OwnStim::Run if self.stim_state().is_some_and(StimState::live) => StimKeys::Run,
            OwnStim::Run => StimKeys::None,
        }
    }

    /// The generator the bar shows as the stimulus bar states it; `None` before the daemon's
    /// state is mirrored. As [`Self::own_stim`] has it, since the local phase leads where
    /// the mirror lags (an arm seen to land, a stop sent); a run's between its steps, and a
    /// loopback detection's burst, as the mirror has it.
    pub fn stim_state(&self) -> Option<StimState> {
        let g = &self.daemon()?.generator;
        let shown = self.shown_gen_state();
        let mirrored = if shown.is_some_and(|s| s.firing) || gen_mirror::detection_only(g) {
            StimState::Firing
        } else if shown.is_some_and(|s| s.armed) {
            StimState::Armed
        } else {
            StimState::Off
        };
        Some(match (self.own_stim(), self.rig.stimulus.phase) {
            (OwnStim::Stopping, _) => StimState::Stopping,
            (OwnStim::Arming, _) => StimState::Arming,
            (OwnStim::Armed, _) => StimState::Armed,
            (OwnStim::Playing | OwnStim::Run, StimPhase::FireRequested) => StimState::FirePending,
            (OwnStim::Playing | OwnStim::Run, StimPhase::Firing) => StimState::Firing,
            (OwnStim::Run | OwnStim::Playing | OwnStim::Idle, _) => mirrored,
        })
    }

    /// Space: stops the generator the bar shows while it plays, disarms it while it is
    /// armed, else arms what the focused view plays. While an arm, a stop or a run is on its
    /// way it does nothing (Esc still stops): a quick second Space is the first one pressed
    /// twice, and must neither stop what it armed nor arm what it stopped.
    pub(super) fn space_key(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        match self.own_stim() {
            _ if self.space_stops() => self.stop_shown(out),
            OwnStim::Idle if self.stim_unseen() => self.warn(STATE_NOT_HERE),
            OwnStim::Idle => self.space(keymap, out),
            _ => {}
        }
    }

    /// Connected, with no state of the daemon here yet: the bar shows no generator, so
    /// nothing is armed or fired that the operator cannot see. Stops go out all the same.
    fn stim_unseen(&self) -> bool {
        self.connected() && self.daemon().is_none()
    }

    /// Space stops the shown generator: one armed or playing, and one the daemon says plays
    /// whatever is on its way; all but a run, which only Esc ends.
    fn space_stops(&self) -> bool {
        match self.own_stim() {
            OwnStim::Armed | OwnStim::Playing => true,
            OwnStim::Run => false,
            _ => self.shown_gen_state().is_some_and(|g| g.firing),
        }
    }

    /// Space in the stage view: stops the generator Space stops elsewhere while it is armed
    /// or plays, and never arms one.
    pub(super) fn space_stop_only(&mut self, out: &mut Vec<Request>) {
        if self.space_stops() {
            self.stop_shown(out);
        }
    }

    /// Enter: fires the generator the bar shows when armed, stops it while it plays;
    /// nothing while an arm, a stop or a run is on its way.
    pub(super) fn enter_key(&mut self, out: &mut Vec<Request>) {
        match self.own_stim() {
            OwnStim::Playing => self.stop_shown(out),
            OwnStim::Armed if self.stim_unseen() => self.warn(STATE_NOT_HERE),
            OwnStim::Armed if self.rig.dynamics_run.plan.is_some() => self.fire_dynamics(out),
            OwnStim::Armed if self.rig.steps_run.plan.is_some() => self.fire_steps(out),
            OwnStim::Armed if self.rig.sweep.plan.is_some() => self.fire_sweep(out),
            OwnStim::Armed => self.send_fire(out),
            OwnStim::Idle => self.warn(ac2_scene::stim_bar::NOT_ARMED),
            OwnStim::Arming | OwnStim::Run | OwnStim::Stopping => {}
        }
    }

    /// Stops every generator of the rig shown, and drops a re-arm waiting on a stop: Esc,
    /// Shift+Esc and the palette's stop. Connected, a stop always goes
    /// out, whatever this app believes plays: the mirror may not have arrived or may lag,
    /// and the stop is the one key that must never be second-guessed. Only a stop of
    /// something live is waited on (and so said once it lands); sent while this app's noise
    /// or sine plays, with the preference on, it takes the transfers measuring against the
    /// loopback with it.
    pub(super) fn stop_stimulus_here(&mut self, out: &mut Vec<Request>) {
        self.rig.sweep.arm_after_stop = false;
        if !self.connected() {
            return;
        }
        if self.stimulus_live() {
            // Only this app's own noise or sine, started in this run: another client's
            // stimulus feeds measurements this app did not start it for, and an aborted run
            // was never their signal. A second stop (Esc after Space) is the same stop: it
            // keeps what the first asked for.
            if self.rig.stimulus.phase != StimPhase::Stopping {
                self.rig.stimulus.stop_transfers =
                    self.own_stim() == OwnStim::Playing && self.prefs.stop_transfers_with_stimulus;
            }
            self.rig.stimulus.phase = StimPhase::Stopping;
        }
        self.rig.stimulus.arms_due = 0;
        self.send_stop(None, out);
    }

    /// Stops the generator the bar shows alone, and drops a re-arm waiting on a stop: Space,
    /// Enter and the badge. Sent while it plays, with the preference on, it takes the
    /// transfers measuring against the loopback with it.
    pub(super) fn stop_shown(&mut self, out: &mut Vec<Request>) {
        self.rig.sweep.arm_after_stop = false;
        if !self.connected() {
            return;
        }
        if self.rig.stimulus.phase != StimPhase::Stopping {
            self.rig.stimulus.stop_transfers =
                self.own_stim() == OwnStim::Playing && self.prefs.stop_transfers_with_stimulus;
        }
        self.rig.stimulus.phase = StimPhase::Stopping;
        self.rig.stimulus.arms_due = 0;
        self.send_stop(Some(self.rig.due.gens.shown), out);
    }

    /// This app's stop has landed: stops each running transfer measurement whose reference
    /// is the loopback input, when the stop asked for it. Their names, for the toast; a
    /// transfer on another reference (a mic, another rig's input) keeps running, since its
    /// reference still carries what it measures.
    pub(super) fn stop_loopback_transfers(&mut self, out: &mut Vec<Request>) -> Vec<String> {
        if !std::mem::take(&mut self.rig.stimulus.stop_transfers) {
            return Vec::new();
        }
        let Some(loopback) = self
            .open_stream()
            .and_then(|o| o.config.loopback)
            .map(|l| l.input)
        else {
            return Vec::new();
        };
        let stopping: Vec<(MeasId, String)> = self
            .measurements()
            .into_iter()
            .filter(|m| m.running)
            .filter(|m| {
                matches!(&m.config.kind, MeasKind::Transfer { config }
                    if config.reference_input == loopback)
            })
            .map(|m| (m.id, m.config.name.clone()))
            .collect();
        for (meas, name) in &stopping {
            // The toast names them all at once; each reply says only a refusal.
            out.push(Request::Act {
                cmd: Command::MeasStop { meas: *meas },
                done: format!("{name} stopped"),
                quiet: true,
                failed: format!("{name} not stopped"),
            });
        }
        stopping.into_iter().map(|(_, n)| n).collect()
    }
}
