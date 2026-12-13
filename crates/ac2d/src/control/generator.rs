//! The generators (Q6): audit log, the checks every command makes, the tone and edges the
//! jobs read, and the commit of the generator entity. The lease is in `gen_lease`, each
//! generator's slot on the stream in `gen_slots`, arming, firing and editing in `gen_arm`.

use ac2_proto::event::Change;
use ac2_proto::model::{GenAction, GenAudit, GenKey, GeneratorSettings, MeasKind, SweepStatus};
use ac2_proto::units::{MeasId, Rev, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use ac2_core::generator::Signal as CoreSignal;

use crate::conv;
use crate::util::{invalid, perr_detail, refused, wall_ns};

use super::Control;
use super::gen_model::Gen;
use crate::jobs::finder::GeneratorEdge;
use crate::jobs::{JobCmd, SineTone};
use crate::route::Peer;

/// A client as the audit names it: its id and the pair it came in on, since a network
/// key's name may read like a local client's id.
pub(super) fn describe(p: &Peer) -> String {
    match p.curve() {
        None => format!("{} (local)", p.id().0),
        Some((name, key)) => format!("{name} (network, key {})", key.fingerprint()),
    }
}

/// A generator as the audit log names it.
fn key_text(key: GenKey) -> String {
    match key {
        GenKey::Meas { meas } => format!("of measurement {}", meas.0),
        GenKey::Adhoc { lease } => format!("ad hoc of lease {}", lease.0),
    }
}

/// The frequency (Hz) of the sine the spectra read as the nominal tone: the bin the lock
/// put it on, or as typed; `None` unless exactly one generator fires a sine.
pub(super) fn firing_sine(g: &Gen) -> Option<f64> {
    g.tone_sine()?.played.map(|p| p.freq.0)
}

/// `signal`, a sine, at the frequency the lock plays it at.
pub(super) fn at_played(
    signal: CoreSignal,
    played: Option<ac2_proto::model::Played>,
) -> CoreSignal {
    match (signal, played) {
        (CoreSignal::Sine { .. }, Some(p)) => CoreSignal::Sine { freq_hz: p.freq.0 },
        (s, _) => s,
    }
}

/// The tone sine ([`firing_sine`]) with the round trip a change of it takes to reach the
/// inputs.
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
    /// Audits `action` by `client` (none: the daemon) on `key` (none: a lease, the max
    /// level, a detection, or several generators at once) into `g`'s last action and the
    /// audit log.
    pub(super) fn audit(
        &self,
        g: &mut Gen,
        action: GenAction,
        client: Option<&Peer>,
        key: Option<GenKey>,
    ) {
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "generator {action:?}{} by {}",
            key.map_or_else(String::new, |k| format!(" {}", key_text(k))),
            client.map_or_else(|| "daemon".to_owned(), describe)
        );
        g.last_action = Some(GenAudit {
            action,
            client: client.map(|c| c.id().clone()),
            r#gen: key,
            at: WallNs(wall_ns()),
        });
    }

    /// Whether `gen.stop` of everything has anything to stop: a generator armed, a sweep
    /// or dynamics run under way, a loopback burst, or a slot still sounding.
    pub(super) fn generator_active(&self) -> bool {
        self.generator.any_armed()
            || self.pending.detecting.is_some()
            || self.sweep.is_some()
            || self.dynamics.is_some()
            || self.stream.as_ref().is_some_and(|rt| {
                (0..rt.output_channels).any(|i| {
                    rt.gen_handle.state(ac2_audio::Slot::new(i)) != ac2_audio::OutputState::Silent
                })
            })
    }

    /// Tells every transfer job a generator started or stopped: it places the edge in the
    /// audio a delay find reads. Every generator's edges go to every transfer, since which
    /// one a transfer hears is not known here. A start is new sound, which a result from
    /// before it does not describe; a stop leaves the result as it was, current for a
    /// measurement stopped with it and aging like any unrenewed result for one left running.
    pub(super) fn generator_edge(&self, edge: GeneratorEdge) {
        for j in self.transfer_jobs() {
            j.send(JobCmd::GeneratorEdge(edge));
            if edge == GeneratorEdge::Started {
                j.send(JobCmd::Stimulus);
            }
        }
    }

    /// Tells every transfer job a stimulus changed level: new sound, as a start is.
    pub(super) fn stimulus_level(&self) {
        for j in self.transfer_jobs() {
            j.send(JobCmd::Stimulus);
        }
    }

    fn transfer_jobs(&self) -> impl Iterator<Item = &crate::jobs::JobHandle> {
        self.jobs.iter().filter_map(|(id, j)| {
            self.meas(*id)
                .is_ok_and(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
                .then_some(j)
        })
    }

    /// Tells every spectrum job which sine it reads as the tone now, when that changed.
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

    /// What every generator command checks of `st` before the generator takes it: a finite
    /// level under the max, at least one output, each listed once and of the stream, a
    /// signal the core builds.
    pub(super) fn check_settings(&self, st: &GeneratorSettings) -> Result<CoreSignal, ProtoError> {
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

    /// A run plays: until runs share the rig, no other generator may arm, fire or change.
    pub(super) fn check_no_run(&self) -> Result<(), ProtoError> {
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

    /// A run of measurement `meas` starts only with every other generator silent: until
    /// runs share the rig, its recorder and its gate are the rig's alone.
    pub(super) fn check_others_silent(&self, meas: MeasId) -> Result<(), ProtoError> {
        let me = GenKey::Meas { meas };
        match self
            .generator
            .voices
            .iter()
            .find(|v| v.firing && v.key != me)
        {
            Some(v) => Err(refused(format!(
                "{} is playing: stop it before the run",
                self.gen_name(v.key)
            ))),
            None => Ok(()),
        }
    }

    /// Generator `key` may play on `outputs`: none of them is owned by another generator,
    /// nor still fading out of one (a slot's outputs stay its own until its fade has
    /// ended). Outputs are owned, never summed.
    pub(super) fn check_claims(
        &self,
        key: GenKey,
        outputs: impl IntoIterator<Item = u16>,
    ) -> Result<(), ProtoError> {
        let outputs: Vec<u16> = outputs.into_iter().collect();
        self.check_owned(key, &outputs)?;
        match self.fading_claim(key, &outputs) {
            // The measurement whose generator left it was deleted meanwhile: the reply
            // names no generator a client could no longer find.
            Some((o, GenKey::Meas { meas })) if self.meas(meas).is_err() => Err(refused(format!(
                "output {} is still fading out of a deleted measurement's generator: try again \
                 in a moment",
                o + 1
            ))),
            Some((o, owner)) => Err(perr_detail(
                ErrorCode::Refused,
                format!(
                    "output {} is still fading out of {}: try again in a moment",
                    o + 1,
                    self.gen_name(owner)
                ),
                ErrorDetail::OutputOwned { output: o, owner },
            )),
            None => Ok(()),
        }
    }

    /// None of `outputs` is disabled, nor owned by a generator armed other than `key`.
    pub(super) fn check_owned(&self, key: GenKey, outputs: &[u16]) -> Result<(), ProtoError> {
        if let Some(rt) = &self.stream
            && let Some(&o) = outputs.iter().find(|&&o| !rt.output_enabled(o))
        {
            return Err(perr_detail(
                ErrorCode::Refused,
                format!("output {} is disabled: enable it first", o + 1),
                ErrorDetail::OutputDisabled { output: o },
            ));
        }
        for &o in outputs {
            if let Some(owner) = self.generator.owner_of(o, key) {
                return Err(perr_detail(
                    ErrorCode::Refused,
                    format!(
                        "output {} is played by {}: stop it first",
                        o + 1,
                        self.gen_name(owner)
                    ),
                    ErrorDetail::OutputOwned { output: o, owner },
                ));
            }
        }
        Ok(())
    }

    /// No generator is armed, firing or fading on `output`: it may be disabled.
    pub(super) fn check_free_output(&self, output: u16) -> Result<(), ProtoError> {
        let fading = self.stream.as_ref().and_then(|rt| {
            rt.fading()
                .iter()
                .find(|f| f.outputs.contains(&output))
                .map(|f| f.key)
        });
        let owner = self
            .generator
            .voices
            .iter()
            .find(|v| v.plays.claims(output))
            .map(|v| v.key)
            .or(fading);
        match owner {
            Some(owner) => Err(perr_detail(
                ErrorCode::Refused,
                format!(
                    "output {} is played by {}: stop it first",
                    output + 1,
                    self.gen_name(owner)
                ),
                ErrorDetail::OutputOwned { output, owner },
            )),
            None => Ok(()),
        }
    }

    /// The first of `outputs` still fading out of a slot other than generator `key`'s own,
    /// and the generator that left it. `key`'s own slot may take back what it is fading
    /// out of: the callback fades the whole slot back in on its routes. Nor does an output
    /// `key`'s slot is already routed to count: an arm taken at its wait's bound holds it,
    /// the callback keeping the slot off it until the old fade has ended.
    pub(super) fn fading_claim(&self, key: GenKey, outputs: &[u16]) -> Option<(u16, GenKey)> {
        let rt = self.stream.as_ref()?;
        let mine = self.slot_out(key).map(|s| s.slot);
        let held: Vec<u16> = mine.map_or_else(Vec::new, |s| {
            rt.slot_routes(s).iter().map(|r| r.output).collect()
        });
        rt.fading()
            .iter()
            .filter(|f| Some(f.slot) != mine)
            .find_map(|f| {
                outputs
                    .iter()
                    .find(|o| f.outputs.contains(o) && !held.contains(o))
                    .map(|&o| (o, f.key))
            })
    }

    /// A generator as an operator knows it: by its measurement's name.
    pub(super) fn gen_name(&self, key: GenKey) -> String {
        match key {
            GenKey::Meas { meas } => self.meas(meas).map_or_else(
                |_| format!("measurement {}'s generator", meas.0),
                |m| format!("{}'s generator", m.config.name),
            ),
            GenKey::Adhoc { .. } => "an ad-hoc generator".to_owned(),
        }
    }

    /// Commits `g` and answers with it as committed: its `rev` stamped.
    pub(super) fn commit_generator(&mut self, g: Gen) -> Result<ReplyBody, ProtoError> {
        self.commit_gen(g);
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// Commits `g` as the generators, with the leases held now; the played sines and the
    /// lock are resolved on the state as it is. Every change of the generators passes
    /// here, so the wire entity is always made from the one the loop holds.
    pub(super) fn commit_gen(&mut self, mut g: Gen) -> Rev {
        self.with_lock(&mut g);
        let wire = g.wire(self.store.state().generator.rev, self.lease_infos());
        self.generator = g;
        self.commit(Change::Generator(wire))
    }
}

/// A run refused for an unarmed stimulus: typed, as a fire is, so a client takes it as the
/// arm having been lost.
pub(super) fn run_not_armed(msg: &str) -> ProtoError {
    perr_detail(ErrorCode::Refused, msg.to_owned(), ErrorDetail::NotArmed)
}

/// A command that needs the generator it names armed, refused on one that is not: typed, so
/// a client takes it as the daemon having disarmed, never as a settings problem.
pub(super) fn not_armed(what: &str) -> ProtoError {
    perr_detail(
        ErrorCode::Refused,
        format!("not armed: arm (gen.arm) before trying to {what} the generator"),
        ErrorDetail::NotArmed,
    )
}
