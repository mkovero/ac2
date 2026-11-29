//! What the daemon says of this app's stimulus lease: armed, playing, a run started,
//! stopped, lost or refused.

use super::*;

impl AppState {
    /// One stimulus event on the rig shown: the phase follows it, and a stop of this app's
    /// that has landed takes the transfers it asked for with it.
    pub(super) fn stim_event(&mut self, s: StimEvent, out: &mut Vec<Request>) {
        match s {
            StimEvent::Armed(taken) => {
                // An arm that lands behind a stop sent after it: the stop, queued behind the
                // arm in the link's one stimulus task, ends the lease the arm took. With no
                // stop sent, the lease is armed whatever made the app idle meanwhile, and
                // the bar must not say off while it is.
                let due = &mut self.rig.stimulus.arms_due;
                if *due == 0 {
                    return;
                }
                *due -= 1;
                if *due > 0 {
                    return;
                }
                self.rig.stimulus.phase = StimPhase::Armed;
                // The daemon publishes the armed lease before it answers, so its mirror may
                // have come first: no later one need show it armed before one shows it
                // disarmed. A mirror still unanswered since a stop is the old lease's.
                if self.mirror_lease_mine() && !self.rig.stimulus.stopped_unmirrored {
                    self.rig.due.lease.seen = true;
                }
                self.send_change_made_meanwhile(out);
                self.reply_taken(taken);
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
            StimEvent::Fired(taken) => {
                if self.rig.stimulus.phase == StimPhase::FireRequested {
                    self.rig.stimulus.phase = StimPhase::Firing;
                    self.send_change_made_meanwhile(out);
                    self.reply_taken(taken);
                }
            }
            // A run started after a stop sent behind it: the stop ends it, and the bar says
            // the stop meanwhile.
            StimEvent::DynamicsStarted(_) | StimEvent::SweepStarted(_)
                if self.rig.stimulus.phase != StimPhase::FireRequested => {}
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
            // A change answered never moves the phase: the arm, the fire and the stop do.
            StimEvent::Set(taken) => self.stim_set_answered(Ok(taken)),
            // Only the stop this app is waiting on acts: a second stop in flight (Esc after
            // Space), or one sent with nothing live, lands on what the first already did.
            StimEvent::Stopped if self.rig.stimulus.phase != StimPhase::Stopping => {}
            StimEvent::Stopped => {
                self.rig.stimulus_idle();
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
                self.rig.stimulus_idle();
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                self.rig.sweep.releasing = false;
                self.rig.sweep.arm_after_stop = false;
                self.end_sweep_mode();
                self.fault(ac2_scene::stim_bar::lease_lost(&msg));
            }
            StimEvent::Failed { call, msg } => self.stim_call_failed(call, &msg, out),
        }
    }

    /// A call refused: a change leaves the phase as it is; an arm, a fire, a stop or a run
    /// takes it back to where that call found it.
    fn stim_call_failed(&mut self, call: StimCall, msg: &str, out: &mut Vec<Request>) {
        let phase = self.rig.stimulus.phase;
        match call {
            StimCall::Set => self.stim_set_answered(Err(msg)),
            // Nothing armed: a run set up for that arm is no longer what Space or Enter
            // would play. Refused behind a stop sent after it, the stop's answer decides.
            StimCall::Arm => {
                let due = &mut self.rig.stimulus.arms_due;
                *due = due.saturating_sub(1);
                if phase == StimPhase::Arming && *due == 0 {
                    self.rig.stimulus_idle();
                    self.end_any_plan();
                }
                self.fault(ac2_scene::stim_bar::refused(msg));
            }
            // A failed stop leaves the truth to the mirror; the daemon's lease expiry fades
            // the output out if this client cannot reach it.
            StimCall::Stop => {
                self.rig.sweep.releasing = false;
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                if phase == StimPhase::Stopping {
                    self.rig.stimulus_idle();
                    self.end_any_plan();
                }
                self.fault(ac2_scene::stim_bar::refused(msg));
            }
            // A fire or a run is only sent from its own arm: refused, it is armed as it was,
            // and a change of the generator's own made meanwhile goes out as one.
            StimCall::Fire | StimCall::SweepRun | StimCall::DynamicsRun => {
                if phase == StimPhase::FireRequested {
                    self.rig.stimulus.phase = StimPhase::Armed;
                    self.rig.sweep.arm_after_stop = false;
                    self.send_change_made_meanwhile(out);
                }
                self.fault(ac2_scene::stim_bar::refused(msg));
            }
            // The sweep's new settings refused: no run was sent, nothing played, and the
            // measurement is as it was, so the next Enter sends them again.
            StimCall::MeasUpdate => {
                if phase == StimPhase::FireRequested {
                    self.rig.stimulus.phase = StimPhase::Armed;
                    self.rig.sweep.arm_after_stop = false;
                }
                let name = match &mut self.rig.sweep.plan {
                    Some(p) => {
                        p.sent = None;
                        p.name.clone()
                    }
                    None => String::new(),
                };
                self.warn(ac2_scene::stim_bar::sweep_settings_refused(&name, msg));
            }
        }
    }

    /// The daemon's own disarm of this client's lease (the max level lowered below the
    /// armed level, a take-over): once the mirror has shown the lease armed or playing and
    /// then shows it neither, nor this client's, the app is idle too, so Enter and a level
    /// step never re-arm what the operator did not arm. Requests in flight (an arm, a fire,
    /// a stop) and a run (which the daemon disarms once it has played) are left to their
    /// replies.
    pub(super) fn follow_lease(&mut self, after_stop: bool) {
        let phase = self.rig.stimulus.phase;
        // The armed lease is published before the arm's answer: a mirror of it then is the
        // one the disarm is told against. The first mirror after a stop may still be the old
        // lease's, and one without the lease takes that back.
        if phase == StimPhase::Arming {
            if self.rig.stimulus.arms_due > 0 {
                self.rig.due.lease.seen = self.mirror_lease_mine() && !after_stop;
            }
            return;
        }
        if !matches!(
            phase,
            StimPhase::Armed | StimPhase::Firing | StimPhase::FireRequested
        ) {
            return;
        }
        if self.mirror_lease_mine() {
            self.rig.due.lease.seen = true;
            return;
        }
        if !self.rig.due.lease.seen
            || phase == StimPhase::FireRequested
            || self.rig.sweep.run.is_some()
            || self.rig.dynamics_run.run.is_some()
            || self.rig.sweep.releasing
        {
            return;
        }
        let max = self.ceiling().filter(|c| self.rig.stimulus.level.0 > c.0);
        self.rig.stimulus_idle();
        self.end_any_plan();
        self.warn(ac2_scene::stim_rows::disarmed_by_daemon(max));
    }
}
