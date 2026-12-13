//! What the generators tell the measurement jobs: the start and stop edges and level
//! changes a transfer reads, and the sine a spectrum reads as its tone.
//!
//! The rule for now: every generator's edge goes to every transfer, and spectra get a tone
//! only while exactly one sine fires (with several, no spectrum can tell which one it
//! hears). The functions take the generator that caused them, so a rule per measurement
//! changes no caller.

use ac2_proto::model::{GenKey, MeasKind, Signal};

use super::Control;
use super::gen_model::{Gen, Voice};
use crate::jobs::finder::GeneratorEdge;
use crate::jobs::{JobCmd, SineTone};

/// The one firing generator that plays a sine, when exactly one does.
pub(super) fn tone_voice(g: &Gen) -> Option<&Voice> {
    let mut sines = g.voices.iter().filter(|v| {
        v.firing
            && v.settings()
                .is_some_and(|s| matches!(s.signal, Signal::Sine { .. }))
    });
    let one = sines.next()?;
    sines.next().is_none().then_some(one)
}

/// The frequency (Hz) of the one firing sine: the bin the lock put it on, or as typed;
/// `None` when no sine or several fire.
pub(super) fn firing_sine(g: &Gen) -> Option<f64> {
    tone_voice(g)?.played.map(|p| p.freq.0)
}

/// The sine firing with the round trip a change of it takes to reach the inputs; `None`
/// as for [`firing_sine`].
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
    /// Tells every transfer job generator `key` started or stopped: it places the edge in
    /// the audio a delay find reads. A start is new sound, which a result from before it
    /// does not describe; a stop leaves the result as it was, current for a measurement
    /// stopped with it and aging like any unrenewed result for one left running.
    pub(super) fn generator_edge(&self, key: GenKey, edge: GeneratorEdge) {
        let _ = key;
        for j in self.transfer_jobs() {
            j.send(JobCmd::GeneratorEdge(edge));
            if edge == GeneratorEdge::Started {
                j.send(JobCmd::Stimulus);
            }
        }
    }

    /// Tells every transfer job generator `key` changed (level or outputs): new sound, as a
    /// start is.
    pub(super) fn stimulus_changed(&self, key: GenKey) {
        let _ = key;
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

    /// Tells every spectrum job which sine fires now, when that changed. Called on every
    /// commit of the generators' state, the one place every start, stop, expiry, recovery
    /// and run passes: the state says firing exactly while the output sounds. Only spectrum
    /// jobs read a sine.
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
}
