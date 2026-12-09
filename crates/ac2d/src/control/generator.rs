//! The generator (Q6): stimulus lease, audit log, mute checks and `gen.arm` / `gen.fire` /
//! `gen.settings`.

use std::time::Instant;

use ac2_audio::{Gain, Generation, GeneratorHandle, OutputState, Slot};
use ac2_core::generator::{
    Generator as CoreGenerator, GeneratorConfig, Signal as CoreSignal, dbfs_to_rms,
};
use ac2_proto::event::Change;
use ac2_proto::model::MeasKind;
use ac2_proto::model::{
    GenAction, GenAudit, GeneratorSettings, Lease as WireLease, Signal, SweepFailure, SweepStatus,
};
use ac2_proto::units::{LeaseToken, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use crate::conv;
use crate::stimulus::{CoreSource, controlled_level};
use crate::util::{internal, invalid, perr_detail, random_u64, random_u128, refused, wall_ns};

use super::gen_model::Gen;
use super::{Control, Lease, SourceKey, bin_lock, gen_err, lease_required};
use crate::route::Peer;

/// A client as the audit names it: its id and the pair it came in on, since a network
/// key's name may read like a local client's id.
pub(super) fn describe(p: &Peer) -> String {
    match p.curve() {
        None => format!("{} (local)", p.id().0),
        Some((name, key)) => format!("{name} (network, key {})", key.fingerprint()),
    }
}
use crate::jobs::finder::GeneratorEdge;
use crate::jobs::{JobCmd, SineTone};

/// Fires `h`'s slot 0 source of `generation` at unity gain under a gate open until
/// `deadline`; says whether it starts sounding (it was silent or fading out).
pub(super) fn start_output(
    h: &mut GeneratorHandle,
    generation: Generation,
    deadline: Instant,
) -> Result<bool, ProtoError> {
    let starts = !matches!(
        h.state(Slot::FIRST),
        OutputState::Active | OutputState::FadingIn
    );
    h.set_gain(Slot::FIRST, Gain::UNITY);
    h.fire(Slot::FIRST, generation, Some(deadline))
        .map_err(|e| match e {
            ac2_audio::SlotError::Level(l) => refused(l.to_string()),
            e => internal(e.to_string()),
        })?;
    Ok(starts)
}

/// The frequency (Hz) the generator's firing sine plays: the bin the lock put it on, or
/// as typed; `None` when it is silent or plays anything else (noise, a sweep).
pub(super) fn firing_sine(g: &Gen) -> Option<f64> {
    match g.settings.as_ref().filter(|_| g.firing)?.signal {
        Signal::Sine { .. } => g.played.map(|p| p.freq.0),
        Signal::White | Signal::Pink | Signal::PeriodicPink { .. } | Signal::Ess { .. } => None,
    }
}

/// What tells two sources apart: a sine's lock is not one of them, since the lock only
/// moves its frequency, which the playing source follows in place.
fn source_key(st: &GeneratorSettings) -> SourceKey {
    let signal = match st.signal {
        Signal::Sine { freq, .. } => Signal::Sine {
            freq,
            on_bin: false,
        },
        s => s,
    };
    SourceKey {
        signal,
        band: st.band,
    }
}

/// `signal`, a sine, at the frequency the lock plays it at.
fn at_played(signal: CoreSignal, played: Option<ac2_proto::model::Played>) -> CoreSignal {
    match (signal, played) {
        (CoreSignal::Sine { .. }, Some(p)) => CoreSignal::Sine { freq_hz: p.freq.0 },
        (s, _) => s,
    }
}

/// The sine the generator is firing with the round trip a change of it takes to reach the
/// inputs; `None` as for [`firing_sine`].
pub(super) fn firing_tone(g: &Gen, state: &ac2_proto::model::State) -> Option<SineTone> {
    let hz = firing_sine(g)?;
    let latency = state.stream.open.as_ref().map_or(0, |o| {
        let device = match &o.stated_latency {
            Some(l) => u64::from(l.input_frames) + u64::from(l.output_frames),
            // A backend stating no frame counts: a quarter second covers any device buffering
            // the analysis would otherwise mistake for the new sine.
            None => u64::from(o.sample_rate_hz) / 4,
        };
        // Audio meeting a remote input waits for it: every input then reaches the jobs
        // that much after it was captured, older than the firing.
        let link = state.remote.link_offset.map_or(0, |s| {
            (s.0.max(0.0) * f64::from(o.sample_rate_hz)).ceil() as u64
        });
        device + link
    });
    Some(SineTone { hz, latency })
}

impl Control {
    pub(super) fn audit(&self, g: &mut Gen, action: GenAction, client: Option<&Peer>) {
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "generator {action:?} by {}",
            client.map_or_else(|| "daemon".to_owned(), describe)
        );
        g.last_action = Some(GenAudit {
            action,
            client: client.map(|c| c.id().clone()),
            // A stop names the generator as it played before it, which `g` no longer does.
            r#gen: g
                .audit_key(action)
                .or_else(|| self.generator.audit_key(action)),
            at: WallNs(wall_ns()),
        });
    }

    pub(super) fn wire_lease(&self, token: LeaseToken) -> WireLease {
        WireLease {
            lease_token: token,
            expires_in_ms: u32::try_from(self.s.lease_expiry.as_millis()).unwrap_or(u32::MAX),
            lease: self.generator.lease.unwrap_or_default(),
        }
    }

    pub(super) fn lease_check(&self, client: &Peer, token: LeaseToken) -> Result<(), ProtoError> {
        match &self.out.lease {
            Some(l) if l.token == token && l.owner == *client && l.deadline > Instant::now() => {
                Ok(())
            }
            _ => Err(lease_required()),
        }
    }

    // Only slot 0 has a user, so its state is the output's: this and `stop_output` read
    // any slot's state once a second slot plays.
    /// Whether `gen.stop` has anything to stop: the generator armed or firing, a sweep or
    /// dynamics run under way, a loopback burst, or the output still sounding.
    pub(super) fn generator_active(&self) -> bool {
        let g = &self.generator;
        g.armed
            || g.firing
            || self.pending.detecting.is_some()
            || self.sweep.is_some()
            || self.dynamics.is_some()
            || self
                .stream
                .as_ref()
                .is_some_and(|rt| rt.gen_handle.state(Slot::FIRST) != OutputState::Silent)
    }

    /// Fades the output out and hands its source back, a loopback detection's burst with
    /// it: whatever stops the stimulus (`gen.stop`, a lease released, expired or taken over)
    /// stops every sound the rig makes for a client.
    pub(super) fn stop_output(&mut self) {
        if let Some(d) = &self.pending.detecting {
            d.cut.set();
        }
        // Cut is silent for the state: its fade-out is the burst's own. The burst's end is
        // published here, since a caller with nothing armed commits nothing of its own.
        if self.pending.detecting.is_some() && self.generator.detecting {
            let mut g = self.generator.clone();
            g.detecting = false;
            self.commit_gen(g);
        }
        let sounding = self
            .stream
            .as_ref()
            .is_some_and(|rt| rt.gen_handle.state(Slot::FIRST) != OutputState::Silent);
        if let Some(rt) = &self.stream {
            rt.gen_handle.stop_all();
        }
        if sounding {
            self.generator_edge(GeneratorEdge::Stopped);
        }
        self.out.level = None;
        self.out.source = None;
        self.out.tone_ctl = None;
        self.out.generation = None;
    }

    /// Tells every transfer job the generator started or stopped: it places the edge in the
    /// audio a delay find reads.
    pub(super) fn generator_edge(&self, edge: GeneratorEdge) {
        for (id, j) in &self.jobs {
            if self
                .meas(*id)
                .is_ok_and(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
            {
                j.send(JobCmd::GeneratorEdge(edge));
            }
        }
    }

    /// Tells every spectrum job which sine the generator fires now, when that changed.
    /// Called on every commit of the generator's state, the one place every start, stop,
    /// expiry, recovery and sweep passes: the state says firing exactly while the output
    /// sounds. Only spectrum jobs read a sine.
    pub(super) fn sync_tone(&mut self) {
        let tone = firing_tone(&self.generator, self.store.state());
        if tone == self.out.tone {
            return;
        }
        self.out.tone = tone;
        for (id, j) in &self.jobs {
            if self
                .meas(*id)
                .is_ok_and(|m| matches!(m.config.kind, MeasKind::Spectrum { .. }))
            {
                j.send(JobCmd::Tone(tone));
            }
        }
    }

    pub(super) fn check_lease(&mut self, now: Instant) {
        if self.out.lease.as_ref().is_some_and(|l| l.deadline <= now) {
            self.end_lease("expired");
        }
    }

    /// The control loop was blocked since `since` in a backend call (opening a stream):
    /// the lease holder's refreshes waited unanswered meanwhile, which is no sign it walked
    /// away, so that time does not count against its lease. Only the lease moves: every
    /// call that blocks closes or replaces the stream the gate guards, so no stimulus plays
    /// on through the excused time.
    pub(super) fn excuse_blocked(&mut self, since: Instant) {
        if let Some(l) = &mut self.out.lease {
            l.deadline += since.elapsed();
        }
    }

    /// The network went off, moved or failed: a network client holding the lease can no
    /// longer refresh or stop it, so its stimulus must not play on for the rest of the lease.
    pub(super) fn drop_network_lease(&mut self) {
        if self.out.lease.as_ref().is_some_and(|l| !l.owner.is_local()) {
            self.end_lease("ended with the network");
        }
    }

    /// Client key `key` was revoked or made a viewer: its connections are cut, so a lease
    /// it holds ends now for the same reason (a viewer never holds the lease).
    pub(super) fn drop_lease_of_key(&mut self, key: &ac2_zmq::PublicKey) {
        if self
            .out
            .lease
            .as_ref()
            .is_some_and(|l| l.owner.curve().is_some_and(|(_, k)| k == key))
        {
            self.end_lease("ended with its key revoked or made a viewer");
        }
    }

    /// Takes the lease away from its holder: output faded out, disarmed, audited as an
    /// expiry of that owner's lease.
    fn end_lease(&mut self, why: &str) {
        let owner = self.out.lease.take().map(|l| l.owner);
        tracing::warn!(
            "stimulus lease of {} {why}: output muted",
            owner.as_ref().map_or_else(|| "?".to_owned(), describe)
        );
        self.abort_runs(SweepFailure::LeaseExpired, "the stimulus lease expired");
        self.stop_output();
        let mut g = self.generator.clone();
        g.owner = None;
        g.owner_local = false;
        g.armed = false;
        g.firing = false;
        self.audit(&mut g, GenAction::Expiry, owner.as_ref());
        self.commit_gen(g);
    }

    /// The output path muted itself on an expired gate, or never started a fire: whatever
    /// the control side believed, the stimulus is silent, so the state must not say firing.
    /// A trip disarms with an expiry audit, and the lease goes with it; a dropped fire of
    /// the source in place stops the generator, armed still.
    pub(super) fn check_muted(&mut self) {
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let tripped = rt.gen_handle.take_tripped(Slot::FIRST);
        let dropped = rt
            .gen_handle
            .take_dropped(Slot::FIRST)
            .is_some_and(|g| Some(g) == self.out.generation);
        if !self.generator.firing {
            return;
        }
        if dropped && !tripped {
            self.fire_dropped();
            return;
        }
        if !tripped {
            return;
        }
        let owner = self.out.lease.take().map(|l| l.owner);
        tracing::warn!(
            "stimulus lease of {} expired: output muted",
            owner.as_ref().map_or_else(|| "?".to_owned(), describe)
        );
        self.abort_runs(SweepFailure::LeaseExpired, "the stimulus lease expired");
        self.stop_output();
        let mut g = self.generator.clone();
        g.owner = None;
        g.owner_local = false;
        g.armed = false;
        g.firing = false;
        self.audit(&mut g, GenAction::Expiry, owner.as_ref());
        self.commit_gen(g);
    }

    /// The samples the open stream's output path limited, into the state when the count
    /// moved. Read at the keepalive's pace: a level path gone wrong limits every block, and
    /// one commit per keepalive keeps the state from flooding every client meanwhile.
    pub(super) fn check_limited(&mut self) {
        let n = self
            .stream
            .as_ref()
            .map_or(0, |rt| rt.gen_handle.limited_samples());
        if n != self.generator.limited {
            let mut g = self.generator.clone();
            g.limited = n;
            self.commit_gen(g);
        }
    }

    /// Injected faults: a stop of the output path's own overtakes the fire just issued, or
    /// an output limit tightened far below it.
    #[cfg(feature = "fault-injection")]
    pub(super) fn overtake_fault(&self) {
        if crate::fault::take_overtake_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
        {
            rt.gen_handle.stop(Slot::FIRST);
        }
        if crate::fault::take_clamp_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
            && let Ok(tiny) = ac2_audio::MaxLevel::from_peak_db(-90.0)
        {
            rt.gen_handle.set_max_level(tiny);
        }
    }

    /// The output path dropped the fire of the source in place (a stop overtook it, or the
    /// source never reached the callback): nothing sounds, so the generator is no longer
    /// firing; it stays armed, so a new fire can try again.
    fn fire_dropped(&mut self) {
        tracing::warn!("the output path dropped the generator's fire: it did not start");
        self.abort_runs(SweepFailure::Stopped, "the stimulus did not start");
        self.stop_output();
        self.firing_lost();
    }

    /// The output is silent though the state says firing: no longer firing, still armed.
    fn firing_lost(&mut self) {
        let mut g = self.generator.clone();
        g.firing = false;
        self.audit(&mut g, GenAction::Stop, None);
        self.commit_gen(g);
    }

    pub(super) fn gen_acquire(
        &mut self,
        client: &Peer,
        force: bool,
    ) -> Result<ReplyBody, ProtoError> {
        self.check_lease(Instant::now());
        let mut g = self.generator.clone();
        // Ownership is bound to the authenticated key, but a lease belongs to one client
        // instance: the one holding its token. An acquisition carries no token, so it is
        // always a new instance (a reconnect, or another process with the same key) and
        // must never inherit armed or firing output it did not set. Whatever the old lease
        // drove fades out and disarms first; the new holder arms and fires explicitly.
        let action = match &self.out.lease {
            Some(l) if l.owner != *client && !force => {
                return Err(perr_detail(
                    ErrorCode::LeaseHeld,
                    format!("{} holds the stimulus lease", l.owner.id().0),
                    ErrorDetail::LeaseHeld {
                        owner: l.owner.id().clone(),
                    },
                ));
            }
            Some(l) if l.owner != *client => GenAction::Force,
            _ => GenAction::Acquire,
        };
        if self.out.lease.is_some() || g.armed || g.firing {
            let why = if action == GenAction::Force {
                "another client took the stimulus over"
            } else {
                "the stimulus lease was acquired again"
            };
            self.abort_runs(SweepFailure::Stopped, why);
            self.stop_output();
            g.armed = false;
            g.firing = false;
            g.detecting = self.generator.detecting;
        }
        let token = LeaseToken(random_u128());
        let deadline = Instant::now() + self.s.lease_expiry;
        self.out.lease = Some(Lease {
            token,
            owner: client.clone(),
            deadline,
        });
        g.owner = Some(client.id().clone());
        g.owner_local = client.is_local();
        // No lease id: the commit names the new lease by its rev.
        g.lease = None;
        self.audit(&mut g, action, Some(client));
        self.commit_gen(g);
        Ok(ReplyBody::Lease(self.wire_lease(token)))
    }

    /// What every generator command checks of `st` before the generator takes it: a finite
    /// level under the max, at least one output, each listed once and of the stream, a
    /// signal the core builds.
    fn check_settings(&self, st: &GeneratorSettings) -> Result<CoreSignal, ProtoError> {
        if !st.level.0.is_finite() {
            return Err(invalid("level must be finite"));
        }
        if st.level.0 > self.s.ceiling_dbfs {
            return Err(refused(format!(
                "{:.1} dBFS is above the global maximum {:.1} dBFS",
                st.level.0, self.s.ceiling_dbfs
            )));
        }
        for (i, o) in st.outputs.iter().enumerate() {
            if st.outputs[..i].contains(o) {
                return Err(invalid(format!("output {o} listed twice")));
            }
        }
        if st.outputs.is_empty() {
            return Err(invalid("no output channels"));
        }
        let signal = conv::signal(st.signal).ok_or_else(|| invalid("invalid signal"))?;
        if let Some(rt) = &self.stream
            && let Some(o) = st.outputs.iter().find(|o| **o >= rt.output_channels)
        {
            return Err(invalid(format!(
                "output {o} is not an output of the stream"
            )));
        }
        Ok(signal)
    }

    /// A run plays the generator: no command of the generator's own may change it.
    fn check_no_run(&self) -> Result<(), ProtoError> {
        if self
            .sweep
            .as_ref()
            .is_some_and(|s| matches!(s.run.status, SweepStatus::Playing { .. }))
        {
            return Err(refused(
                "a sweep is playing: stop it (gen.stop) or let it finish",
            ));
        }
        if self.dynamics.as_ref().is_some_and(|d| d.run.active()) {
            return Err(refused(
                "a dynamics run is playing: stop it (gen.stop) or let it finish",
            ));
        }
        Ok(())
    }

    /// The lease's deadline moved out by a command under it.
    fn refresh_deadline(&mut self) -> Instant {
        let deadline = Instant::now() + self.s.lease_expiry;
        if let Some(l) = &mut self.out.lease {
            l.deadline = deadline;
        }
        deadline
    }

    /// Plays `st` on the stream: a new source when the signal or band changed (or nothing
    /// plays), else the playing source at the new level.
    fn sound(
        &mut self,
        st: &GeneratorSettings,
        signal: CoreSignal,
        deadline: Instant,
    ) -> Result<(), ProtoError> {
        let ready = self.ready_sound(st, signal)?;
        self.play(ready, st, deadline)
    }

    /// Every reason `st` cannot play, checked before anything changes: no stream, a
    /// detection's burst, a signal the generator refuses, a peak past the output limit. A
    /// new source is built here, so playing it only hands it over.
    fn ready_sound(&self, st: &GeneratorSettings, signal: CoreSignal) -> Result<Ready, ProtoError> {
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to emit on"));
        };
        if self.pending.detecting.is_some() {
            return Err(refused(
                "a loopback detection is playing its burst; fire once it is done",
            ));
        }
        let key = source_key(st);
        let admits = |crest: f64| {
            if self
                .s
                .max_level
                .admits_peak(dbfs_to_rms(st.level.0) * crest)
            {
                Ok(())
            } else {
                Err(refused("the signal's peak would exceed the output limit"))
            }
        };
        match &self.out.level {
            Some((lc, crest)) if self.out.source == Some(key) => {
                admits(*crest)?;
                lc.check_level_dbfs(st.level.0).map_err(gen_err)?;
                Ok(Ready::Level)
            }
            _ => {
                let g = CoreGenerator::new(&GeneratorConfig {
                    signal,
                    sample_rate: f64::from(rt.sample_rate),
                    seed: random_u64(),
                    band: conv::band_limit(st.band),
                    level_dbfs: st.level.0,
                    ceiling_dbfs: self.s.ceiling_dbfs,
                })
                .map_err(gen_err)?;
                admits(g.crest_factor())?;
                Ok(Ready::Source(Box::new(g), key))
            }
        }
    }

    /// `ready` on the stream, its checks passed: the new source handed over, or the playing
    /// one at `st`'s level.
    fn play(
        &mut self,
        ready: Ready,
        st: &GeneratorSettings,
        deadline: Instant,
    ) -> Result<(), ProtoError> {
        let rt = self.stream.as_mut().ok_or_else(|| refused("no stream"))?;
        match ready {
            Ready::Source(g, key) => {
                let crest = g.crest_factor();
                let lc = g.level_control();
                let tone = g.tone_control();
                let level = controlled_level(&g, st.level.0, self.s.ceiling_dbfs);
                // A fresh generation: the slot plays it only once this fire is taken, and
                // the old source fades out first.
                let generation = rt
                    .gen_handle
                    .set_source(Slot::FIRST, Box::new(CoreSource(*g)), level)
                    .map_err(|e| internal(e.to_string()))?;
                self.out.level = Some((lc, crest));
                self.out.tone_ctl = tone;
                self.out.source = Some(key);
                self.out.generation = Some(generation);
                match start_output(&mut rt.gen_handle, generation, deadline) {
                    Ok(starts) => {
                        #[cfg(feature = "fault-injection")]
                        self.overtake_fault();
                        if starts {
                            self.generator_edge(GeneratorEdge::Started);
                        }
                    }
                    Err(e) => {
                        // The source is queued but will never be fired: silence the slot
                        // and forget it, so nothing reads as in place.
                        self.stop_output();
                        return Err(e);
                    }
                }
            }
            Ready::Level => {
                if self.out.generation.is_none() {
                    return Err(internal("no source in place to set the level of"));
                }
                rt.gen_handle
                    .set_level(Slot::FIRST, dbfs_to_rms(st.level.0))
                    .map_err(|e| refused(e.to_string()))?;
                // The source in place keeps its fire; only its gate moves. A fire per level
                // step would fill the fire ring under a dragged level.
                rt.gen_handle.refresh(Slot::FIRST, deadline);
            }
        }
        Ok(())
    }

    /// `gen.arm`: armed with `settings`, silent (a firing generator fades out).
    pub(super) fn gen_arm(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        settings: GeneratorSettings,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        self.check_settings(&settings)?;
        self.check_no_run()?;
        self.refresh_deadline();
        // The stream carries every stream output: arming routes the generator (and
        // connects the chosen outputs) without reopening it, so the stream, its jobs and
        // every port connection stay as they are.
        if let Some(rt) = self.stream.as_mut() {
            rt.set_routes(&settings.outputs)?;
        }
        self.stop_output();
        let mut g = self.generator.clone();
        g.armed = true;
        g.firing = false;
        g.settings = Some(settings);
        self.audit(&mut g, GenAction::Arm, Some(client));
        self.commit_generator(g)
    }

    /// `gen.fire`: the armed settings, played.
    pub(super) fn gen_fire(
        &mut self,
        client: &Peer,
        token: LeaseToken,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        let held = self.generator.clone();
        let settings = match (&held.settings, held.armed) {
            (Some(s), true) => s.clone(),
            _ => return Err(not_armed("fire")),
        };
        let signal = self.check_settings(&settings)?;
        self.check_no_run()?;
        // A fire trusts the clocks anew: what a fit showed of the last one is forgotten.
        self.out.lock_off.clear();
        let played = bin_lock::resolve(self.store.state(), &settings, &self.out.lock_off).0;
        let signal = at_played(signal, played);
        let deadline = self.refresh_deadline();
        // Armed with no stream open, the routes were never set: a stream opened since
        // carries the generator on no output until they are.
        if let Some(rt) = self.stream.as_mut() {
            rt.set_routes(&settings.outputs)?;
        }
        self.sound(&settings, signal, deadline)?;
        let mut g = self.generator.clone();
        let was = g.firing;
        g.firing = true;
        self.audit(
            &mut g,
            if was { GenAction::Set } else { GenAction::Fire },
            Some(client),
        );
        self.commit_generator(g)
    }

    /// `gen.settings`: new settings for the armed (or firing) generator, which stays as
    /// armed and as firing as it was.
    pub(super) fn gen_settings(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        settings: GeneratorSettings,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        if !self.generator.armed {
            return Err(not_armed("change the settings of"));
        }
        let signal = self.check_settings(&settings)?;
        self.check_no_run()?;
        let deadline = self.refresh_deadline();
        let held = self.generator.clone();
        // Every refusal before a route moves: a refused change leaves the playing signal
        // on the outputs it plays on, never on the refused ones, not even for a moment.
        let ready = if held.firing {
            let played = bin_lock::resolve(self.store.state(), &settings, &self.out.lock_off).0;
            Some(self.ready_sound(&settings, at_played(signal, played))?)
        } else {
            None
        };
        let before = self.stream.as_ref().map(|rt| rt.routes.clone());
        if let Some(rt) = self.stream.as_mut() {
            // A route change either takes whole or leaves the routes as they were.
            rt.set_routes(&settings.outputs)?;
        }
        if let Some(r) = ready
            && let Err(e) = self.play(r, &settings, deadline)
        {
            if self.out.generation.is_none() {
                // The failure silenced the slot: nothing sounds any more.
                self.firing_lost();
            }
            return Err(self.routes_back(before.as_deref(), e));
        }
        let mut g = self.generator.clone();
        g.settings = Some(settings);
        self.audit(&mut g, GenAction::Set, Some(client));
        self.commit_generator(g)
    }

    /// A change that failed after its routes moved: the routes it found put back, and the
    /// failure reported with whatever putting them back could not do, so a client never
    /// takes the outputs for the ones it asked for or for the old ones when neither holds.
    fn routes_back(&mut self, before: Option<&[u16]>, e: ProtoError) -> ProtoError {
        let (Some(rt), Some(old)) = (self.stream.as_mut(), before) else {
            return e;
        };
        match rt.set_routes(old) {
            Ok(()) => e,
            Err(back) => {
                tracing::error!(
                    "generator outputs not put back after a failed change: {}",
                    back.msg
                );
                internal(format!(
                    "{}; the outputs could not be put back either: {}",
                    e.msg, back.msg
                ))
            }
        }
    }

    /// Commits `g` and answers with it as committed: its `rev` stamped.
    pub(super) fn commit_generator(&mut self, g: Gen) -> Result<ReplyBody, ProtoError> {
        self.commit_gen(g);
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// Commits `g` as the generator: a holder without a lease id is a new lease, named by
    /// this commit's rev, and no holder holds none; the played
    /// sine and its lock are resolved on the state as it is. Every change of the generator
    /// passes here, so the wire entity is always made from the one the loop holds.
    pub(super) fn commit_gen(&mut self, mut g: Gen) -> ac2_proto::units::Rev {
        if g.owner.is_none() {
            g.lease = None;
        } else if g.lease.is_none() {
            g.lease = Some(ac2_proto::units::Rev(self.store.rev().0 + 1));
        }
        self.with_lock(&mut g);
        let wire = g.wire(self.store.state().generator.rev);
        self.generator = g;
        self.commit(Change::Generator(wire))
    }
}

/// A sound whose every check has passed: what is left can only fail inside the stream.
enum Ready {
    /// A new source for a changed signal or band (or nothing playing).
    Source(Box<CoreGenerator>, SourceKey),
    /// The playing source at the new level.
    Level,
}

/// A run refused for an unarmed stimulus: typed, as a fire is, so a client takes it as the
/// arm having been lost.
pub(super) fn run_not_armed(msg: &str) -> ProtoError {
    perr_detail(ErrorCode::Refused, msg.to_owned(), ErrorDetail::NotArmed)
}

/// A command that needs the caller's lease armed, refused on a lease that is not: typed, so
/// a client takes it as the daemon having disarmed, never as a settings problem.
fn not_armed(what: &str) -> ProtoError {
    perr_detail(
        ErrorCode::Refused,
        format!("not armed: arm (gen.arm) before trying to {what} the generator"),
        ErrorDetail::NotArmed,
    )
}
