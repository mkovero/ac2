//! What the daemon says of this app's stimulus lease: armed, playing, a run started,
//! stopped, lost or refused.

use super::*;

impl AppState {
    /// One stimulus event on the rig shown: the phase follows it, and a stop of this app's
    /// that has landed takes the transfers it asked for with it.
    pub(super) fn stim_event(&mut self, s: StimEvent, out: &mut Vec<Request>) {
        let rev = match &s {
            StimEvent::Armed(g) | StimEvent::Fired(g) | StimEvent::Set(g) => Some(g.rev),
            StimEvent::Stopped(g) => g.as_ref().map(|g| g.rev),
            _ => None,
        };
        if rev.is_some() {
            let known = &mut self.rig.due.gens.shown_rev;
            *known = (*known).max(rev);
            match &s {
                StimEvent::Armed(_) => self.rig.due.gens.shown_said = StimPhase::Armed,
                StimEvent::Fired(_) => self.rig.due.gens.shown_said = StimPhase::Firing,
                StimEvent::Stopped(_) => self.rig.due.gens.shown_said = StimPhase::Idle,
                _ => {}
            }
        }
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
                self.rig.stimulus.lease_ended_by_session = false;
                // The lease this arm took: the mirror's states of any other are not ours.
                let lease = gen_mirror::own_lease(&taken, self.my_client_id()).map(|l| l.lease);
                self.rig.due.lease.lease = lease;
                self.send_change_made_meanwhile(out);
                self.reply_taken(&taken);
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
                // Firing already: the daemon's state showed it before this reply came.
                if matches!(
                    self.rig.stimulus.phase,
                    StimPhase::FireRequested | StimPhase::Firing
                ) {
                    self.rig.stimulus.phase = StimPhase::Firing;
                    self.send_change_made_meanwhile(out);
                    self.reply_taken(&taken);
                }
            }
            // A run started after a stop sent behind it: the stop ends it, and the bar says
            // the stop meanwhile. One no longer asked for was answered by the daemon's state.
            StimEvent::DynamicsStarted(_)
            | StimEvent::SweepStarted(_)
            | StimEvent::LevelStepsStarted(_)
                if self.rig.run_asked.is_none()
                    || self.rig.stimulus.phase == StimPhase::Stopping => {}
            StimEvent::LevelStepsStarted(run) => {
                self.run_answered();
                self.rig.stimulus.phase = StimPhase::Firing;
                self.rig.steps_run.run = Some(run.id);
                self.rig.steps_run.seen = Some(run.status.clone());
                self.toast(ac2_scene::distortion::level_steps::started_text(
                    &run.name,
                    run.played.len() * run.levels.len(),
                    run.dwell.0,
                ));
                self.follow_steps(out);
            }
            StimEvent::DynamicsStarted(run) => {
                self.run_answered();
                self.rig.stimulus.phase = StimPhase::Firing;
                self.rig.dynamics_run.run = Some(run.id);
                self.rig.dynamics_run.seen = Some(run.status.clone());
                self.toast(ac2_scene::stim_bar::dynamics_started(
                    &run.name,
                    run.longest.0,
                ));
                // The mirror may have shown the run's end before this reply arrived.
                self.follow_dynamics(out);
            }
            StimEvent::SweepStarted(run) => {
                self.run_answered();
                self.rig.stimulus.phase = StimPhase::Firing;
                self.rig.sweep.run = Some(run.id);
                self.rig.sweep.seen = Some(run.status.clone());
                self.toast(ac2_scene::stim_bar::sweep_started(
                    run.repeats,
                    run.sweep_duration.0 + run.post_roll.0,
                    super::steps_run::sweep_stop(&run.levels),
                ));
                self.follow_sweep(out);
            }
            StimEvent::SweepStored { meas, edit_rev } => {
                if let Some(s) = self.rig.run_sent.as_mut().filter(|s| s.meas == meas) {
                    s.stored = true;
                }
                if let Some(p) = &mut self.rig.sweep.plan
                    && p.meas == meas
                    && p.sent.is_some()
                {
                    p.stored = Some(edit_rev);
                }
            }
            // A change answered never moves the phase: the arm, the fire and the stop do.
            StimEvent::Set(taken) => self.stim_set_answered(Ok(&taken)),
            // Only the stop this app is waiting on acts: a second stop in flight (Esc after
            // Space), or one sent with nothing live, lands on what the first already did.
            StimEvent::Stopped(_) if self.rig.stimulus.phase != StimPhase::Stopping => {}
            StimEvent::Stopped(taken) => {
                let rev = taken.map(|g| g.rev);
                self.rig.stimulus_idle();
                // The mirror may still show the generator as this client left it: until one
                // as new as the stop's reply arrives, the bar says the stop and the keys
                // wait. One that new still showing this client is a same-name client.
                let mirrored = self.daemon().map(|s| s.generator.rev);
                self.rig.stimulus.stopped_unmirrored = match rev {
                    Some(r) => mirrored.is_none_or(|m| m < r),
                    None => self.shown_gen_state().is_some_and(|s| s.armed || s.firing),
                };
                self.rig.stimulus.stop_rev = rev.filter(|_| self.rig.stimulus.stopped_unmirrored);
                let announced = std::mem::take(&mut self.rig.stimulus.stop_announced);
                let transfers = self.stop_loopback_transfers(out);
                if !transfers.is_empty() {
                    self.toast(ac2_scene::stim_rows::stopped_with(&transfers));
                }
                let releasing = std::mem::take(&mut self.rig.sweep.releasing);
                let pending = std::mem::take(&mut self.rig.sweep.arm_after_stop);
                match self.rig.sweep.plan.take() {
                    Some(plan) if pending => self.arm_sweep(plan, out),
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
                // The app keeps its lease between runs, and a session it replaced ended
                // every lease: lost so, with nothing of this app's armed, arming or
                // playing, it took nothing away. Any other loss is a fault.
                let by_session = std::mem::take(&mut self.rig.stimulus.lease_ended_by_session);
                let held_for = self.own_stim() != OwnStim::Idle || self.rig.stimulus.arms_due > 0;
                self.rig.stimulus_idle();
                let me = self.my_client_id();
                if (self.daemon())
                    .is_some_and(|d| gen_mirror::own_lease(&d.generator, me).is_some())
                {
                    self.mirror_outdated();
                }
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_rev = None;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                self.rig.sweep.releasing = false;
                self.rig.sweep.arm_after_stop = false;
                self.end_sweep_mode();
                if held_for || !by_session {
                    self.fault(ac2_scene::stim_bar::lease_lost(&msg));
                }
            }
            StimEvent::Failed { call, why, msg } => self.stim_call_failed(call, why, &msg, out),
        }
    }

    /// A call refused: a change leaves the phase as it is; an arm, a fire, a stop or a run
    /// takes it back to where that call found it.
    fn stim_call_failed(
        &mut self,
        call: StimCall,
        why: StimRefusal,
        msg: &str,
        out: &mut Vec<Request>,
    ) {
        if why == StimRefusal::NoAnswer && (call == StimCall::Fire || run_refused::run_call(call)) {
            self.stim_unanswered(call, msg, out);
            return;
        }
        let phase = self.rig.stimulus.phase;
        // Sent again after an answer lost, and the first one plays: nothing was refused.
        // What plays may be another client's run, which this one was refused for.
        if phase == StimPhase::Firing
            && (call == StimCall::Fire
                || (run_refused::run_call(call)
                    && (self.rig.run_asked.is_none() || self.fired_here())))
        {
            return;
        }
        if run_refused::run_call(call) {
            self.rig.run_asked = None;
        }
        // The run's own arm: one overtaken by a stop and armed again is not the plan's.
        let arm =
            call == StimCall::Arm && phase == StimPhase::Arming && self.rig.stimulus.arms_due <= 1;
        if (arm || run_refused::run_call(call))
            && let Some(meas) = self.planned_meas()
        {
            self.run_call_refused(meas, why, msg);
        }
        match (call, why) {
            (StimCall::Set, _) => self.stim_set_answered(Err((why, msg))),
            // The daemon disarmed the lease before the fire or the run reached it: nothing
            // plays, and the app is idle as after any disarm of the daemon's.
            (
                StimCall::Fire
                | StimCall::SweepRun
                | StimCall::DynamicsRun
                | StimCall::LevelStepsRun,
                StimRefusal::NotArmed,
            ) if phase == StimPhase::FireRequested => {
                self.disarmed_by_daemon();
                // One that moved on since may show another client's arm after the disarm.
                if self.mirror_rev() == self.rig.due.gens.asked_at {
                    self.mirror_outdated();
                }
            }
            // The run's measurement changed since it was set up: it would play settings the
            // bar never showed, so the set-up ends and the stimulus disarms.
            (
                StimCall::SweepRun
                | StimCall::DynamicsRun
                | StimCall::LevelStepsRun
                | StimCall::MeasUpdate,
                StimRefusal::MeasChanged,
            ) if phase == StimPhase::FireRequested => {
                let name = self
                    .rig
                    .sweep
                    .plan
                    .as_ref()
                    .map(|p| p.name.clone())
                    .or_else(|| self.rig.dynamics_run.plan.as_ref().map(|p| p.name.clone()))
                    .or_else(|| self.rig.steps_run.plan.as_ref().map(|p| p.name.clone()))
                    .unwrap_or_default();
                self.rig.stimulus.phase = StimPhase::Armed;
                self.end_any_plan();
                self.stop_stimulus_here(out);
                self.warn(ac2_scene::stim_rows::plan_changed(&name));
            }
            // Nothing armed: a run set up for that arm is no longer what Space or Enter
            // would play. Refused behind a stop sent after it, the stop's answer decides.
            (StimCall::Arm, _) => {
                let due = &mut self.rig.stimulus.arms_due;
                *due = due.saturating_sub(1);
                if phase == StimPhase::Arming && *due == 0 {
                    self.rig.stimulus_idle();
                    self.end_any_plan();
                }
                self.stim_refused(why, msg);
            }
            // A failed stop leaves the truth to the mirror; the daemon's lease expiry fades
            // the output out if this client cannot reach it.
            (StimCall::Stop, _) => {
                self.rig.sweep.releasing = false;
                self.rig.stimulus.stopped_unmirrored = false;
                self.rig.stimulus.stop_rev = None;
                self.rig.stimulus.stop_announced = false;
                self.rig.stimulus.stop_transfers = false;
                if phase == StimPhase::Stopping && !self.stop_awaited(self.rig.due.gens.shown) {
                    self.stop_missed(out);
                }
                self.stim_refused(why, msg);
            }
            // A fire or a run is only sent from its own arm: refused, it is armed as it was,
            // and a change of the generator's own made meanwhile goes out as one.
            (
                StimCall::Fire
                | StimCall::SweepRun
                | StimCall::DynamicsRun
                | StimCall::LevelStepsRun,
                _,
            ) => {
                if phase == StimPhase::FireRequested {
                    self.rig.stimulus.phase = StimPhase::Armed;
                    self.rig.sweep.arm_after_stop = false;
                    self.send_change_made_meanwhile(out);
                }
                self.stim_refused(why, msg);
            }
            // The sweep's new settings refused: no run was sent, nothing played, and the
            // measurement is as it was, so the next Enter sends them again.
            (StimCall::MeasUpdate, _) => {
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

    /// The generators' last action is a fire of this client's.
    fn fired_here(&self) -> bool {
        (self.daemon())
            .and_then(|d| d.generator.last_action.as_ref())
            .is_some_and(|a| {
                a.action == ac2_proto::model::GenAction::Fire
                    && a.client.as_ref() == self.my_client_id()
            })
    }

    /// The daemon disarmed this client's lease: idle, any run set up ended, and said why.
    pub(super) fn disarmed_by_daemon(&mut self) {
        let max = self.ceiling().filter(|c| self.rig.stimulus.level.0 > c.0);
        self.rig.stimulus_idle();
        self.end_any_plan();
        self.warn(ac2_scene::stim_rows::disarmed_by_daemon(max));
    }
}
