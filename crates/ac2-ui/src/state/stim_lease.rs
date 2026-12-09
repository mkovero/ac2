//! This app's stimulus lease against the daemon's: what it has sent and not yet heard
//! answered, and the daemon's settings taken as the live ones while armed or playing.
//!
//! One rule set: while this client's lease is armed or playing, the daemon's settings are
//! the truth. The daemon stamps every generator state with its own revision and the lease it
//! belongs to; a reply and the mirror travel apart, so of the two the one with the higher
//! revision of this lease is the newest the app knows, whatever order they arrive in. A
//! change builds on the live settings, which nothing overwrites while one is on its way, so
//! they are what was last sent; once nothing is on its way the newest known come back, which
//! also undoes a refused change.

use super::*;

/// What this app has sent under its current lease and not yet heard answered.
#[derive(Debug, Default)]
pub(crate) struct LeaseBook {
    /// Settings sent with the arm or the generator's fire on its way: a change made before
    /// it lands is sent once it has.
    pub(super) phase_with: Option<GeneratorSettings>,
    /// Changes sent and not yet answered. While any is, the live settings are the last
    /// one sent, so nothing the daemon held before it is copied into them.
    pub(super) sets_in_flight: u32,
    /// The lease the arm's answer named: a generator state naming another is not this
    /// lease's.
    pub(super) lease: Option<Rev>,
    /// The daemon's newest generator state of this lease, from a reply or the mirror,
    /// whichever has the higher revision.
    pub(super) newest: Option<Generator>,
    /// The newest revision known when a run's set-up ended under this lease: a state up to
    /// it holds the run's settings, which never become the generator's own.
    pub(super) run_until: Option<Rev>,
}

impl LeaseBook {
    /// `g`, when it is of this lease and newer than any known: says whether it was.
    pub(super) fn know(&mut self, g: &Generator) -> bool {
        let newer = self.lease.is_some()
            && gen_mirror::holder(g).map(|l| l.lease) == self.lease
            && self.newest.as_ref().is_none_or(|n| g.rev > n.rev);
        if newer {
            self.newest = Some(g.clone());
        }
        newer
    }

    /// A generator state newer than any known of this lease that shows it ended or
    /// disarmed: another lease's, or this one's neither armed nor firing.
    pub(super) fn ended_by(&self, g: &Generator) -> bool {
        let Some(n) = &self.newest else {
            return false;
        };
        g.rev > n.rev
            && (gen_mirror::holder(g).map(|l| l.lease) != self.lease || !g.armed_or_firing())
    }
}

impl RigState {
    /// Every way the stimulus becomes idle: nothing is armed under this connection any more,
    /// so nothing sent under the last lease is waited on, and a late reply to it is not
    /// counted against the next.
    pub(super) fn stimulus_idle(&mut self) {
        self.stimulus.phase = StimPhase::Idle;
        self.due.lease = LeaseBook::default();
    }
}

impl AppState {
    /// The arm of `settings`: a new lease, waited on afresh. Changes of an earlier lease
    /// still on their way are answered before it (the link sends in order) and are not
    /// counted, since only an armed or playing phase counts replies. `from`: the measurement
    /// it is stored with once taken; with none, no measurement armed from before takes
    /// anything of this lease.
    pub(super) fn send_arm(
        &mut self,
        settings: GeneratorSettings,
        force: bool,
        from: Option<ArmedFrom>,
        out: &mut Vec<Request>,
    ) {
        self.send_arm_of(settings, None, force, from, out);
    }

    /// The arm of measurement `meas`'s generator (a sweep's or a dynamics run's), with the
    /// borrowed settings the bar shows; an arm while armed puts it in place of what was.
    pub(super) fn send_arm_meas(&mut self, meas: MeasId, force: bool, out: &mut Vec<Request>) {
        let settings = self.rig.stimulus.settings();
        self.send_arm_of(settings, Some(meas), force, None, out);
    }

    fn send_arm_of(
        &mut self,
        settings: GeneratorSettings,
        meas: Option<MeasId>,
        force: bool,
        from: Option<ArmedFrom>,
        out: &mut Vec<Request>,
    ) {
        self.rig.stimulus.armed_from = from;
        self.rig.stimulus.phase = StimPhase::Arming;
        self.rig.stimulus.arms_due += 1;
        self.rig.due.lease = LeaseBook {
            phase_with: Some(settings.clone()),
            ..LeaseBook::default()
        };
        out.push(Request::StimArm {
            settings,
            meas,
            force,
        });
    }

    /// Enter on the generator armed: it plays what is armed, a signal chosen since sent as
    /// a change first (the link sends in order, so the fire follows it).
    pub(super) fn send_fire(&mut self, out: &mut Vec<Request>) {
        if self.sync_generator_signal() {
            self.resend_stimulus(out);
        }
        let settings = self.rig.stimulus.settings();
        self.rig.stimulus.phase = StimPhase::FireRequested;
        self.rig.due.lease.phase_with = Some(settings);
        out.push(Request::StimFire);
    }

    /// An arm or a fire answered: a change made while it was on its way is sent now, at the
    /// phase that answer left.
    pub(super) fn send_change_made_meanwhile(&mut self, out: &mut Vec<Request>) {
        let Some(sent) = self.rig.due.lease.phase_with.take() else {
            return;
        };
        if sent != self.rig.stimulus.settings() {
            self.resend_stimulus(out);
        }
    }

    /// A change of the armed or playing settings, counted until its reply. It can never
    /// arm or fire: the daemon refuses it on a lease that is not armed.
    pub(super) fn send_stim_set(&mut self, settings: GeneratorSettings, out: &mut Vec<Request>) {
        self.rig.due.lease.sets_in_flight += 1;
        out.push(Request::StimSettings(settings));
    }

    /// A change answered: taken with the generator the daemon then holds, or refused with
    /// its words. Only a lease armed or playing counts it: one answered after its lease
    /// ended, or before a new arm landed, was sent under a lease that is gone. A refusal
    /// leaves the lease as the daemon holds it, taken back once nothing else is on its way;
    /// a refusal because the lease is not armed is the daemon's own disarm.
    pub(super) fn stim_set_answered(&mut self, answer: Result<&Generator, (StimRefusal, &str)>) {
        let counted = matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::FireRequested | StimPhase::Firing
        );
        if counted {
            let lease = &mut self.rig.due.lease;
            lease.sets_in_flight = lease.sets_in_flight.saturating_sub(1);
        }
        match answer {
            Ok(g) if counted => self.reply_taken(g),
            Ok(_) => {}
            Err((StimRefusal::NotArmed, _)) if counted => self.disarmed_by_daemon(),
            // A change sent before a disarm the app has already said: the same disarm.
            Err((StimRefusal::NotArmed, _)) if self.rig.stimulus.phase == StimPhase::Idle => {}
            Err((_, why)) => {
                if counted {
                    self.settle();
                }
                self.fault(ac2_scene::stim_bar::refused(why));
            }
        }
    }

    /// An arm, a fire or a change taken, with the generator its reply says the daemon
    /// holds: the live one when nothing else is on its way and it is the newest known.
    pub(super) fn reply_taken(&mut self, g: &Generator) {
        self.rig.due.lease.know(g);
        self.settle();
        // A disarm the mirror showed while this reply was on its way was passed over then
        // (nothing is judged while a call is): it is judged now, against the reply.
        self.follow_lease();
    }

    /// Nothing on its way, armed or playing: the live settings may be the daemon's again.
    fn settles(&self) -> bool {
        matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) && self.rig.due.lease.sets_in_flight == 0
    }

    /// With nothing on its way, the newest settings the daemon is known to hold become the
    /// live ones.
    fn settle(&mut self) {
        if !self.settles() {
            return;
        }
        // A run set up plays its measurement as this app borrowed it: its level and outputs
        // are this app's until stored with the measurement when it fires.
        if self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some() {
            return;
        }
        let lease = &self.rig.due.lease;
        let newest = lease
            .newest
            .as_ref()
            .filter(|g| lease.run_until.is_none_or(|r| g.rev > r))
            .and_then(gen_mirror::live)
            .and_then(|s| gen_mirror::Mirrored::of(s, self.daemon()));
        // A measurement's run never becomes the generator's own settings.
        let newest = newest.filter(|m| !m.run).and_then(|m| {
            let (signal, band) = m.signal?;
            Some(GeneratorSettings {
                signal,
                level: m.level,
                band,
                outputs: m.outputs,
            })
        });
        if let Some(m) = newest {
            self.take_settings(&m);
        }
    }

    /// The mirror's generator, when it is this lease's and newer than any reply: the live
    /// settings follow it once nothing is on its way. Another client's (another lease's)
    /// settings are never taken.
    pub(super) fn follow_mirror_settings(&mut self) {
        if !matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) {
            return;
        }
        let Some(g) = self.daemon().map(|s| s.generator.clone()) else {
            return;
        };
        if g.armed_or_firing() && self.rig.due.lease.know(&g) {
            self.settle();
        }
    }

    /// `m` as the live settings: the generator's own, kept for the rig's next run since
    /// the daemon took them.
    fn take_settings(&mut self, m: &GeneratorSettings) {
        let s = &mut self.rig.stimulus;
        s.level = m.level;
        s.outputs.clone_from(&m.outputs);
        if m.signal != self.generator_signal() {
            let s = &mut self.rig.stimulus;
            match m.signal {
                Signal::Pink => s.generator = SignalKind::Pink,
                Signal::White => s.generator = SignalKind::White,
                Signal::PeriodicPink { period } => {
                    s.generator = SignalKind::PeriodicPink;
                    if let Ok(p) = u32::try_from(period.0) {
                        s.period = p;
                    }
                }
                // The daemon keeps the sine as typed with its lock; what it plays is its
                // own state's `played`.
                Signal::Sine { freq, on_bin } => {
                    s.generator = SignalKind::Sine;
                    s.sine = SineSetting { freq, on_bin };
                }
            }
            self.sync_generator_signal();
        }
        if self.rig.stimulus.generator.noise() {
            self.rig.stimulus.band = m.band;
        }
        self.store_stimulus_prefs();
        self.remember_outputs();
    }

    /// The generator's outputs as the open output device's, for its next stream.
    pub(super) fn remember_outputs(&mut self) {
        if self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some() {
            return;
        }
        let Some(dev) = self.open_stream().map(|o| o.output_device.0.clone()) else {
            return;
        };
        if self.stim_bound_edit() {
            self.rig.stim_device = Some(dev);
            return;
        }
        let ticked = self.rig.stimulus.outputs.clone();
        let key = (self.rig.id, dev.clone());
        if self.prefs.outputs.get(&key) != Some(&ticked) {
            self.prefs.outputs.insert(key, ticked);
            self.prefs_dirty = true;
        }
        self.rig.stim_device = Some(dev);
    }

    /// Armed, playing, or on the way to either: a change is remembered once the daemon has
    /// it, as its mirror shows.
    pub(super) fn stimulus_sent(&self) -> bool {
        matches!(
            self.rig.stimulus.phase,
            StimPhase::Arming | StimPhase::Armed | StimPhase::FireRequested | StimPhase::Firing
        )
    }
}
