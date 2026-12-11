//! Each generator's slot on the open stream: one slot per output, so there is always one
//! for every generator (each owns at least one output). A generator takes the lowest slot
//! no other holds, a silent one first, routes it to its outputs, and lets it go when it
//! is stopped or disarmed; the callback hands an output to its next owner only once the
//! last one's fade-out has ended.

use std::time::Instant;

use ac2_audio::{Gain, Generation, GeneratorHandle, OutputState, Slot};
use ac2_core::generator::{
    Generator as CoreGenerator, GeneratorConfig, Signal as CoreSignal, dbfs_to_rms,
};
use ac2_proto::ProtoError;
use ac2_proto::model::{GenAction, GenKey, GeneratorSettings, Route, Signal};
use ac2_proto::units::Rev;

use crate::conv;
use crate::jobs::finder::GeneratorEdge;
use crate::route::Peer;
use crate::stimulus::{CoreSource, controlled_level};
use crate::util::{internal, random_u64, refused};

use super::{Control, SlotOut, SourceKey, gen_err};

/// Fires `slot`'s source of `generation` at unity gain under a gate open until `deadline`;
/// says whether it starts sounding (it was silent or fading out).
pub(super) fn start_output(
    h: &mut GeneratorHandle,
    slot: Slot,
    generation: Generation,
    deadline: Instant,
) -> Result<bool, ProtoError> {
    let starts = !matches!(h.state(slot), OutputState::Active | OutputState::FadingIn);
    h.set_gain(slot, Gain::UNITY);
    h.fire(slot, generation, Some(deadline))
        .map_err(|e| match e {
            ac2_audio::SlotError::Level(l) => refused(l.to_string()),
            e => internal(e.to_string()),
        })?;
    Ok(starts)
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

/// The gate a fire plays under: the lease that fires (none for the daemon's own) and its
/// deadline.
#[derive(Clone, Copy)]
pub(super) struct Gate {
    pub(super) lease: Option<Rev>,
    pub(super) deadline: Instant,
}

/// A sound whose every check has passed: what is left can only fail inside the stream.
pub(super) enum Ready {
    /// A new source for a changed signal or band (or nothing playing).
    Source(Box<CoreGenerator>, SourceKey),
    /// The playing source at the new level.
    Level,
}

impl Control {
    fn slot_index(&self, key: GenKey) -> Option<usize> {
        self.out.slots.iter().position(|s| s.key == key)
    }

    /// Generator `key`'s slot on the open stream, if it has one.
    pub(super) fn slot_out(&self, key: GenKey) -> Option<&SlotOut> {
        self.out.slots.iter().find(|s| s.key == key)
    }

    /// Generator `key`'s slot on the open stream, given one if it has none: the lowest
    /// slot no generator holds, one that has ended its fade first.
    pub(super) fn slot_for(&mut self, key: GenKey) -> Result<Slot, ProtoError> {
        if let Some(s) = self.slot_out(key) {
            return Ok(s.slot);
        }
        let rt = self
            .stream
            .as_ref()
            .ok_or_else(|| refused("no open stream to play into"))?;
        // A slot still fading out of the outputs it left is held too, until its fade has
        // ended: one fading slot per output it left at most, so a free slot remains.
        let held = |i: u16| {
            self.out.slots.iter().any(|s| s.slot.index() == i)
                || rt.fading().iter().any(|f| f.slot.index() == i)
        };
        let free: Vec<Slot> = (0..rt.output_channels)
            .filter(|&i| !held(i))
            .map(Slot::new)
            .collect();
        let slot = free
            .iter()
            .copied()
            .find(|&s| rt.gen_handle.state(s) == OutputState::Silent)
            .or_else(|| free.first().copied())
            .ok_or_else(|| internal("no generator slot left on the stream"))?;
        self.out.slots.push(SlotOut {
            key,
            slot,
            generation: None,
            level: None,
            source: None,
            tone_ctl: None,
            fired_by: None,
        });
        Ok(slot)
    }

    /// Routes generator `key` to `routes` on the open stream, its claims checked before.
    pub(super) fn route(&mut self, key: GenKey, routes: &[Route]) -> Result<(), ProtoError> {
        let slot = self.slot_for(key)?;
        match self.stream.as_mut() {
            Some(rt) => rt.set_routes(key, slot, routes),
            None => Err(refused("no open stream to play into")),
        }
    }

    /// Generator `key`'s slot faded out and its source handed back; the slot and its
    /// routes stay with the generator, which is no longer firing.
    pub(super) fn silence(&mut self, key: GenKey) {
        let Some(i) = self.slot_index(key) else {
            return;
        };
        let slot = self.out.slots[i].slot;
        let sounding = self.stream.as_ref().is_some_and(|rt| {
            let sounding = rt.gen_handle.state(slot) != OutputState::Silent;
            rt.gen_handle.stop(slot);
            sounding
        });
        let s = &mut self.out.slots[i];
        s.generation = None;
        s.level = None;
        s.source = None;
        s.tone_ctl = None;
        s.fired_by = None;
        if sounding {
            self.generator_edge(GeneratorEdge::Stopped);
        }
    }

    /// Generator `key`'s slot faded out and let go: its outputs stay claimed for it until
    /// the fade has ended, and are free for another generator then.
    pub(super) fn release_slot(&mut self, key: GenKey) {
        self.silence(key);
        let Some(i) = self.slot_index(key) else {
            return;
        };
        let slot = self.out.slots[i].slot;
        if let Some(rt) = self.stream.as_mut()
            && let Err(e) = rt.set_routes(key, slot, &[])
        {
            // Kept, so the slot table never says free what the output path still routes:
            // the next generator takes another slot, and this one is let go again with the
            // stream.
            tracing::error!("generator slot {} not let go: {}", slot.index(), e.msg);
            return;
        }
        self.out.slots.remove(i);
    }

    /// Cuts a loopback detection's burst: whatever stops every generator stops every sound
    /// the rig makes for a client.
    pub(super) fn cut_burst(&mut self) {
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
    }

    /// Generators `keys` faded out and disarmed, their outputs let go, audited as `action`
    /// by `client`; whether any was armed.
    pub(super) fn disarm_gens(
        &mut self,
        keys: &[GenKey],
        action: GenAction,
        client: Option<&Peer>,
    ) -> bool {
        let mut g = self.generator.clone();
        let gone: Vec<GenKey> = keys.iter().copied().filter(|k| g.remove(*k)).collect();
        for k in &gone {
            self.release_slot(*k);
        }
        if gone.is_empty() {
            return false;
        }
        g.detecting = self.generator.detecting;
        let key = match gone.as_slice() {
            [k] => Some(*k),
            _ => None,
        };
        self.audit(&mut g, action, client, key);
        self.commit_gen(g);
        true
    }

    /// Every generator faded out and disarmed and the burst cut: stop-all, a session load,
    /// a stream closed or lost; every arm waiting for a fade refused, saying `why`. Whether any
    /// generator was armed.
    pub(super) fn stop_all_gens(
        &mut self,
        action: GenAction,
        client: Option<&Peer>,
        why: &str,
    ) -> bool {
        self.refuse_waiting_arms(None, why);
        self.cut_burst();
        if let Some(rt) = &self.stream {
            rt.gen_handle.stop_all();
        }
        let keys: Vec<GenKey> = self.generator.voices.iter().map(|v| v.key).collect();
        let armed = self.disarm_gens(&keys, action, client);
        // A slot no armed generator holds still fades out: nothing is left to own it.
        for k in self.out.slots.iter().map(|s| s.key).collect::<Vec<_>>() {
            self.release_slot(k);
        }
        armed
    }

    /// Plays `st` as generator `key` under `gate`: a new source when the signal or band
    /// changed (or nothing plays), else the playing source at the new level.
    pub(super) fn sound(
        &mut self,
        key: GenKey,
        st: &GeneratorSettings,
        signal: CoreSignal,
        gate: Gate,
    ) -> Result<(), ProtoError> {
        let ready = self.ready_sound(key, st, signal)?;
        self.play(key, ready, st, gate)
    }

    /// Every reason `st` cannot play as generator `key`, checked before anything changes:
    /// no stream, a detection's burst, a signal the generator refuses, a peak past the
    /// output limit. A new source is built here, so playing it only hands it over.
    pub(super) fn ready_sound(
        &self,
        key: GenKey,
        st: &GeneratorSettings,
        signal: CoreSignal,
    ) -> Result<Ready, ProtoError> {
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to emit on"));
        };
        if self.pending.detecting.is_some() {
            return Err(refused(
                "a loopback detection is playing its burst; fire once it is done",
            ));
        }
        let sk = source_key(st);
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
        match self.slot_out(key) {
            Some(SlotOut {
                level: Some((lc, crest)),
                source: Some(source),
                generation: Some(_),
                ..
            }) if *source == sk => {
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
                Ok(Ready::Source(Box::new(g), sk))
            }
        }
    }

    /// `st`'s peak (its level times the signal's crest) admitted by the output limit:
    /// checked at the arm, so a signal too spiky for the limit is refused before it is
    /// armed rather than at its fire.
    pub(super) fn check_peak(
        &self,
        st: &GeneratorSettings,
        signal: CoreSignal,
    ) -> Result<(), ProtoError> {
        let sample_rate = self.stream.as_ref().map_or(48_000, |rt| rt.sample_rate);
        let g = CoreGenerator::new(&GeneratorConfig {
            signal,
            sample_rate: f64::from(sample_rate),
            seed: 0,
            band: conv::band_limit(st.band),
            level_dbfs: st.level.0,
            ceiling_dbfs: self.s.ceiling_dbfs,
        })
        .map_err(gen_err)?;
        if self
            .s
            .max_level
            .admits_peak(dbfs_to_rms(st.level.0) * g.crest_factor())
        {
            Ok(())
        } else {
            Err(refused("the signal's peak would exceed the output limit"))
        }
    }

    /// `ready` on generator `key`'s slot, its checks passed: the new source handed over and
    /// fired, or the playing one at `st`'s level; either way under `gate` from now.
    pub(super) fn play(
        &mut self,
        key: GenKey,
        ready: Ready,
        st: &GeneratorSettings,
        gate: Gate,
    ) -> Result<(), ProtoError> {
        let slot = self.slot_for(key)?;
        let i = self
            .slot_index(key)
            .ok_or_else(|| internal("generator slot lost"))?;
        let rt = self.stream.as_mut().ok_or_else(|| refused("no stream"))?;
        match ready {
            Ready::Source(g, sk) => {
                let crest = g.crest_factor();
                let lc = g.level_control();
                let tone = g.tone_control();
                let level = controlled_level(&g, st.level.0, self.s.ceiling_dbfs);
                // A fresh generation: the slot plays it only once this fire is taken, and
                // the old source fades out first.
                let generation = rt
                    .gen_handle
                    .set_source(slot, Box::new(CoreSource(*g)), level)
                    .map_err(|e| internal(e.to_string()))?;
                let s = &mut self.out.slots[i];
                s.level = Some((lc, crest));
                s.tone_ctl = tone;
                s.source = Some(sk);
                s.generation = Some(generation);
                match start_output(&mut rt.gen_handle, slot, generation, gate.deadline) {
                    Ok(starts) => {
                        self.out.slots[i].fired_by = gate.lease;
                        #[cfg(feature = "fault-injection")]
                        self.overtake_fault(slot);
                        if starts {
                            self.generator_edge(GeneratorEdge::Started);
                        }
                    }
                    Err(e) => {
                        // The source is queued but will never be fired: silence the slot
                        // and forget it, so nothing reads as in place.
                        self.silence(key);
                        return Err(e);
                    }
                }
            }
            Ready::Level => {
                rt.gen_handle
                    .set_level(slot, dbfs_to_rms(st.level.0))
                    .map_err(|e| refused(e.to_string()))?;
                // The source in place keeps its fire; only its gate moves. A fire per level
                // step would fill the fire ring under a dragged level.
                rt.gen_handle.refresh(slot, gate.deadline);
                self.out.slots[i].fired_by = gate.lease;
                self.stimulus_level();
            }
        }
        Ok(())
    }

    /// Hands a source with no level control (a run's train or programme) to generator
    /// `key`'s slot and fires it under `gate`.
    pub(super) fn play_fixed(
        &mut self,
        key: GenKey,
        source: Box<dyn ac2_audio::SignalSource>,
        level: ac2_audio::SourceLevel,
        gate: Gate,
    ) -> Result<(), ProtoError> {
        let slot = self.slot_for(key)?;
        let i = self
            .slot_index(key)
            .ok_or_else(|| internal("generator slot lost"))?;
        let rt = self.stream.as_mut().ok_or_else(|| refused("no stream"))?;
        let generation = rt
            .gen_handle
            .set_source(slot, source, level)
            .map_err(|e| internal(e.to_string()))?;
        let s = &mut self.out.slots[i];
        // The train is no level-controlled generator: a later fire builds its own source.
        s.level = None;
        s.source = None;
        s.tone_ctl = None;
        s.generation = Some(generation);
        match start_output(&mut rt.gen_handle, slot, generation, gate.deadline) {
            Ok(starts) => {
                self.out.slots[i].fired_by = gate.lease;
                #[cfg(feature = "fault-injection")]
                self.overtake_fault(slot);
                if starts {
                    self.generator_edge(GeneratorEdge::Started);
                }
                Ok(())
            }
            Err(e) => {
                self.silence(key);
                Err(e)
            }
        }
    }

    /// Injected faults: a stop of the output path's own overtakes the fire just issued on
    /// `slot`, or an output limit tightened far below it.
    #[cfg(feature = "fault-injection")]
    pub(super) fn overtake_fault(&self, slot: Slot) {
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
    }
}
