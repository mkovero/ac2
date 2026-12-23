//! Arming, firing and editing the generators: `gen.arm` of an ad-hoc spec or of a
//! measurement's generator, `gen.fire` by key, `gen.settings` of an ad-hoc spec, and a
//! `meas.update` or `meas.delete` of a measurement whose generator is armed.
//!
//! Generators play side by side, each on its own slot and outputs: arming one stops no
//! other. Anyone may command any of them; the lease only says who is alive.

use ac2_audio::Slot;
use ac2_core::generator::Signal as CoreSignal;
use std::time::{Duration, Instant};

use ac2_proto::model::{
    ArmWhat, Detach, GenAction, GenKey, GeneratorSettings, MeasConfig, MeasKind, Route, StimSpec,
    output_source_name,
};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, Rev, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use super::Control;
use super::gen_model::{DetachedVoice, Plays, Voice};
use super::gen_slots::Ready;
use super::gen_wait::Armed;
use super::generator::{at_played, not_armed};
use crate::route::Peer;
use crate::util::{check_outputs, internal, invalid, perr_detail, refused};

/// What a run plays, as its measurement holds it: level (a dynamics programme's loudest
/// burst), outputs, reference input and a dynamics carrier. `None` for a live kind.
struct RunOf {
    level: Dbfs,
    outputs: Vec<u16>,
    reference: u16,
    carrier: Option<Hz>,
}

/// What a measurement's generator does when the measurement is updated.
pub(super) enum GenFollow {
    /// Nothing: not its generator, or nothing it plays changes.
    Keep,
    /// Faded out and disarmed.
    Stop,
    /// Plays this spec.
    Live(StimSpec),
    /// Armed for this run.
    Run(Plays),
}

fn run_of(kind: &MeasKind) -> Option<RunOf> {
    match kind {
        MeasKind::Sweep { config } => Some(RunOf {
            // An empty list is refused when the run is made; its NaN fails the level check.
            level: config.top_level(),
            outputs: config.outputs.clone(),
            reference: config.reference_input,
            carrier: None,
        }),
        MeasKind::Dynamics { config } => Some(RunOf {
            // No bursts is refused when the run is made; NaN then fails the level check.
            level: Dbfs(
                config
                    .bursts
                    .iter()
                    .map(|b| b.0)
                    .reduce(f64::max)
                    .unwrap_or(f64::NAN),
            ),
            outputs: config.outputs.clone(),
            reference: config.reference_input,
            carrier: Some(config.carrier),
        }),
        MeasKind::LevelSteps { config } => Some(RunOf {
            // An empty list is refused when the run is made; NaN then fails the level check.
            level: config.highest().unwrap_or(Dbfs(f64::NAN)),
            outputs: config.outputs.clone(),
            reference: config.reference_input,
            carrier: config.frequencies.first().copied(),
        }),
        _ => None,
    }
}

/// Whether `a` and `b`, each listing an output at most once, route the same outputs at the
/// same trims, in any order.
fn same_routes(a: &[Route], b: &[Route]) -> bool {
    a.len() == b.len() && a.iter().all(|r| b.contains(r))
}

impl Control {
    /// What every command checks of a spec before the generator takes it: each trim finite
    /// and at most 0 dB (the level is the loudest any output gets, so admitting the level
    /// admits every route), then the settings it plays.
    pub(super) fn check_spec(&self, spec: &StimSpec) -> Result<CoreSignal, ProtoError> {
        if let Some(r) = spec
            .routes
            .iter()
            .find(|r| !(r.trim.0.is_finite() && r.trim.0 <= 0.0))
        {
            return Err(invalid(format!(
                "the trim of {} must be a finite dB value ≤ 0, not {}",
                output_source_name(r.output),
                r.trim.0
            )));
        }
        self.check_settings(&spec.settings())
    }

    /// A run whose reference is the loopback's input records the loopback's output, one
    /// whose reference is an output source records that output: without it among the
    /// outputs it plays on, the reference is silence and the result nothing.
    pub(super) fn check_reference_played(
        &self,
        outputs: &[u16],
        reference: u16,
    ) -> Result<(), ProtoError> {
        if let Some(n) = ac2_proto::model::output_source(reference) {
            if outputs.contains(&n) {
                return Ok(());
            }
            return Err(perr_detail(
                ErrorCode::Refused,
                format!(
                    "the reference is out {}: the run must play on out {} too, or its \
                     reference records silence",
                    n + 1,
                    n + 1
                ),
                ErrorDetail::ReferenceNotPlayed { output: n },
            ));
        }
        let Some(l) = self.stream.as_ref().and_then(|rt| rt.open.config.loopback) else {
            return Ok(());
        };
        if reference == l.input && !outputs.contains(&l.output) {
            return Err(perr_detail(
                ErrorCode::Refused,
                format!(
                    "the reference is the loopback's input {}: the run must play on the \
                     loopback's output {} too, or its reference records silence",
                    l.input + 1,
                    l.output + 1
                ),
                ErrorDetail::ReferenceNotPlayed { output: l.output },
            ));
        }
        Ok(())
    }

    /// What arming `run` checks: a finite level under the max, its peak within the output
    /// limit, outputs of the stream listed once each, and the output the reference records
    /// (the loopback's, or an output source's).
    fn check_run(&self, run: &RunOf) -> Result<(), ProtoError> {
        if !run.level.0.is_finite() {
            return Err(invalid("the run's level must be finite"));
        }
        if run.level.0 > self.s.max_level_dbfs {
            return Err(refused(format!(
                "{:.1} dBFS is above the max level {:.1} dBFS",
                run.level.0, self.s.max_level_dbfs
            )));
        }
        // A sweep and a programme's bursts are sines: a run's peak is its level's RMS
        // times √2, as when it fires.
        if !self
            .s
            .peak_limit
            .admits_peak(ac2_core::generator::dbfs_to_rms(run.level.0) * std::f64::consts::SQRT_2)
        {
            return Err(refused("the run's peak would exceed the output limit"));
        }
        let opened = self.stream.as_ref().map(|rt| rt.output_channels);
        check_outputs(&run.outputs, opened)?;
        self.check_reference_played(&run.outputs, run.reference)
    }

    /// What measurement `meas`'s generator plays when armed: its run, or its stored
    /// stimulus, every check passed.
    fn meas_plays(&self, meas: MeasId) -> Result<Plays, ProtoError> {
        let m = self.meas(meas)?;
        if let Some(run) = run_of(&m.config.kind) {
            self.check_run(&run)?;
            return Ok(Plays::Run {
                level: run.level,
                outputs: run.outputs,
                carrier: run.carrier,
            });
        }
        let Some(st) = &m.config.stimulus else {
            return Err(refused(format!(
                "{} keeps no stimulus to play: set one (meas.update) first",
                m.config.name
            )));
        };
        self.check_spec(st)?;
        Ok(Plays::Live(st.clone()))
    }

    /// One run at a time (owner): a sweep, dynamics or level-steps run is refused while another is
    /// under way, naming it. Generators that play live keep playing beside a run.
    fn check_one_run(&self) -> Result<(), ProtoError> {
        let under_way = self
            .sweep
            .as_ref()
            .filter(|s| s.run.active())
            .map(|s| (s.run.meas, "sweep"))
            .or_else(|| {
                self.dynamics
                    .as_ref()
                    .filter(|d| d.run.active())
                    .map(|d| (d.run.meas, "dynamics run"))
            })
            .or_else(|| {
                self.level_steps
                    .as_ref()
                    .filter(|d| d.run.active())
                    .map(|d| (d.run.meas, "level-steps run"))
            });
        match under_way {
            Some((meas, what)) => Err(refused(format!(
                "a run is under way, the {what} of {}: one run plays at a time; stop it \
                 (gen.stop) or let it finish",
                self.gen_name(GenKey::Meas { meas })
            ))),
            None => Ok(()),
        }
    }

    /// `gen.arm`: `what` armed, silent, on outputs it claims; nothing else changes but a
    /// detection's burst, which it cuts. Outputs that only still fade out of a generator
    /// that left them make it wait ([`super::gen_wait`]).
    pub(super) fn gen_arm(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        what: ArmWhat,
    ) -> Result<Armed, ProtoError> {
        let lease = self.lease_check(client, token)?;
        if self.stream.is_none() {
            return Err(refused(
                "no open stream to arm on: open the audio I/O first",
            ));
        }
        let (key, plays) = match what {
            ArmWhat::Adhoc { spec } => {
                self.check_spec(&spec)?;
                (GenKey::Adhoc { lease }, Plays::Live(spec))
            }
            ArmWhat::Meas { meas } => (GenKey::Meas { meas }, self.meas_plays(meas)?),
        };
        if self
            .generator
            .voice(key)
            .is_some_and(|v| v.is_run() && v.firing)
        {
            // Armed again it would fade out the train its recorder still listens for.
            return Err(refused(
                "its run is playing: stop it (gen.stop) or let it finish",
            ));
        }
        if let Plays::Live(spec) = &plays {
            // Armed silent, it is admitted as a fire would be: its peak within the limit.
            let signal = self.check_spec(spec)?;
            self.build_source(&spec.settings(), signal)?;
        }
        let routes = plays.routes();
        let held = self.generator.voice(key).map(|v| v.slot);
        // A generator armed again while the slot it left still fades takes that slot back:
        // its own fade never stands in its way.
        let own = held.or_else(|| self.left_slot_of(key));
        let outputs: Vec<u16> = routes.iter().map(|r| r.output).collect();
        let fading = self.claim_block(&outputs, own)?.is_some();
        let slot = match own {
            Some(s) => Some(s),
            None => self.pick_slot(),
        };
        self.refresh_deadline(lease);
        // The burst never shares an output with a generator: the last command wins.
        self.cut_burst();
        if fading {
            return Ok(Armed::Waits {
                key,
                lease,
                outputs,
            });
        }
        let slot =
            slot.ok_or_else(|| refused("every generator slot is in use: stop a generator first"))?;
        if held.is_some() {
            // Armed again: what it played fades out before it plays anything new.
            self.silence_slot(slot, key);
        }
        if let Err(e) = self.claim_slot(slot, key, &routes) {
            if held.is_some() {
                self.firing_lost(key);
            }
            return Err(e);
        }
        let mut g = self.generator.clone();
        g.voices.retain(|v| v.key != key);
        g.voices.push(Voice {
            key,
            plays,
            armed: true,
            firing: false,
            played: None,
            slot,
            fired_by: None,
            detached: None,
        });
        self.audit(&mut g, GenAction::Arm, Some(client), Some(key));
        self.commit_generator(g).map(|b| Armed::Now(Box::new(b)))
    }

    /// `gen.fire`: the armed live generator `key` played as it was armed, its slot under
    /// the caller's lease's gate, or detached from it (`detach`, a measurement's only).
    pub(super) fn gen_fire(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        key: GenKey,
        detach: Option<Detach>,
    ) -> Result<ReplyBody, ProtoError> {
        let lease = self.lease_check(client, token)?;
        let detached = match (detach, key) {
            (None, _) => None,
            (Some(_), GenKey::Adhoc { .. }) => {
                return Err(refused(
                    "an ad-hoc generator plays only while its client holds its lease: only a \
                     measurement's generator fires detached",
                ));
            }
            (Some(Detach::For { ms: 0 }), _) => {
                return Err(invalid("a detached fire's time must be above zero"));
            }
            (Some(Detach::UntilStopped), _) => Some(DetachedVoice { ends: None }),
            (Some(Detach::For { ms }), _) => {
                let d = Duration::from_millis(ms);
                let wall = u64::try_from(d.as_nanos())
                    .map_or(u64::MAX, |n| crate::util::wall_ns().saturating_add(n));
                Some(DetachedVoice {
                    ends: Some((Instant::now() + d, WallNs(wall))),
                })
            }
        };
        let Some(v) = self.generator.voice(key).filter(|v| v.armed).cloned() else {
            return Err(not_armed("fire"));
        };
        let spec = match &v.plays {
            Plays::Live(spec) => spec.clone(),
            Plays::Run { .. } => {
                return Err(refused(
                    "a run's generator plays by its run: sweep.run or dynamics.run of the \
                     measurement",
                ));
            }
        };
        let signal = self.check_spec(&spec)?;
        self.check_claims(&spec.routes, Some(v.slot))?;
        let settings = spec.settings();
        // A fire trusts the clocks anew: what a fit showed of its last one is forgotten.
        self.out.lock_off.retain(|(_, k)| *k != key);
        let played = self.played_at_fire(key, &settings);
        let ready = self.ready_sound(v.slot, &settings, at_played(signal, played))?;
        let deadline = self.refresh_deadline(lease);
        let deadline = if detached.is_some() {
            Instant::now() + self.s.lease_expiry
        } else {
            deadline
        };
        self.claim_slot(v.slot, key, &spec.routes)?;
        if let Err(e) = self.play(v.slot, key, ready, &settings, deadline) {
            if v.firing
                && self
                    .out
                    .slots
                    .get(&v.slot)
                    .and_then(|o| o.generation)
                    .is_none()
            {
                // The failure silenced the slot it fired on: nothing sounds any more.
                self.firing_lost(key);
            }
            return Err(e);
        }
        if detached.is_some() {
            self.detached_gate_from(deadline);
        }
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = true;
            v.fired_by = detached.is_none().then_some(lease);
            v.detached = detached;
        }
        self.audit(
            &mut g,
            if v.firing {
                GenAction::Set
            } else {
                GenAction::Fire
            },
            Some(client),
            Some(key),
        );
        self.commit_generator(g)
    }

    /// `gen.settings`: a new spec for the armed (or firing) ad-hoc generator of lease
    /// `lease`, which stays as armed and as firing as it was, under the gate it had.
    pub(super) fn gen_settings(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        lease: Rev,
        spec: StimSpec,
    ) -> Result<ReplyBody, ProtoError> {
        let by = self.lease_check(client, token)?;
        let key = GenKey::Adhoc { lease };
        if !self.generator.voice(key).is_some_and(|v| v.armed) {
            return Err(not_armed("change the settings of"));
        }
        self.edit_live(key, spec, Some(client), Some(by))?;
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// Armed or firing live generator `key` playing `spec` from now: a level change ramps
    /// on the source in place, a signal or band change restarts a new source. A change of
    /// the outputs or their trims stops the source where it plays and starts a new one on
    /// the new routes: the callback holds a routing back until the slot is silent, so
    /// anything done to the source in place (this edit's level, or a later one's) would
    /// sound on the outputs being left. An edit never moves the gate: a
    /// firing generator stays under the lease that fired it; `by`, the lease the command
    /// came under, has its deadline moved.
    fn edit_live(
        &mut self,
        key: GenKey,
        spec: StimSpec,
        client: Option<&Peer>,
        by: Option<Rev>,
    ) -> Result<(), ProtoError> {
        let Some(v) = self.generator.voice(key).cloned() else {
            return Err(not_armed("change the settings of"));
        };
        let signal = self.check_spec(&spec)?;
        self.check_claims(&spec.routes, Some(v.slot))?;
        let settings = spec.settings();
        let before = v.plays.routes();
        let moves = v.firing && !same_routes(&before, &spec.routes);
        // Every refusal before a route moves: a refused change leaves the playing signal
        // on the outputs it plays on, never on the refused ones, not even for a moment.
        let ready = if v.firing {
            let played = self.played_at_fire(key, &settings);
            let signal = at_played(signal, played);
            Some(self.ready_edit(v.slot, moves, &settings, signal)?)
        } else {
            // Armed silent, it is admitted as at its arm.
            self.build_source(&settings, signal)?;
            None
        };
        if let Some(l) = by {
            self.refresh_deadline(l);
        }
        let deadline = self.gate_of(&v);
        if moves {
            // Before the routes: a source stopped first never starts on them, and fades out
            // at its own level where it sounds.
            self.silence_slot(v.slot, key);
        }
        // A route change either takes whole or leaves the routes as they were.
        if let Err(e) = self.claim_slot(v.slot, key, &spec.routes) {
            if moves {
                self.firing_lost(key);
            }
            return Err(e);
        }
        if let Some(r) = ready
            && let Err(e) = self.play(v.slot, key, r, &settings, deadline)
        {
            if self
                .out
                .slots
                .get(&v.slot)
                .and_then(|o| o.generation)
                .is_none()
            {
                // The failure silenced the slot: nothing sounds any more.
                self.firing_lost(key);
            }
            return Err(self.routes_back(v.slot, key, &before, e));
        }
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.plays = Plays::Live(spec);
        }
        self.audit(&mut g, GenAction::Set, client, Some(key));
        self.commit_gen(g);
        Ok(())
    }

    /// What a firing generator's edit to `st` plays on `slot`, every refusal checked: a new
    /// source where it `moves` to other outputs or its signal changes, else the playing one
    /// at a new level. A new source waits for the callback behind the ones before it, so
    /// one it has no room for is refused here, while what plays still plays.
    fn ready_edit(
        &self,
        slot: Slot,
        moves: bool,
        st: &GeneratorSettings,
        signal: CoreSignal,
    ) -> Result<Ready, ProtoError> {
        let ready = if moves {
            self.ready_source(st, signal)?
        } else {
            self.ready_sound(slot, st, signal)?
        };
        if matches!(ready, Ready::Source(..)) {
            self.check_replaceable(slot)?;
        }
        Ok(ready)
    }

    /// A change that failed after its routes moved: the routes it found put back, and the
    /// failure reported with whatever putting them back could not do, so a client never
    /// takes the outputs for the ones it asked for or for the old ones when neither holds.
    pub(super) fn routes_back(
        &mut self,
        slot: Slot,
        key: GenKey,
        before: &[Route],
        e: ProtoError,
    ) -> ProtoError {
        match self.claim_slot(slot, key, before) {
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

    /// What `meas.update` of measurement `meas` to `config` does to its generator while
    /// armed or firing, checked before the measurement changes so a refusal leaves both as
    /// they were: a live one plays the new stimulus as a `gen.settings` would (refused whole
    /// if the generator cannot play it, or an output it adds is another's); an armed run
    /// states the new run's level on the outputs it claimed, and claims the run's outputs
    /// when fired; one whose stimulus is removed, or whose measurement no longer plays the
    /// kind it was armed as, stops.
    pub(super) fn meas_gen_check(
        &self,
        meas: MeasId,
        config: &MeasConfig,
    ) -> Result<GenFollow, ProtoError> {
        let Some(v) = self.generator.voice(GenKey::Meas { meas }) else {
            return Ok(GenFollow::Keep);
        };
        Ok(match (&v.plays, &config.stimulus, run_of(&config.kind)) {
            (Plays::Live(_), _, Some(_)) | (Plays::Live(_), None, None) => GenFollow::Stop,
            (Plays::Live(old), Some(spec), None) => {
                if spec == old {
                    GenFollow::Keep
                } else {
                    let signal = self.check_spec(spec)?;
                    self.check_claims(&spec.routes, Some(v.slot))?;
                    let settings = spec.settings();
                    if v.firing {
                        let moves = !same_routes(&old.routes, &spec.routes);
                        let played = self.played_at_fire(v.key, &settings);
                        self.ready_edit(v.slot, moves, &settings, at_played(signal, played))?;
                    } else {
                        self.build_source(&settings, signal)?;
                    }
                    GenFollow::Live(spec.clone())
                }
            }
            (Plays::Run { .. }, _, None) => GenFollow::Stop,
            // A run playing keeps the settings it started with until it ends.
            (Plays::Run { outputs, .. }, _, Some(run)) if !v.firing => {
                let plays = Plays::Run {
                    level: run.level,
                    outputs: outputs.clone(),
                    carrier: run.carrier,
                };
                if v.plays == plays {
                    GenFollow::Keep
                } else {
                    GenFollow::Run(plays)
                }
            }
            _ => GenFollow::Keep,
        })
    }

    /// [`Self::meas_gen_check`]'s outcome applied once the measurement holds its new
    /// config. A live change the output then fails to take stops the generator: what plays
    /// is never other than what the measurement stores.
    pub(super) fn meas_gen_follow(&mut self, client: Option<&Peer>, meas: MeasId, f: GenFollow) {
        let key = GenKey::Meas { meas };
        match f {
            GenFollow::Keep => {}
            GenFollow::Stop => self.stop_meas_gen(meas, client),
            GenFollow::Live(spec) => {
                if let Err(e) = self.edit_live(key, spec, client, None) {
                    tracing::warn!(
                        "measurement {} stored, its generator could not follow: {}",
                        meas.0,
                        e.msg
                    );
                    self.stop_meas_gen(meas, client);
                }
            }
            GenFollow::Run(plays) => {
                let mut g = self.generator.clone();
                if let Some(v) = g.voice_mut(key) {
                    v.plays = plays;
                }
                self.audit(&mut g, GenAction::Set, client, Some(key));
                self.commit_gen(g);
            }
        }
    }

    /// Measurement `meas`'s generator, if armed or firing, faded out, its claims released,
    /// disarmed: its measurement or its stimulus is gone, so nothing is left for it to play.
    pub(super) fn stop_meas_gen(&mut self, meas: MeasId, client: Option<&Peer>) {
        self.stop_voice(GenKey::Meas { meas }, client, "its measurement changed");
    }

    /// The run of measurement `meas` may fire: its generator armed for it, not playing, and
    /// no other run under way ([`Self::check_one_run`]). Refused with `not_armed` when not
    /// armed, so a client arms the run first.
    pub(super) fn check_run_armed(&self, meas: MeasId, what: &str) -> Result<(), ProtoError> {
        let key = GenKey::Meas { meas };
        let Some(v) = self.generator.voice(key).filter(|v| v.armed && v.is_run()) else {
            return Err(super::generator::run_not_armed(&format!(
                "arm the measurement first (gen.arm of it): the {what} plays its generator"
            )));
        };
        if v.firing {
            return Err(refused(format!("the {what} is playing already")));
        }
        self.check_one_run()
    }
}
