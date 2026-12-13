//! The output path's slots as the generators use them: which slot plays for which
//! generator, the outputs each claims, and how a slot is given a source, fired, stopped and
//! released.
//!
//! A generator's claim is its slot's routes in the generator handle: one owner per output,
//! never a sum. A stopped generator's claims are released at once; the callback keeps a new
//! slot off an output until the old one's fade-out there has ended.

use std::collections::BTreeMap;
use std::time::Instant;

use ac2_audio::{Gain, Generation, GeneratorHandle, OutputState, RouteError, Slot, SourceLevel};
use ac2_core::generator::{
    Generator as CoreGenerator, GeneratorConfig, LevelControl, Signal as CoreSignal, ToneControl,
    dbfs_to_rms,
};
use ac2_proto::model::{GenKey, GeneratorSettings, Route, Signal};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError};

use crate::conv;
use crate::jobs::finder::GeneratorEdge;
use crate::stimulus::{CoreSource, controlled_level};
use crate::util::{internal, perr_detail, random_u64, refused};

use super::{Control, SourceKey, gen_err};

/// What the control side keeps of one slot in use: the generator it plays for (or played
/// for last, while its routes wait to be cleared), the outputs it was routed to and the
/// source it was handed.
pub(super) struct SlotOut {
    pub(super) key: GenKey,
    /// The outputs last routed to it; kept after the release, so a new claim on the same
    /// outputs can take the slot while it still fades out there.
    pub(super) outputs: Vec<u16>,
    /// Its routes are cleared in the handle. A clear the routing queue refused is retried
    /// on the loop tick: until then the handle still routes it, so it is not free.
    pub(super) released: bool,
    /// The generation of the source last handed to it: a fire names it, and a dropped fire
    /// of it means the slot never started.
    pub(super) generation: Option<Generation>,
    /// The playing source's level control and crest factor: a level raised on it must keep
    /// its peak (level × crest) within the output limit, as a new source must.
    pub(super) level: Option<(LevelControl, f64)>,
    pub(super) source: Option<SourceKey>,
    /// The playing sine's frequency control: the bin lock retunes it in place.
    pub(super) tone_ctl: Option<ToneControl>,
}

/// The slots in use, by slot.
pub(super) type SlotTable = BTreeMap<Slot, SlotOut>;

/// A sound whose every check has passed: what is left can only fail inside the stream.
pub(super) enum Ready {
    /// A new source for a changed signal or band (or nothing playing).
    Source(Box<CoreGenerator>, SourceKey),
    /// The playing source at the new level.
    Level,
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

/// Fires `slot`'s source of `generation` at unity gain under a gate open until `deadline`.
pub(super) fn start_output(
    h: &mut GeneratorHandle,
    slot: Slot,
    generation: Generation,
    deadline: Instant,
) -> Result<(), ProtoError> {
    h.set_gain(slot, Gain::UNITY);
    h.fire(slot, generation, Some(deadline))
        .map_err(|e| match e {
            ac2_audio::SlotError::Level(l) => refused(l.to_string()),
            e => internal(e.to_string()),
        })
}

/// An output another generator holds, refused with its owner.
fn output_owned(output: u16, owner: GenKey, name: &str) -> ProtoError {
    perr_detail(
        ErrorCode::Refused,
        format!("output {} is played by {name}: stop it first", output + 1),
        ErrorDetail::OutputOwned { output, owner },
    )
}

impl Control {
    /// How a refusal names generator `key`: its measurement, or the ad-hoc generator.
    pub(super) fn gen_name(&self, key: GenKey) -> String {
        match key {
            GenKey::Meas { meas } => self.meas(meas).map_or_else(
                |_| format!("measurement {}", meas.0),
                |m| m.config.name.clone(),
            ),
            GenKey::Adhoc { .. } => "the ad-hoc generator".to_owned(),
        }
    }

    /// Refused when an output of `routes` is held by another slot than `own`: by another
    /// generator, or by one stopped whose routes the handle has not cleared yet.
    pub(super) fn check_claims(
        &self,
        routes: &[Route],
        own: Option<Slot>,
    ) -> Result<(), ProtoError> {
        let Some(rt) = &self.stream else {
            return Ok(());
        };
        for r in routes {
            let Some(slot) = rt.gen_handle.owner(r.output).filter(|s| Some(*s) != own) else {
                continue;
            };
            let owner = self
                .generator
                .voices
                .iter()
                .find(|v| v.slot == slot)
                .map(|v| v.key)
                .or_else(|| self.out.slots.get(&slot).map(|s| s.key));
            if let Some(owner) = owner {
                return Err(output_owned(r.output, owner, &self.gen_name(owner)));
            }
            return Err(refused(format!(
                "output {} is still routed to a generator slot",
                r.output + 1
            )));
        }
        Ok(())
    }

    /// A slot for a generator claiming `outputs`: one silent and unrouted, else one a
    /// stopped generator still fades out on those outputs; `None` when every slot is busy.
    pub(super) fn pick_slot(&mut self, outputs: &[u16]) -> Option<Slot> {
        let rt = self.stream.as_ref()?;
        let h = &rt.gen_handle;
        self.out
            .slots
            .retain(|s, o| !(o.released && h.state(*s) == OutputState::Silent));
        let free = (0..h.output_channels()).map(Slot::new).find(|s| {
            !self.out.slots.contains_key(s)
                && h.routes(*s).is_empty()
                && h.state(*s) == OutputState::Silent
        });
        if free.is_some() {
            return free;
        }
        let fading = self
            .out
            .slots
            .iter()
            .find(|(_, o)| o.released && o.outputs.iter().any(|x| outputs.contains(x)))
            .map(|(s, _)| *s)?;
        self.out.slots.remove(&fading);
        Some(fading)
    }

    /// Routes `slot` to `routes` for generator `key`: its claim from now on.
    pub(super) fn claim_slot(
        &mut self,
        slot: Slot,
        key: GenKey,
        routes: &[Route],
    ) -> Result<(), ProtoError> {
        let rt = self
            .stream
            .as_mut()
            .ok_or_else(|| refused("no open stream"))?;
        rt.set_routes(slot, routes)?;
        let outputs = routes.iter().map(|r| r.output).collect();
        let e = self.out.slots.entry(slot).or_insert_with(|| SlotOut {
            key,
            outputs: Vec::new(),
            released: false,
            generation: None,
            level: None,
            source: None,
            tone_ctl: None,
        });
        e.key = key;
        e.outputs = outputs;
        e.released = false;
        Ok(())
    }

    /// Fades `slot` out and forgets its source; its claim stays.
    pub(super) fn silence_slot(&mut self, slot: Slot, key: GenKey) {
        let sounding = self
            .stream
            .as_ref()
            .is_some_and(|rt| rt.gen_handle.state(slot) != OutputState::Silent);
        if let Some(rt) = &self.stream {
            rt.gen_handle.stop(slot);
        }
        if sounding {
            self.generator_edge(key, GeneratorEdge::Stopped);
        }
        if let Some(o) = self.out.slots.get_mut(&slot) {
            o.generation = None;
            o.level = None;
            o.source = None;
            o.tone_ctl = None;
        }
    }

    /// Clears `slot`'s routes in the handle: its outputs are free for another generator.
    /// A full routing queue leaves the claim standing until the loop tick retries it.
    pub(super) fn release_slot(&mut self, slot: Slot) {
        let Some(rt) = self.stream.as_mut() else {
            self.out.slots.remove(&slot);
            return;
        };
        let released = match rt.gen_handle.set_routes(slot, &[]) {
            Ok(()) => true,
            Err(RouteError::QueueFull) => false,
            Err(e) => {
                tracing::error!("generator slot {} not released: {e}", slot.index());
                false
            }
        };
        if let Some(o) = self.out.slots.get_mut(&slot) {
            o.released = released;
        }
    }

    /// `slot` faded out and its claims released.
    pub(super) fn stop_slot(&mut self, slot: Slot, key: GenKey) {
        self.silence_slot(slot, key);
        self.release_slot(slot);
    }

    /// Retries the releases the routing queue refused, for slots no generator holds now.
    pub(super) fn retry_releases(&mut self) {
        let waiting: Vec<Slot> = self
            .out
            .slots
            .iter()
            .filter(|(s, o)| !o.released && !self.generator.voices.iter().any(|v| v.slot == **s))
            .map(|(s, _)| *s)
            .collect();
        for s in waiting {
            self.release_slot(s);
        }
    }

    /// Whether any slot still sounds or fades out.
    pub(super) fn any_slot_sounding(&self) -> bool {
        self.stream.as_ref().is_some_and(|rt| {
            (0..rt.gen_handle.output_channels())
                .any(|s| rt.gen_handle.state(Slot::new(s)) != OutputState::Silent)
        })
    }

    /// A source for `st` on the open stream; refused when its peak would pass the output
    /// limit.
    pub(super) fn build_source(
        &self,
        st: &GeneratorSettings,
        signal: CoreSignal,
    ) -> Result<CoreGenerator, ProtoError> {
        let Some(rt) = self.stream.as_ref() else {
            return Err(refused("no open stream to emit on"));
        };
        let g = CoreGenerator::new(&GeneratorConfig {
            signal,
            sample_rate: f64::from(rt.sample_rate),
            seed: random_u64(),
            band: conv::band_limit(st.band),
            level_dbfs: st.level.0,
            ceiling_dbfs: self.s.ceiling_dbfs,
        })
        .map_err(gen_err)?;
        self.admits_peak(st, g.crest_factor())?;
        Ok(g)
    }

    /// `st`'s level × `crest` within the output limit.
    fn admits_peak(&self, st: &GeneratorSettings, crest: f64) -> Result<(), ProtoError> {
        if self
            .s
            .max_level
            .admits_peak(dbfs_to_rms(st.level.0) * crest)
        {
            Ok(())
        } else {
            Err(refused("the signal's peak would exceed the output limit"))
        }
    }

    /// Every reason `st` cannot play on `slot`, checked before anything changes: no stream,
    /// a detection's burst, a signal the generator refuses, a peak past the output limit. A
    /// new source is built here, so playing it only hands it over.
    pub(super) fn ready_sound(
        &self,
        slot: Slot,
        st: &GeneratorSettings,
        signal: CoreSignal,
    ) -> Result<Ready, ProtoError> {
        if self.stream.is_none() {
            return Err(refused("no open stream to emit on"));
        }
        if self.pending.detecting.is_some() {
            return Err(refused(
                "a loopback detection is playing its burst; fire once it is done",
            ));
        }
        let key = source_key(st);
        match self.out.slots.get(&slot) {
            Some(SlotOut {
                level: Some((lc, crest)),
                source: Some(s),
                ..
            }) if *s == key => {
                self.admits_peak(st, *crest)?;
                lc.check_level_dbfs(st.level.0).map_err(gen_err)?;
                Ok(Ready::Level)
            }
            _ => {
                let g = self.build_source(st, signal)?;
                Ok(Ready::Source(Box::new(g), key))
            }
        }
    }

    /// `ready` on `slot` of generator `key`, its checks passed: the new source handed over
    /// and fired under a gate open until `deadline`, or the playing one at `st`'s level.
    pub(super) fn play(
        &mut self,
        slot: Slot,
        key: GenKey,
        ready: Ready,
        st: &GeneratorSettings,
        deadline: Instant,
    ) -> Result<(), ProtoError> {
        let rt = self.stream.as_mut().ok_or_else(|| refused("no stream"))?;
        match ready {
            Ready::Source(g, source) => {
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
                if let Some(o) = self.out.slots.get_mut(&slot) {
                    o.level = Some((lc, crest));
                    o.tone_ctl = tone;
                    o.source = Some(source);
                    o.generation = Some(generation);
                }
                match start_output(&mut rt.gen_handle, slot, generation, deadline) {
                    Ok(()) => {
                        #[cfg(feature = "fault-injection")]
                        self.overtake_fault(slot);
                        // Every fired generation is new sound, a swapped signal included:
                        // no average from before it may stand.
                        self.generator_edge(key, GeneratorEdge::Started);
                    }
                    Err(e) => {
                        // The source is queued but will never be fired: silence the slot
                        // and forget it, so nothing reads as in place.
                        self.silence_slot(slot, key);
                        return Err(e);
                    }
                }
            }
            Ready::Level => {
                if self
                    .out
                    .slots
                    .get(&slot)
                    .and_then(|o| o.generation)
                    .is_none()
                {
                    return Err(internal("no source in place to set the level of"));
                }
                rt.gen_handle
                    .set_level(slot, dbfs_to_rms(st.level.0))
                    .map_err(|e| refused(e.to_string()))?;
                // The source in place keeps its fire; only its gate moves. A fire per level
                // step would fill the fire ring under a dragged level.
                rt.gen_handle.refresh(slot, deadline);
                self.stimulus_changed(key);
            }
        }
        Ok(())
    }

    /// A run's `source` handed to the slot of run generator `key` on `outputs` and fired
    /// under lease `lease`'s gate: the run re-claims its outputs as it fires.
    pub(super) fn play_run(
        &mut self,
        key: GenKey,
        lease: ac2_proto::units::Rev,
        outputs: &[u16],
        source: Box<dyn ac2_audio::SignalSource>,
        level: SourceLevel,
    ) -> Result<Generation, ProtoError> {
        let (slot, before) = self
            .generator
            .voice(key)
            .map(|v| (v.slot, v.plays.routes()))
            .ok_or_else(|| internal("the run's generator is not armed"))?;
        let routes = super::gen_model::Plays::run_routes(outputs);
        self.check_claims(&routes, Some(slot))?;
        let deadline = self.refresh_deadline(lease);
        self.claim_slot(slot, key, &routes)?;
        let rt = self
            .stream
            .as_mut()
            .ok_or_else(|| refused("no open stream to play into"))?;
        let played = (|| {
            let generation = rt
                .gen_handle
                .set_source(slot, source, level)
                .map_err(|e| internal(e.to_string()))?;
            start_output(&mut rt.gen_handle, slot, generation, deadline).map(|()| generation)
        })();
        match played {
            Ok(generation) => {
                // The run is no level-controlled generator: a later fire builds its own
                // source.
                if let Some(o) = self.out.slots.get_mut(&slot) {
                    o.level = None;
                    o.source = None;
                    o.tone_ctl = None;
                    o.generation = Some(generation);
                }
                self.generator_edge(key, GeneratorEdge::Started);
                #[cfg(feature = "fault-injection")]
                self.overtake_fault(slot);
                Ok(generation)
            }
            Err(e) => {
                // The generator stays armed on the outputs it states: the claim goes back
                // to them, so the handle never routes outputs the state does not name.
                self.silence_slot(slot, key);
                Err(self.routes_back(slot, key, &before, e))
            }
        }
    }
}
