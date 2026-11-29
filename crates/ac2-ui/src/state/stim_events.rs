//! What the daemon says of this app's stimulus lease: armed, playing, a run started,
//! stopped, lost or refused.

use super::*;

impl AppState {
    /// One stimulus event on the rig shown: the phase follows it, and a stop of this app's
    /// that has landed takes the transfers it asked for with it.
    pub(super) fn stim_event(&mut self, s: StimEvent, out: &mut Vec<Request>) {
        match s {
            StimEvent::Armed => {
                let armed_with = self.rig.due.armed_with.take();
                // An arm that lands behind a stop sent after it: the stop, queued behind the
                // arm in the link's one stimulus task, ends the lease the arm took.
                if self.rig.stimulus.phase == StimPhase::Stopping {
                    return;
                }
                self.rig.stimulus.phase = StimPhase::Armed;
                if armed_with.as_ref() != Some(&self.rig.stimulus.settings()) {
                    self.resend_stimulus(out);
                }
                // The bar shows what is armed; a dynamics run's name is said nowhere else.
                if let Some(p) = &self.rig.dynamics_run.plan {
                    let st = &self.rig.stimulus;
                    let labels = self.daemon().map(|s| s.outputs.clone()).unwrap_or_default();
                    let d = ac2_scene::stim_bar::plays(
                        &st.signal,
                        st.level,
                        &ac2_scene::rig::stimulus_outputs(&st.outputs, &labels),
                    );
                    self.toast(ac2_scene::stim_bar::armed_dynamics_toast(&d, &p.name));
                }
            }
            StimEvent::DynamicsStarted(run) => {
                self.rig.stimulus.phase = StimPhase::Firing;
                self.rig.dynamics_run.run = Some(run.id);
                self.rig.dynamics_run.seen = Some(run.status.clone());
                self.toast(ac2_scene::stim_bar::dynamics_started(
                    &run.name,
                    run.longest.0,
                ));
            }
            StimEvent::SweepStarted(run) => {
                self.rig.stimulus.phase = StimPhase::Firing;
                self.rig.sweep.run = Some(run.id);
                self.rig.sweep.seen = Some(run.status.clone());
                self.toast(ac2_scene::stim_bar::sweep_started(
                    run.repeats,
                    run.sweep_duration.0 + run.post_roll.0,
                ));
            }
            StimEvent::Set { firing } => {
                if self.rig.stimulus.phase != StimPhase::Stopping {
                    self.rig.stimulus.phase = if firing {
                        StimPhase::Firing
                    } else {
                        StimPhase::Armed
                    };
                }
            }
            // Only the stop this app is waiting on acts: a second stop in flight (Esc after
            // Space), or one sent with nothing live, lands on what the first already did.
            StimEvent::Stopped if self.rig.stimulus.phase != StimPhase::Stopping => {}
            StimEvent::Stopped => {
                self.rig.stimulus.phase = StimPhase::Idle;
                // The mirror may still show the generator as this client left it: until it
                // agrees, the bar says the stop and the keys wait.
                self.rig.stimulus.stopped_unmirrored = self.mirror_lease_mine();
                let announced = std::mem::take(&mut self.rig.stimulus.stop_announced);
                let transfers = self.stop_loopback_transfers(out);
                if !transfers.is_empty() {
                    self.toast(ac2_scene::stim_rows::stopped_with(&transfers));
                }
                let releasing = std::mem::take(&mut self.rig.sweep.releasing);
                let pending = std::mem::take(&mut self.rig.sweep.arm_after_stop);
                match self.rig.sweep.plan.take() {
                    Some(plan) if pending => self.arm_sweep(plan, false, out),
                    plan => {
                        self.rig.sweep.plan = plan;
                        self.end_sweep_mode();
                        if !releasing && !announced && transfers.is_empty() {
                            self.toast(ac2_scene::stim_rows::stopped_with(&[]));
                        }
                    }
                }
            }
            StimEvent::Lost(msg) => {
                self.rig.stimulus.phase = StimPhase::Idle;
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                self.rig.sweep.releasing = false;
                self.rig.sweep.arm_after_stop = false;
                self.end_sweep_mode();
                self.fault(ac2_scene::stim_bar::lease_lost(&msg));
            }
            StimEvent::Failed(msg) => {
                self.rig.sweep.releasing = false;
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                let was = self.rig.stimulus.phase;
                self.rig.stimulus.phase = match was {
                    StimPhase::Arming => StimPhase::Idle,
                    // A fire is only sent from this run's own arm: refused, it is armed as
                    // it was.
                    StimPhase::FireRequested => StimPhase::Armed,
                    // A failed stop leaves the truth to the mirror; the daemon's lease
                    // expiry fades the output out if this client cannot reach it.
                    StimPhase::Stopping => StimPhase::Idle,
                    p => p,
                };
                // Idle again, nothing is armed: a run set up for that arm is no longer
                // what Space or Enter would play.
                if matches!(was, StimPhase::Arming | StimPhase::Stopping) {
                    self.end_any_plan();
                } else {
                    self.rig.sweep.arm_after_stop = false;
                }
                // A change refused while armed or playing: the daemon plays what it had, so
                // the bar (and the next Enter) take that back rather than what was refused.
                if matches!(was, StimPhase::Armed | StimPhase::Firing)
                    && let Some(g) = self.daemon().and_then(|s| s.generator.settings.clone())
                {
                    self.rig.stimulus.level = g.level;
                    self.rig.stimulus.outputs = g.outputs;
                }
                self.fault(ac2_scene::stim_bar::refused(&msg));
            }
        }
    }
}
