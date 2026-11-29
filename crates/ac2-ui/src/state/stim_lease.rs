//! This app's stimulus lease against the daemon's: what it has sent and not yet heard
//! answered, and the daemon's settings taken as the live ones while armed or playing.
//!
//! One rule set: while this client's lease is armed or playing, the daemon's settings are
//! the truth, copied into the live settings on each mirror while no change is on its way.
//! A change builds on the live settings, which nothing overwrites while one is on its way,
//! so they are what was last sent. A refused change is never undone by hand: once nothing is
//! on its way the daemon's settings come back with the mirror.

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
        self.rig.due.lease = LeaseBook {
            phase_with: Some(settings.clone()),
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
        self.rig.due.lease.sets_in_flight += 1;
        out.push(Request::StimSet(GeneratorDesired {
            settings,
            armed: true,
            firing,
        }));
    }

    /// A change answered (`refused` with the daemon's words). Only a lease armed or playing
    /// counts it: one answered after its lease ended, or before a new arm landed, was sent
    /// under a lease that is gone. A refusal leaves the lease as the daemon holds it, which
    /// the mirror shows once nothing else is on its way.
    pub(super) fn stim_set_answered(&mut self, refused: Option<&str>) {
        let phase = self.rig.stimulus.phase;
        if matches!(
            phase,
            StimPhase::Armed | StimPhase::FireRequested | StimPhase::Firing
        ) {
            let n = &mut self.rig.due.lease.sets_in_flight;
            *n = n.saturating_sub(1);
        }
        if let Some(why) = refused {
            self.follow_mirror_settings();
            self.fault(ac2_scene::stim_bar::refused(why));
        }
    }

    /// The daemon's settings as the live ones: while this client's lease is armed or
    /// playing (as both the phase and the mirror say) and no change is on its way. Under a
    /// sweep or dynamics run set up, the run's borrowed settings; the generator's own are
    /// never touched. Another client's settings are never taken.
    pub(super) fn follow_mirror_settings(&mut self) {
        if !matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) || self.rig.due.lease.sets_in_flight > 0
            || !self.mirror_lease_mine()
        {
            return;
        }
        let Some(m) = self.daemon().and_then(|s| s.generator.settings.clone()) else {
            return;
        };
        let plan = self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some();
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
                Signal::Sine { freq } => {
                    s.generator = SignalKind::Sine;
                    s.sine.freq = freq;
                }
                // A sweep is never the generator's own: what it plays next is still its own
                // choice.
                Signal::Ess { .. } => {}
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
