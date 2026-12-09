//! Arming, firing and editing the generator: `gen.arm` of an ad-hoc spec or of a
//! measurement's generator, `gen.fire` by key, `gen.settings` of an ad-hoc spec, and a
//! `meas.update` or `meas.delete` of the measurement whose generator is armed.
//!
//! The daemon plays one generator: arming another fades out whatever was armed or firing,
//! which then ends disarmed.

use std::time::Instant;

use ac2_core::generator::Signal as CoreSignal;
use ac2_proto::model::{ArmWhat, GenAction, GenKey, MeasConfig, MeasKind, Route, StimSpec};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, Rev};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use super::gen_model::Plays;
use super::generator::{at_played, not_armed};
use super::{Control, bin_lock, lease_required};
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
        let spec = StimSpec::of(&st.settings());
        self.check_spec(&spec)?;
        Ok(Plays::Live(spec))
    }

    /// `gen.arm`: `what` armed, silent; whatever played before fades out and ends disarmed.
    pub(super) fn gen_arm(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        what: ArmWhat,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        self.check_no_run()?;
        if self.stream.is_none() {
            return Err(refused(
                "no open stream to arm on: open the audio I/O first",
            ));
        }
        let (key, plays) = match what {
            ArmWhat::Adhoc { spec } => {
                self.check_spec(&spec)?;
                let lease = self.generator.lease.ok_or_else(lease_required)?;
                (GenKey::Adhoc { lease }, Plays::Live(spec))
            }
            ArmWhat::Meas { meas } => (GenKey::Meas { meas }, self.meas_plays(meas)?),
        };
        self.refresh_deadline();
        // What played before fades out on the outputs it played on, before any route
        // moves to the new generator's.
        self.stop_output();
        // The stream carries every stream output: arming routes the generator (and
        // connects the chosen outputs) without reopening it, so the stream, its jobs and
        // every port connection stay as they are.
        let routed = match self.stream.as_mut() {
            Some(rt) => rt.set_routes(&plays.routes()),
            None => Ok(()),
        };
        if let Err(e) = routed {
            // The old generator is already silent: it is stated disarmed, not left armed
            // on outputs it no longer plays.
            if self.generator.armed || self.generator.firing {
                let mut g = self.generator.clone();
                g.armed = false;
                g.firing = false;
                self.audit(&mut g, GenAction::Stop, Some(client));
                self.commit_gen(g);
            }
            return Err(e);
        }
        let mut g = self.generator.clone();
        g.armed = true;
        g.firing = false;
        g.key = Some(key);
        g.plays = Some(plays);
        self.audit(&mut g, GenAction::Arm, Some(client));
        self.commit_generator(g)
    }

    /// `gen.fire`: the armed live generator `key` played as it was armed.
    pub(super) fn gen_fire(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        key: GenKey,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        let held = &self.generator;
        if !held.armed || held.key() != Some(key) {
            return Err(not_armed("fire"));
        }
        let spec = match &held.plays {
            Some(Plays::Live(spec)) => spec.clone(),
            Some(Plays::Run { .. }) => {
                return Err(refused(
                    "a run's generator plays by its run: sweep.run or dynamics.run of the \
                     measurement",
                ));
            }
            None => return Err(not_armed("fire")),
        };
        let signal = self.check_spec(&spec)?;
        self.check_no_run()?;
        let settings = spec.settings();
        // A fire trusts the clocks anew: what a fit showed of the last one is forgotten.
        self.out.lock_off.clear();
        let played = bin_lock::resolve(self.store.state(), &settings, &self.out.lock_off).0;
        let signal = at_played(signal, played);
        let deadline = self.refresh_deadline();
        if let Some(rt) = self.stream.as_mut() {
            rt.set_routes(&spec.routes)?;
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

    /// `gen.settings`: a new spec for the armed (or firing) ad-hoc generator of lease
    /// `lease`, which stays as armed and as firing as it was.
    pub(super) fn gen_settings(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        lease: Rev,
        spec: StimSpec,
    ) -> Result<ReplyBody, ProtoError> {
        self.lease_check(client, token)?;
        let g = &self.generator;
        if !g.armed || g.key() != Some(GenKey::Adhoc { lease }) {
            return Err(not_armed("change the settings of"));
        }
        self.edit_live(spec, Some(client), true)?;
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// The armed or firing live generator playing `spec` from now: a level change ramps on
    /// the source in place, a signal or band change restarts a new source, a route change
    /// fades through silence onto the new outputs. `refresh`: the command runs under the
    /// lease and moves its deadline; an edit of a measurement's stimulus moves none.
    fn edit_live(
        &mut self,
        spec: StimSpec,
        client: Option<&Peer>,
        refresh: bool,
    ) -> Result<(), ProtoError> {
        let signal = self.check_spec(&spec)?;
        self.check_no_run()?;
        let deadline = if refresh {
            self.refresh_deadline()
        } else {
            self.out
                .lease
                .as_ref()
                .map_or_else(Instant::now, |l| l.deadline)
        };
        let settings = spec.settings();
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
            rt.set_routes(&spec.routes)?;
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
        g.plays = Some(Plays::Live(spec));
        self.audit(&mut g, GenAction::Set, client);
        self.commit_gen(g);
        Ok(())
    }

    /// A change that failed after its routes moved: the routes it found put back, and the
    /// failure reported with whatever putting them back could not do, so a client never
    /// takes the outputs for the ones it asked for or for the old ones when neither holds.
    fn routes_back(&mut self, before: Option<&[Route]>, e: ProtoError) -> ProtoError {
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

    /// What `meas.update` of measurement `meas` to `config` does to its generator while
    /// armed or firing, checked before the measurement changes so a refusal leaves both as
    /// they were: a live one plays the new stimulus as a `gen.settings` would (refused whole
    /// if the generator cannot play it); an armed run states the new run's level and
    /// outputs, which it plays when fired; one whose stimulus is removed, or whose
    /// measurement no longer plays the kind it was armed as, stops.
    pub(super) fn meas_gen_check(
        &self,
        meas: MeasId,
        config: &MeasConfig,
    ) -> Result<GenFollow, ProtoError> {
        let g = &self.generator;
        if g.key() != Some(GenKey::Meas { meas }) || !(g.armed || g.firing) {
            return Ok(GenFollow::Keep);
        }
        Ok(match (&g.plays, &config.stimulus, run_of(&config.kind)) {
            (Some(Plays::Live(_)), _, Some(_)) | (Some(Plays::Live(_)), None, None) => {
                GenFollow::Stop
            }
            (Some(Plays::Live(old)), Some(st), None) => {
                let spec = StimSpec::of(&st.settings());
                if spec == *old {
                    GenFollow::Keep
                } else {
                    self.check_spec(&spec)?;
                    self.check_no_run()?;
                    GenFollow::Live(spec)
                }
            }
            (Some(Plays::Run { .. }), _, None) => GenFollow::Stop,
            // A run playing keeps the settings it started with until it ends.
            (Some(Plays::Run { .. }), _, Some(run)) if !g.firing => {
                let plays = Plays::Run {
                    level: run.level,
                    outputs: run.outputs,
                    carrier: run.carrier,
                };
                if g.plays.as_ref() == Some(&plays) {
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
        match f {
            GenFollow::Keep => {}
            GenFollow::Stop => self.stop_meas_gen(meas, client),
            GenFollow::Live(spec) => {
                if let Err(e) = self.edit_live(spec, client, false) {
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
                g.plays = Some(plays);
                self.audit(&mut g, GenAction::Set, client);
                self.commit_gen(g);
            }
        }
    }

    /// Measurement `meas`'s generator, if armed or firing, faded out and disarmed: its
    /// measurement or its stimulus is gone, so nothing is left for it to play.
    pub(super) fn stop_meas_gen(&mut self, meas: MeasId, client: Option<&Peer>) {
        if self.generator.key() != Some(GenKey::Meas { meas }) {
            return;
        }
        self.stop_output();
        let mut g = self.generator.clone();
        g.armed = false;
        g.firing = false;
        g.detecting = self.generator.detecting;
        self.audit(&mut g, GenAction::Stop, client);
        self.commit_gen(g);
    }

    /// The run of measurement `meas` may fire: its generator armed for it and nothing
    /// firing. Refused with `not_armed` otherwise, so a client arms the run first.
    pub(super) fn check_run_armed(&self, meas: MeasId, what: &str) -> Result<(), ProtoError> {
        let g = &self.generator;
        if g.firing {
            return Err(refused(format!(
                "the stimulus is firing: stop it before the {what}"
            )));
        }
        if !g.armed
            || g.key() != Some(GenKey::Meas { meas })
            || !matches!(g.plays, Some(Plays::Run { .. }))
        {
            return Err(super::generator::run_not_armed(&format!(
                "arm the measurement first (gen.arm of it): the {what} plays its generator"
            )));
        }
        Ok(())
    }
}
