//! Arming, firing and editing the generators: `gen.arm` of an ad-hoc spec or of a
//! measurement's generator, `gen.fire` by key, `gen.settings` of an ad-hoc spec, and a
//! `meas.update` or `meas.delete` of a measurement whose generator is armed.
//!
//! Generators on disjoint outputs play side by side: arming claims the outputs a generator
//! plays on, and an arm, edit or run naming an output another generator owns is refused.

use ac2_audio::Slot;
use ac2_core::generator::Signal as CoreSignal;
use ac2_proto::model::{ArmWhat, GenAction, GenKey, MeasConfig, MeasKind, Route, StimSpec};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, Rev};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use super::gen_model::{Plays, Voice};
use super::gen_slots::Gate;
use super::generator::{at_played, not_armed};
use super::{Control, bin_lock};
use crate::route::Peer;
use crate::util::{internal, invalid, perr_detail, refused};

/// What a run plays, as its measurement holds it: level (a dynamics programme's loudest
/// burst), outputs, reference input and a dynamics carrier. `None` for a live kind.
struct RunOf {
    level: Dbfs,
    outputs: Vec<u16>,
    reference: u16,
    carrier: Option<Hz>,
}

/// How a `gen.arm` went.
pub(super) enum Armed {
    /// Armed: the reply.
    Now(Box<ReplyBody>),
    /// Generator `key` would play on `outputs`, some still fading out of another
    /// generator: nothing changed but lease `lease`'s deadline, and the arm is tried again
    /// once the fade has ended.
    Waits {
        key: GenKey,
        lease: Rev,
        outputs: Vec<u16>,
    },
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
            level: config.level,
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
        _ => None,
    }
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
                "the trim of output {} must be a finite dB value ≤ 0, not {}",
                r.output, r.trim.0
            )));
        }
        self.check_settings(&spec.settings())
    }

    /// A run whose reference is the loopback's input records the loopback's output: without
    /// it among the outputs it plays on, the reference is silence and the result nothing.
    pub(super) fn check_loopback_claimed(
        &self,
        outputs: &[u16],
        reference: u16,
    ) -> Result<(), ProtoError> {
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
                ErrorDetail::LoopbackNotClaimed { output: l.output },
            ));
        }
        Ok(())
    }

    /// What arming `run` checks: a finite level under the max, outputs of the stream listed
    /// once each, and the loopback's output when the reference is its input.
    fn check_run(&self, run: &RunOf) -> Result<(), ProtoError> {
        if !run.level.0.is_finite() {
            return Err(invalid("the run's level must be finite"));
        }
        if run.level.0 > self.s.ceiling_dbfs {
            return Err(refused(format!(
                "{:.1} dBFS is above the global maximum {:.1} dBFS",
                run.level.0, self.s.ceiling_dbfs
            )));
        }
        if run.outputs.is_empty() {
            return Err(invalid("no output channels"));
        }
        for (i, o) in run.outputs.iter().enumerate() {
            if run.outputs[..i].contains(o) {
                return Err(invalid(format!("output {o} listed twice")));
            }
            if let Some(rt) = &self.stream
                && *o >= rt.output_channels
            {
                return Err(invalid(format!(
                    "output {o} is not an output of the stream"
                )));
            }
        }
        self.check_loopback_claimed(&run.outputs, run.reference)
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
        let signal = self.check_spec(st)?;
        self.check_peak(&st.settings(), signal)?;
        Ok(Plays::Live(st.clone()))
    }

    /// `gen.arm`: `what` armed, silent, claiming its outputs; a generator of the same key
    /// fades out first, every other plays on. An arm blocked only by outputs still fading
    /// out of another generator changes nothing and [waits](Armed::Waits) for the fade,
    /// unless `wait` is false: an arm whose wait reached its bound is taken on outputs still
    /// fading, the callback keeping its slot off them until the old slot's fade has ended.
    pub(super) fn gen_arm(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        what: ArmWhat,
        wait: bool,
    ) -> Result<Armed, ProtoError> {
        let lease = self.lease_check(client, token)?;
        self.check_no_run()?;
        if self.stream.is_none() {
            return Err(refused(
                "no open stream to arm on: open the audio I/O first",
            ));
        }
        let (key, plays) = match what {
            ArmWhat::Adhoc { spec } => {
                let signal = self.check_spec(&spec)?;
                self.check_peak(&spec.settings(), signal)?;
                (GenKey::Adhoc { lease }, Plays::Live(spec))
            }
            ArmWhat::Meas { meas } => (GenKey::Meas { meas }, self.meas_plays(meas)?),
        };
        let outputs: Vec<u16> = plays.routes().iter().map(|r| r.output).collect();
        self.check_owned(key, &outputs)?;
        self.refresh_lease(lease);
        if wait && self.fading_claim(key, &outputs).is_some() {
            return Ok(Armed::Waits {
                key,
                lease,
                outputs,
            });
        }
        // A detection's burst plays on the loopback's output: an arm is an operator about
        // to play, and the burst never sounds over a generator.
        self.cut_burst();
        // The same generator armed again fades out before its routes move.
        self.silence(key);
        // The stream carries every stream output: arming routes the generator's slot (and
        // connects the chosen outputs) without reopening it, so the stream, its jobs and
        // every port connection stay as they are.
        let existed = self.generator.voice(key).is_some();
        if let Err(e) = self.route(key, &plays.routes()) {
            if existed {
                // Silent now: stated disarmed, never left armed on outputs it no longer
                // plays.
                self.disarm_gens(&[key], GenAction::Stop, Some(client));
            } else {
                self.release_slot(key);
            }
            return Err(e);
        }
        let mut g = self.generator.clone();
        g.remove(key);
        g.voices.push(Voice::armed(key, plays));
        self.audit(&mut g, GenAction::Arm, Some(client), Some(key));
        self.commit_generator(g).map(|b| Armed::Now(Box::new(b)))
    }

    /// `gen.fire`: the armed live generator `key` played as it was armed, under the gate of
    /// the lease that fires it.
    pub(super) fn gen_fire(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        key: GenKey,
    ) -> Result<ReplyBody, ProtoError> {
        let lease = self.lease_check(client, token)?;
        let Some(v) = self.generator.voice(key) else {
            return Err(not_armed("fire"));
        };
        let was = v.firing;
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
        self.check_no_run()?;
        self.check_claims(key, spec.routes.iter().map(|r| r.output))?;
        let settings = spec.settings();
        // A fire trusts the clocks anew: what a fit showed of the last one is forgotten.
        self.out.lock_off.clear();
        let played = bin_lock::resolve(self.store.state(), &settings, &self.out.lock_off).0;
        let signal = at_played(signal, played);
        let gate = self.refresh_lease(lease);
        self.route(key, &spec.routes)?;
        self.sound(key, &settings, signal, gate)?;
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = true;
        }
        self.audit(
            &mut g,
            if was { GenAction::Set } else { GenAction::Fire },
            Some(client),
            Some(key),
        );
        self.commit_generator(g)
    }

    /// `gen.settings`: a new spec for the armed (or firing) ad-hoc generator of lease
    /// `lease`, which stays as armed and as firing as it was.
    pub(super) fn gen_settings(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        lease: Rev,
        spec: StimSpec,
    ) -> Result<ReplyBody, ProtoError> {
        let mine = self.lease_check(client, token)?;
        let key = GenKey::Adhoc { lease };
        if self.generator.voice(key).is_none() {
            return Err(not_armed("change the settings of"));
        }
        self.edit_live(key, spec, Some(client), Some(mine))?;
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// The gate generator `key` plays under now: that of the lease that last fired it. An
    /// edit of a measurement's stimulus re-issues its fire under it and never moves it: only
    /// the lease's own commands say its client is alive.
    fn gate_of(&self, key: GenKey) -> Gate {
        let lease = self.slot_out(key).and_then(|s| s.fired_by);
        let deadline = lease
            .and_then(|id| self.out.leases.iter().find(|l| l.id == id))
            .map_or_else(std::time::Instant::now, |l| l.deadline);
        Gate { lease, deadline }
    }

    /// The armed or firing live generator `key` playing `spec` from now: a level change
    /// ramps on the source in place, a signal or band change restarts a new source, a
    /// route change fades through silence onto the new outputs. `lease`: the command runs
    /// under it, which moves its deadline (never the generator's gate); an edit of a
    /// measurement's stimulus has none.
    fn edit_live(
        &mut self,
        key: GenKey,
        spec: StimSpec,
        client: Option<&Peer>,
        lease: Option<Rev>,
    ) -> Result<(), ProtoError> {
        let signal = self.check_spec(&spec)?;
        self.check_no_run()?;
        self.check_claims(key, spec.routes.iter().map(|r| r.output))?;
        let firing = self.generator.voice(key).is_some_and(|v| v.firing);
        // The editor's lease is refreshed, but the generator plays on under the lease that
        // fired it: an edit says nothing of whether that client is still there.
        if let Some(id) = lease {
            self.refresh_lease(id);
        }
        let gate = self.gate_of(key);
        let settings = spec.settings();
        // Every refusal before a route moves: a refused change leaves the playing signal
        // on the outputs it plays on, never on the refused ones, not even for a moment.
        let ready = if firing {
            let played = bin_lock::resolve(self.store.state(), &settings, &self.out.lock_off).0;
            Some(self.ready_sound(key, &settings, at_played(signal, played))?)
        } else {
            None
        };
        let before = self
            .slot_out(key)
            .map(|s| s.slot)
            .and_then(|slot| self.stream.as_ref().map(|rt| (slot, rt.slot_routes(slot))));
        // A route change either takes whole or leaves the routes as they were.
        self.route(key, &spec.routes)?;
        if let Some(r) = ready
            && let Err(e) = self.play(key, r, &settings, gate)
        {
            if self.slot_out(key).is_none_or(|s| s.generation.is_none()) {
                // The failure silenced the slot: nothing sounds any more.
                self.voice_silenced(key, GenAction::Stop);
            }
            return Err(self.routes_back(key, before, e));
        }
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.plays = Plays::Live(spec);
        }
        self.audit(&mut g, GenAction::Set, client, Some(key));
        self.commit_gen(g);
        Ok(())
    }

    /// A change that failed after its routes moved: the routes it found put back, and the
    /// failure reported with whatever putting them back could not do, so a client never
    /// takes the outputs for the ones it asked for or for the old ones when neither holds.
    fn routes_back(
        &mut self,
        key: GenKey,
        before: Option<(Slot, Vec<Route>)>,
        e: ProtoError,
    ) -> ProtoError {
        let (Some(rt), Some((slot, old))) = (self.stream.as_mut(), before) else {
            return e;
        };
        match rt.set_routes(key, slot, &old) {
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
    /// armed, checked before the measurement changes so a refusal leaves both as they were:
    /// a live one plays the new stimulus as a `gen.settings` would (refused whole if the
    /// generator cannot play it); an armed run states the new run's level and outputs,
    /// which it plays when fired; one whose stimulus is removed, or whose measurement no
    /// longer plays the kind it was armed as, stops.
    pub(super) fn meas_gen_check(
        &self,
        meas: MeasId,
        config: &MeasConfig,
    ) -> Result<GenFollow, ProtoError> {
        let key = GenKey::Meas { meas };
        let Some(v) = self.generator.voice(key) else {
            return Ok(GenFollow::Keep);
        };
        Ok(match (&v.plays, &config.stimulus, run_of(&config.kind)) {
            (Plays::Live(_), _, Some(_)) | (Plays::Live(_), None, None) => GenFollow::Stop,
            (Plays::Live(old), Some(spec), None) => {
                if spec == old {
                    GenFollow::Keep
                } else {
                    self.check_spec(spec)?;
                    self.check_no_run()?;
                    self.check_claims(key, spec.routes.iter().map(|r| r.output))?;
                    GenFollow::Live(spec.clone())
                }
            }
            (Plays::Run { .. }, _, None) => GenFollow::Stop,
            // A run playing keeps the settings it started with until it ends.
            (Plays::Run { .. }, _, Some(run)) if !v.firing => {
                let plays = Plays::Run {
                    level: run.level,
                    outputs: run.outputs,
                    carrier: run.carrier,
                };
                if v.plays == plays {
                    GenFollow::Keep
                } else {
                    self.check_claims(key, plays.routes().iter().map(|r| r.output))?;
                    GenFollow::Run(plays)
                }
            }
            _ => GenFollow::Keep,
        })
    }

    /// [`Self::meas_gen_check`]'s outcome applied once the measurement holds its new
    /// config. A change the output then fails to take stops the generator: what plays is
    /// never other than what the measurement stores.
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
                if let Err(e) = self.route(key, &plays.routes()) {
                    tracing::warn!(
                        "measurement {} stored, its run's outputs could not follow: {}",
                        meas.0,
                        e.msg
                    );
                    self.stop_meas_gen(meas, client);
                    return;
                }
                let mut g = self.generator.clone();
                if let Some(v) = g.voice_mut(key) {
                    v.plays = plays;
                }
                self.audit(&mut g, GenAction::Set, client, Some(key));
                self.commit_gen(g);
            }
        }
    }

    /// Measurement `meas`'s generator, if armed, faded out and disarmed: its measurement or
    /// its stimulus is gone, so nothing is left for it to play.
    pub(super) fn stop_meas_gen(&mut self, meas: MeasId, client: Option<&Peer>) {
        self.disarm_gens(&[GenKey::Meas { meas }], GenAction::Stop, client);
    }

    /// The run of measurement `meas` may fire: its generator armed for it, not firing, and
    /// every other generator silent. Refused with `not_armed` when unarmed, so a client
    /// arms the run first.
    pub(super) fn check_run_armed(&self, meas: MeasId, what: &str) -> Result<(), ProtoError> {
        let key = GenKey::Meas { meas };
        let Some(v) = self
            .generator
            .voice(key)
            .filter(|v| matches!(v.plays, Plays::Run { .. }))
        else {
            return Err(super::generator::run_not_armed(&format!(
                "arm the measurement first (gen.arm of it): the {what} plays its generator"
            )));
        };
        if v.firing {
            return Err(refused(format!(
                "the stimulus is firing: stop it before the {what}"
            )));
        }
        self.check_others_silent(meas)
    }
}
