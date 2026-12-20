//! What the generators tell the measurement jobs: the start and stop edges and level
//! changes a transfer reads, and the sine a spectrum reads as its tone.
//!
//! Each measurement hears the generator that feeds it. A transfer referenced to the
//! loopback's input, or to an output opened as a source (`OUT_BASE + n`), hears the owner
//! of that output, and only its edges restart it; a transfer on any other reference hears a
//! wiring ac2 cannot see, so every generator's edges reach it. A spectrum of an output
//! source reads the sine of that output's owner, the only one its samples carry. Any other
//! spectrum reads its own generator's sine, else the loopback owner's, else the one sine
//! firing on the rig: with several, which one reaches its input is not known, and harmonics
//! read against the wrong one would be false.

use ac2_proto::model::{GenKey, LoopbackRoute, MeasKind, Signal, State, output_source};
use ac2_proto::units::MeasId;

use super::Control;
use super::gen_model::{Gen, Voice};
use crate::jobs::finder::GeneratorEdge;
use crate::jobs::spectrum::ToneFeed;
use crate::jobs::{JobCmd, SineTone};

/// What the tone rules read of one generator.
#[derive(Debug, Clone)]
pub(super) struct Feed {
    pub(super) key: GenKey,
    pub(super) firing: bool,
    /// It plays a sine (a dynamics run's carrier counts).
    pub(super) sine: bool,
    /// The outputs it plays on.
    pub(super) outputs: Vec<u16>,
}

impl Feed {
    /// `v` as the rules read it.
    pub(super) fn of(v: &Voice) -> Self {
        Self {
            key: v.key,
            firing: v.firing,
            sine: v
                .settings()
                .is_some_and(|s| matches!(s.signal, Signal::Sine { .. })),
            outputs: v.plays.routes().iter().map(|r| r.output).collect(),
        }
    }
}

/// Every generator of `g` as the rules read it.
pub(super) fn feeds(g: &Gen) -> Vec<Feed> {
    g.voices.iter().map(Feed::of).collect()
}

/// Which output a spectrum's input is known to carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hears {
    /// Its input is this output's own samples (an output source).
    Source(u16),
    /// Its input is anything else; the loopback's output, when there is one.
    Loopback(Option<u16>),
}

/// Which generator's sine a spectrum reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reads {
    /// This generator's.
    Sine(GenKey),
    /// None: the generator it hears fires no sine, or no sine fires at all.
    Quiet,
    /// None: several sines fire and none is its own or on the loopback.
    Several,
}

/// What a spectrum of `meas` that `hears` reads among `feeds`: on an output source, that
/// output's owner firing; else its own generator firing, else the loopback output's owner
/// firing, else the only sine firing on the rig.
pub(super) fn reads(feeds: &[Feed], meas: MeasId, hears: Hears) -> Reads {
    let of = |f: &Feed| {
        if f.sine {
            Reads::Sine(f.key)
        } else {
            Reads::Quiet
        }
    };
    let firing = || feeds.iter().filter(|f| f.firing);
    let loopback = match hears {
        // The input is the output's samples: no other generator reaches it.
        Hears::Source(o) => {
            return firing()
                .find(|f| f.outputs.contains(&o))
                .map_or(Reads::Quiet, of);
        }
        Hears::Loopback(o) => o,
    };
    if let Some(own) = firing().find(|f| f.key == GenKey::Meas { meas }) {
        return of(own);
    }
    if let Some(lb) = loopback.and_then(|o| firing().find(|f| f.outputs.contains(&o))) {
        return of(lb);
    }
    let mut sines = firing().filter(|f| f.sine);
    match (sines.next(), sines.next()) {
        (None, _) => Reads::Quiet,
        (Some(f), None) => Reads::Sine(f.key),
        (Some(_), Some(_)) => Reads::Several,
    }
}

/// Samples a change of a sine takes to reach the inputs on `state`'s stream.
pub(super) fn latency(state: &State) -> u64 {
    state.stream.open.as_ref().map_or(0, |o| {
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
    })
}

impl Control {
    /// The loopback route of the open stream, if it has one.
    pub(super) fn loopback(&self) -> Option<LoopbackRoute> {
        self.stream.as_ref().and_then(|rt| rt.open.config.loopback)
    }

    /// The output the input of spectrum `meas` is known to carry.
    pub(super) fn hears(&self, meas: MeasId) -> Hears {
        let source = self.meas(meas).ok().and_then(|m| match &m.config.kind {
            MeasKind::Spectrum { config } => output_source(config.input),
            _ => None,
        });
        source.map_or_else(
            || Hears::Loopback(self.loopback().map(|l| l.output)),
            Hears::Source,
        )
    }

    /// What a spectrum of `meas` is told: the sine it reads as played, with the round trip
    /// a change of it takes to reach the inputs, or why none; and whose sine it is.
    pub(super) fn tone_feed(&self, meas: MeasId) -> (Reads, ToneFeed) {
        let g = &self.generator;
        let r = reads(&feeds(g), meas, self.hears(meas));
        let feed = match r {
            Reads::Sine(key) => g
                .voice(key)
                .and_then(|v| v.played)
                .map_or(ToneFeed::Quiet, |p| {
                    ToneFeed::Sine(SineTone {
                        hz: p.freq.0,
                        latency: latency(self.store.state()),
                    })
                }),
            Reads::Quiet => ToneFeed::Quiet,
            Reads::Several => ToneFeed::Several,
        };
        (r, feed)
    }

    /// Tells the transfer jobs generator `key` reaches that it started or stopped: it
    /// places the edge in the audio a delay find reads. A start is new sound, which a
    /// result from before it does not describe; a stop leaves the result as it was, current
    /// for a measurement stopped with it and aging like any unrenewed result for one left
    /// running.
    pub(super) fn generator_edge(&self, key: GenKey, edge: GeneratorEdge) {
        for j in self.transfer_jobs(key) {
            j.send(JobCmd::GeneratorEdge(edge));
            if edge == GeneratorEdge::Started {
                j.send(JobCmd::Stimulus);
            }
        }
    }

    /// Tells the transfer jobs generator `key` reaches that it changed (level or
    /// outputs): new sound, as a start is.
    pub(super) fn stimulus_changed(&self, key: GenKey) {
        for j in self.transfer_jobs(key) {
            j.send(JobCmd::Stimulus);
        }
    }

    /// The transfer jobs generator `key` feeds: on the loopback's input or an output
    /// source only while its slot claims that output (still fading out of it included, so
    /// its stop reaches them); on any other reference, every one.
    fn transfer_jobs(&self, key: GenKey) -> impl Iterator<Item = &crate::jobs::JobHandle> {
        let lb = self.loopback();
        let claims = move |out: u16| {
            self.out
                .slots
                .values()
                .any(|o| o.key == key && (o.outputs.contains(&out) || o.fading.contains(&out)))
        };
        self.jobs.iter().filter_map(move |(id, j)| {
            let m = self.meas(*id).ok()?;
            let MeasKind::Transfer { config } = &m.config.kind else {
                return None;
            };
            let r = config.reference_input;
            let heard = output_source(r).or_else(|| lb.filter(|l| l.input == r).map(|l| l.output));
            heard.is_none_or(claims).then_some(j)
        })
    }

    /// Tells each spectrum job the sine it reads now, when that changed for it. Called on
    /// every commit of the generators' state, the one place every start, stop, expiry,
    /// recovery and run passes (the state says firing exactly while the output sounds),
    /// and after one of the stream or the measurements (the loopback, the spectra).
    pub(super) fn sync_tone(&mut self) {
        let mut sent = std::mem::take(&mut self.out.tones);
        sent.retain(|id, _| self.jobs.contains_key(id));
        for (id, j) in &self.jobs {
            if !self
                .meas(*id)
                .is_ok_and(|m| matches!(m.config.kind, MeasKind::Spectrum { .. }))
            {
                continue;
            }
            // Another generator's sine at the same frequency is a new sine all the same:
            // what the spectrum holds of the old one is no reading of it.
            let told = self.tone_feed(*id);
            if sent.get(id) != Some(&told) {
                j.send(JobCmd::Tone(told.1));
                sent.insert(*id, told);
            }
        }
        self.out.tones = sent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loopback's output in these tests.
    const LB: u16 = 7;
    const HEARS: Hears = Hears::Loopback(Some(LB));

    fn feed(meas: u32, firing: bool, sine: bool, on_loopback: bool) -> Feed {
        Feed {
            key: GenKey::Meas { meas: MeasId(meas) },
            firing,
            sine,
            outputs: if on_loopback {
                vec![0, LB]
            } else {
                vec![meas as u16]
            },
        }
    }

    fn sine_of(meas: u32) -> Reads {
        Reads::Sine(GenKey::Meas { meas: MeasId(meas) })
    }

    #[test]
    fn own_then_loopback_then_the_only_sine() {
        let own_noise = [feed(1, true, false, false), feed(2, true, true, true)];
        assert_eq!(reads(&own_noise, MeasId(1), HEARS), Reads::Quiet);
        let lb = [feed(2, true, true, true), feed(3, true, true, false)];
        assert_eq!(reads(&lb, MeasId(1), HEARS), sine_of(2));
        let lb_noise = [feed(2, true, false, true), feed(3, true, true, false)];
        assert_eq!(reads(&lb_noise, MeasId(1), HEARS), Reads::Quiet);
        // An armed owner of the loopback that is silent leaves the rule to the rest.
        let lb_silent = [feed(2, false, true, true), feed(3, true, true, false)];
        assert_eq!(reads(&lb_silent, MeasId(1), HEARS), sine_of(3));
        let two = [feed(2, true, true, false), feed(3, true, true, false)];
        assert_eq!(reads(&two, MeasId(1), HEARS), Reads::Several);
        assert_eq!(reads(&two, MeasId(2), HEARS), sine_of(2));
        assert_eq!(
            reads(&[feed(2, true, false, false)], MeasId(1), HEARS),
            Reads::Quiet
        );
    }

    #[test]
    fn an_output_source_reads_only_that_outputs_owner() {
        // Meas 1's own sine and the loopback owner's do not reach out 3's samples.
        let other = [feed(1, true, true, false), feed(2, true, true, true)];
        assert_eq!(reads(&other, MeasId(1), Hears::Source(3)), Reads::Quiet);
        let owner = [feed(1, true, true, false), feed(3, true, true, false)];
        assert_eq!(reads(&owner, MeasId(1), Hears::Source(3)), sine_of(3));
        let silent = [feed(3, false, true, false), feed(2, true, true, false)];
        assert_eq!(reads(&silent, MeasId(1), Hears::Source(3)), Reads::Quiet);
    }
}
