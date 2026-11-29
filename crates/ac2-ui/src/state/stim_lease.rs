//! This app's stimulus lease against the daemon's: what it has sent and not yet heard
//! answered, and the daemon's settings taken as the live ones while armed or playing.
//!
//! One rule set: while this client's lease is armed or playing, the daemon's settings are
//! the truth, copied into the live settings on each mirror while no change is on its way.
//! A change builds on the live settings, which nothing overwrites while one is on its way,
//! so they are what was last sent. A refused change is never undone by hand: once nothing is
//! on its way the daemon's settings come back, from its newest answer or else the mirror.
//!
//! A reply and the mirror travel apart, so a mirror published before a change was taken can
//! arrive after its reply. The reply's settings are therefore expected: a mirror that differs
//! from them but equals the mirror before it is older and is passed over; one that differs
//! from both is the daemon changing them itself (a lowered max, a field it normalised) and is
//! taken.

use super::*;

/// What this app has sent under its current lease and not yet heard answered.
#[derive(Debug, Default)]
pub(crate) struct LeaseBook {
    /// Settings sent with the arm or the generator's fire on its way: a change made before
    /// it lands is sent once it has.
    pub(super) phase_with: Option<GeneratorSettings>,
    /// Changes sent and not yet answered. While any is, a mirror may predate it, so none is
    /// copied into the live settings.
    pub(super) sets_in_flight: u32,
    /// The mirror has shown this client's lease armed or playing since the arm: only then
    /// does a mirror without it mean the daemon disarmed it (an older mirror may arrive after
    /// the arm's reply).
    pub(super) seen: bool,
    /// The settings the newest accepted reply says the daemon holds, until a mirror shows
    /// them or shows the daemon changing them itself.
    pub(super) expected: Option<GeneratorSettings>,
    /// The settings of the last mirror of this lease armed or playing.
    pub(super) mirrored: Option<GeneratorSettings>,
    /// Armed for a sweep or dynamics run, and no change of the generator's own taken since:
    /// what the daemon holds is the run's, never to become the generator's own.
    pub(super) run_held: bool,
    /// The place in the changes on their way of the first of the generator's own sent
    /// since the run's: its acceptance ends `run_held`.
    pub(super) own_set_at: Option<u32>,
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
    /// counted, since only an armed or playing phase counts replies.
    pub(super) fn send_arm(
        &mut self,
        settings: GeneratorSettings,
        force: bool,
        out: &mut Vec<Request>,
    ) {
        self.rig.stimulus.phase = StimPhase::Arming;
        self.rig.stimulus.arms_due += 1;
        self.rig.due.lease = LeaseBook {
            phase_with: Some(settings.clone()),
            run_held: self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some(),
            ..LeaseBook::default()
        };
        out.push(Request::StimArm { settings, force });
    }

    /// Enter on the generator armed: it plays the settings as they are now.
    pub(super) fn send_fire(&mut self, out: &mut Vec<Request>) {
        self.sync_generator_signal();
        let settings = self.rig.stimulus.settings();
        self.rig.stimulus.phase = StimPhase::FireRequested;
        self.rig.due.lease.phase_with = Some(settings.clone());
        out.push(Request::StimFire(settings));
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

    /// A change of the armed or playing settings, counted until its reply.
    pub(super) fn send_stim_set(
        &mut self,
        settings: GeneratorSettings,
        firing: bool,
        out: &mut Vec<Request>,
    ) {
        let plan = self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some();
        let lease = &mut self.rig.due.lease;
        lease.sets_in_flight += 1;
        if lease.run_held && !plan && lease.own_set_at.is_none() {
            lease.own_set_at = Some(lease.sets_in_flight);
        }
        out.push(Request::StimSet(GeneratorDesired {
            settings,
            armed: true,
            firing,
        }));
    }

    /// A change answered: taken with the settings the daemon then holds, or refused with its
    /// words. Only a lease armed or playing counts it: one answered after its lease ended, or
    /// before a new arm landed, was sent under a lease that is gone. A refusal leaves the
    /// lease as the daemon holds it, taken back once nothing else is on its way.
    pub(super) fn stim_set_answered(&mut self, answer: Result<Option<GeneratorSettings>, &str>) {
        let counted = matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::FireRequested | StimPhase::Firing
        );
        if counted {
            let lease = &mut self.rig.due.lease;
            lease.sets_in_flight = lease.sets_in_flight.saturating_sub(1);
            if let Some(at) = &mut lease.own_set_at {
                *at = at.saturating_sub(1);
                if *at == 0 {
                    lease.own_set_at = None;
                    lease.run_held &= answer.is_err();
                }
            }
        }
        match answer {
            Ok(taken) if counted => self.reply_taken(taken),
            Ok(_) => {}
            Err(why) => {
                if counted {
                    self.settle_refused();
                }
                self.fault(ac2_scene::stim_bar::refused(why));
            }
        }
    }

    /// An arm, a fire or a change taken, with the settings its reply says the daemon holds:
    /// expected from now on, and the live ones when nothing else is on its way.
    pub(super) fn reply_taken(&mut self, taken: Option<GeneratorSettings>) {
        let Some(g) = taken else {
            return;
        };
        // The mirror showing it came first: nothing later will, so it is remembered now.
        let mirrored = self.rig.due.lease.mirrored.as_ref() == Some(&g);
        self.rig.due.lease.expected = (!mirrored).then(|| g.clone());
        if self.settles() {
            self.take_settings(&g, mirrored);
        }
    }

    /// Nothing on its way, armed or playing: the live settings may be the daemon's again.
    fn settles(&self) -> bool {
        matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) && self.rig.due.lease.sets_in_flight == 0
    }

    /// A refusal with nothing else on its way: the daemon's newest answer, else its mirror.
    fn settle_refused(&mut self) {
        if !self.settles() {
            return;
        }
        match self.rig.due.lease.expected.clone() {
            Some(g) => self.take_settings(&g, false),
            None => self.follow_mirror_settings(),
        }
    }

    /// The daemon's settings as the live ones: while this client's lease is armed or
    /// playing (as both the phase and the mirror say), no change is on its way, and the
    /// mirror is not older than the newest reply. Another client's settings are never
    /// taken.
    pub(super) fn follow_mirror_settings(&mut self) {
        if !matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) || !self.mirror_lease_mine()
        {
            return;
        }
        let Some(m) = self.daemon().and_then(|s| s.generator.settings.clone()) else {
            return;
        };
        let lease = &mut self.rig.due.lease;
        let before = lease.mirrored.replace(m.clone());
        if lease.sets_in_flight > 0 {
            return;
        }
        if let Some(e) = &lease.expected {
            if *e != m && before.as_ref() == Some(&m) {
                return;
            }
            lease.expected = None;
        }
        self.take_settings(&m, true);
    }

    /// `m` as the live settings: under a sweep or dynamics run set up, the run's borrowed
    /// settings, the generator's own never touched. `remember`: the daemon's state shows
    /// them, so they are kept for the rig's next run.
    ///
    /// A run's settings never become the generator's own: with no plan, nothing is taken
    /// while the daemon may still hold the run's (no change of the generator's own taken
    /// since its arm), nor a sweep at all.
    fn take_settings(&mut self, m: &GeneratorSettings, remember: bool) {
        let plan = self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some();
        if !plan && (self.rig.due.lease.run_held || matches!(m.signal, Signal::Ess { .. })) {
            return;
        }
        let s = &mut self.rig.stimulus;
        s.level = m.level;
        s.outputs.clone_from(&m.outputs);
        if plan {
            s.signal = m.signal;
            return;
        }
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
                // A sine set on a bin is sent moved there: the daemon's frequency is a bin's
                // (perhaps of an FFT since changed), never the one typed.
                Signal::Sine { freq } => {
                    s.generator = SignalKind::Sine;
                    if !s.sine.on_bin {
                        s.sine.freq = freq;
                    }
                }
                // Never reached: a sweep without its plan is not taken (above).
                Signal::Ess { .. } => {}
            }
            self.sync_generator_signal();
        }
        if self.rig.stimulus.generator.noise() {
            self.rig.stimulus.band = m.band;
        }
        if remember {
            self.store_stimulus_prefs();
            self.remember_outputs();
        }
    }

    /// The generator's outputs as the open output device's, for its next stream.
    pub(super) fn remember_outputs(&mut self) {
        if self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some() {
            return;
        }
        let Some(dev) = self.open_stream().map(|o| o.output_device.0.clone()) else {
            return;
        };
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
