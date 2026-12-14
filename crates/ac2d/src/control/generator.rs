//! The generators (Q6): audit log, the output path's mutes drained, stops, the settings
//! every command checks and the one commit every change passes; leases are in `gen_lease`,
//! slots in `gen_slots`, arming, firing and editing in `gen_arm`.

use ac2_core::generator::Signal as CoreSignal;
use ac2_proto::event::Change;
use ac2_proto::model::{GenAction, GenAudit, GenKey, GeneratorSettings, SweepFailure};
use ac2_proto::units::{Rev, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use crate::conv;
use crate::util::{invalid, perr_detail, refused, wall_ns};

use super::Control;
use super::gen_model::Gen;
use crate::route::Peer;

/// A client as the audit names it: its id and the pair it came in on, since a network
/// key's name may read like a local client's id.
pub(super) fn describe(p: &Peer) -> String {
    match p.curve() {
        None => format!("{} (local)", p.id().0),
        Some((name, key)) => format!("{name} (network, key {})", key.fingerprint()),
    }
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

impl Control {
    /// `action` by `client` on generator `key` (none for a lease, the max level or a
    /// detection) into the audit log and the state's last action.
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
            key.map_or_else(String::new, |k| format!(" of {}", self.gen_name(k))),
            client.map_or_else(|| "daemon".to_owned(), describe)
        );
        g.last_action = Some(GenAudit {
            action,
            client: client.map(|c| c.id().clone()),
            r#gen: key,
            at: WallNs(wall_ns()),
        });
    }

    /// Whether `gen.stop` of everything has anything to stop: a generator armed or firing,
    /// a sweep or dynamics run under way, a loopback burst, or a slot still sounding.
    pub(super) fn generator_active(&self) -> bool {
        self.generator.any_armed()
            || self.pending.detecting.is_some()
            || self.sweep.is_some()
            || self.dynamics.is_some()
            || self.level_steps.is_some()
            || self.any_slot_sounding()
    }

    /// Cuts a loopback detection's burst. Cut is silent for the state: its fade-out is the
    /// burst's own; its end is published here, since a caller with nothing armed commits
    /// nothing of its own.
    pub(super) fn cut_burst(&mut self) {
        if let Some(d) = &self.pending.detecting {
            d.cut.set();
        }
        if self.pending.detecting.is_some() && self.generator.detecting {
            let mut g = self.generator.clone();
            g.detecting = false;
            self.commit_gen(g);
        }
    }

    /// Every slot faded out and released, the burst cut, every generator disarmed: what a
    /// stop of everything, a stream closing or stopping, a session load or the daemon's end
    /// does. Audited as a stop by `client` when anything was armed.
    pub(super) fn stop_everything(&mut self, client: Option<&Peer>) {
        self.cut_burst();
        // A stop edge per firing generator, each reaching the transfers it feeds (a
        // repeated edge at one instant is the same edge): a slot sounding with no generator
        // firing on it already sent its own when it stopped.
        if self.any_slot_sounding() {
            for v in self.generator.voices.iter().filter(|v| v.firing) {
                self.generator_edge(v.key, crate::jobs::finder::GeneratorEdge::Stopped);
            }
        }
        if let Some(rt) = &self.stream {
            rt.gen_handle.stop_all();
        }
        let slots: Vec<_> = self.out.slots.keys().copied().collect();
        for s in slots {
            if let Some(o) = self.out.slots.get_mut(&s) {
                o.generation = None;
                o.level = None;
                o.source = None;
                o.tone_ctl = None;
            }
            self.release_slot(s);
        }
        if !self.generator.voices.is_empty() {
            let mut g = self.generator.clone();
            let key = g.voices.first().map(|v| v.key);
            g.voices.clear();
            g.detecting = self.generator.detecting;
            self.audit(&mut g, GenAction::Stop, client, key);
            self.commit_gen(g);
        }
    }

    /// Generator `key`, if armed or firing, faded out, its claims released, disarmed; a run
    /// it plays is aborted. Audited as a stop by `client`.
    pub(super) fn stop_voice(&mut self, key: GenKey, client: Option<&Peer>, why: &str) {
        let Some(v) = self.generator.voice(key).cloned() else {
            return;
        };
        if let GenKey::Meas { meas } = key
            && v.is_run()
            && v.firing
        {
            self.abort_run(meas, SweepFailure::Stopped, why);
        }
        self.stop_slot(v.slot, key);
        let mut g = self.generator.clone();
        g.voices.retain(|x| x.key != key);
        self.audit(&mut g, GenAction::Stop, client, Some(key));
        self.commit_gen(g);
    }

    /// Run generator `key`, its run played out or ended: faded out, its claims released,
    /// disarmed. A run is one shot, and the operator arms again for the next.
    pub(super) fn end_run_voice(&mut self, key: GenKey) {
        let Some(v) = self.generator.voice(key).filter(|v| v.is_run()).cloned() else {
            return;
        };
        self.stop_slot(v.slot, key);
        let mut g = self.generator.clone();
        g.voices.retain(|x| x.key != key);
        self.audit(&mut g, GenAction::Stop, None, Some(key));
        self.commit_gen(g);
    }

    /// Generators `keys` lose the client that fired them: each fades out on the audio
    /// path's own gate or here; a measurement's goes back to plain armed with its claims
    /// (`disarm`: disarmed too), an ad-hoc one ends with its claims released. A run one of
    /// them plays is aborted with `reason`; any other run goes on. Changes `g`, which the caller commits.
    pub(super) fn lapse_voices(
        &mut self,
        g: &mut Gen,
        keys: &[GenKey],
        disarm: bool,
        reason: SweepFailure,
        why: &str,
    ) {
        for k in keys {
            if let GenKey::Meas { meas } = *k
                && g.voice(*k).is_some_and(|v| v.is_run() && v.firing)
            {
                self.abort_run(meas, reason, why);
            }
        }
        for k in keys {
            let Some(v) = g.voice(*k).cloned() else {
                continue;
            };
            if v.firing {
                self.silence_slot(v.slot, v.key);
            }
            if disarm || matches!(k, GenKey::Adhoc { .. }) {
                self.release_slot(v.slot);
                g.voices.retain(|x| x.key != *k);
            } else if let Some(v) = g.voice_mut(*k) {
                v.firing = false;
                v.fired_by = None;
                v.detached = None;
                v.played = None;
            }
        }
    }

    /// Drains what the output path did on its own, before any command acts on a firing
    /// state the audio side has ended: a slot whose gate tripped ends the lease that fired
    /// it (its generators lapse); a dropped fire leaves its generator armed, not firing.
    pub(super) fn check_muted(&mut self) {
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let mut tripped = Vec::new();
        let mut dropped = Vec::new();
        for (slot, o) in &self.out.slots {
            let t = rt.gen_handle.take_tripped(*slot);
            let d = rt
                .gen_handle
                .take_dropped(*slot)
                .is_some_and(|g| Some(g) == o.generation);
            let Some(v) = self
                .generator
                .voices
                .iter()
                .find(|v| v.slot == *slot && v.firing)
            else {
                continue;
            };
            if t {
                tripped.push((v.key, v.fired_by));
            } else if d {
                dropped.push(v.key);
            }
        }
        for key in dropped {
            self.fire_dropped(key);
        }
        for (_, lease) in &tripped {
            if let Some(l) = lease {
                self.end_lease(*l, super::gen_lease::LeaseEnd::Expired("expired"));
            }
        }
        // A slot whose lease is gone already lapses alone: its run is aborted all the same.
        let orphans: Vec<GenKey> = tripped
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| self.generator.voice(*k).is_some_and(|v| v.firing))
            .collect();
        if !orphans.is_empty() {
            tracing::warn!("a generator's gate passed with no lease alive: output muted");
            let mut g = self.generator.clone();
            self.lapse_voices(
                &mut g,
                &orphans,
                false,
                SweepFailure::LeaseExpired,
                "the stimulus lease expired",
            );
            self.audit(&mut g, GenAction::Expiry, None, orphans.first().copied());
            self.commit_gen(g);
        }
    }

    /// The samples the open stream's output path limited, into the state when the count
    /// moved, with a log line when it rose. Read at the keepalive's pace: a level path gone
    /// wrong limits every block, and one commit per keepalive keeps the state from flooding
    /// every client meanwhile.
    pub(super) fn check_limited(&mut self) {
        let n = self
            .stream
            .as_ref()
            .map_or(0, |rt| rt.gen_handle.limited_samples());
        if n != self.generator.limited {
            if n > self.generator.limited {
                tracing::warn!(
                    "the output path limited {} samples ({n} since the stream opened)",
                    n - self.generator.limited
                );
            }
            let mut g = self.generator.clone();
            g.limited = n;
            self.commit_gen(g);
        }
    }

    /// Injected faults: a stop of the output path's own overtakes the fire just issued on
    /// `slot`, an output limit tightened far below it, or its gate deadline passing at once.
    #[cfg(feature = "fault-injection")]
    pub(super) fn overtake_fault(&self, slot: ac2_audio::Slot) {
        if crate::fault::take_overtake_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
        {
            rt.gen_handle.stop(slot);
        }
        if crate::fault::take_clamp_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
            && let Ok(tiny) = ac2_audio::MaxLevel::from_peak_db(-90.0)
        {
            rt.gen_handle.set_max_level(tiny);
        }
        if crate::fault::take_trip_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
        {
            // Not now: a fire whose deadline passed before the callback took it is dropped,
            // never tripped. The callback's next block takes it; a later one trips it.
            rt.gen_handle.refresh(
                slot,
                std::time::Instant::now() + std::time::Duration::from_millis(30),
            );
        }
    }

    /// The output path dropped the fire of generator `key`'s source (a stop overtook it,
    /// or the source never reached the callback): nothing sounds, so it is no longer
    /// firing; it stays armed, so a new fire can try again.
    fn fire_dropped(&mut self, key: GenKey) {
        tracing::warn!("the output path dropped the generator's fire: it did not start");
        if let GenKey::Meas { meas } = key
            && self.generator.voice(key).is_some_and(|v| v.is_run())
        {
            self.abort_run(meas, SweepFailure::Stopped, "the stimulus did not start");
        }
        self.firing_lost(key);
    }

    /// Generator `key`'s slot is silent though the state says firing: faded out, no
    /// longer firing, still armed with its claims.
    pub(super) fn firing_lost(&mut self, key: GenKey) {
        let Some(slot) = self.generator.voice(key).map(|v| v.slot) else {
            return;
        };
        self.silence_slot(slot, key);
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = false;
            v.fired_by = None;
            v.detached = None;
            v.played = None;
        }
        self.audit(&mut g, GenAction::Stop, None, Some(key));
        self.commit_gen(g);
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

    /// Commits `g` and answers with it as committed: its `rev` stamped.
    pub(super) fn commit_generator(&mut self, g: Gen) -> Result<ReplyBody, ProtoError> {
        self.commit_gen(g);
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }

    /// Commits `g` as the generators: a lease without an id is a new one, named by this
    /// commit's rev; the played sines and the lock are resolved on the state as it is.
    /// Every change of the generators passes here, so the wire entity is always made from
    /// the one the loop holds.
    pub(super) fn commit_gen(&mut self, mut g: Gen) -> Rev {
        let next = Rev(self.store.rev().0 + 1);
        for l in g.leases.iter_mut().filter(|l| l.id.is_none()) {
            l.id = Some(next);
        }
        self.with_lock(&mut g);
        let wire = g.wire(self.store.state().generator.rev);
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
