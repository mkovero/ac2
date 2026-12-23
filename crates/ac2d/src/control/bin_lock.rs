//! The bin lock: the frequency a sine with `on_bin` plays, and whether that puts it on a bin
//! of each running spectrum.
//!
//! A sine whose period divides the FFT block has a whole number of cycles in it, so no
//! window leaks it into its neighbours; that holds only while the generator's clock and the
//! input's are one. The daemon resolves each sine's frequency from the running spectra that
//! read it ([`super::gen_feed::reads`]), keeps a firing sine there as they change, and says
//! per spectrum whether the evidence shows the clocks to be one ([`BinLock`]). A sine no
//! spectrum reads plays as typed: no other spectrum's bins are its concern.

use std::collections::HashSet;

use ac2_core::timing::TimingConfig;
use ac2_proto::model::{
    BinLock, ClockRelation, GenKey, GeneratorSettings, LockOff, LockUnknown, MeasKind, OpenStream,
    Played, Signal, SpectrumBinLock, State, StimSignal, nearest_bin, output_source, remote_slot,
};
use ac2_proto::units::{Hz, MeasId};

use super::Control;
use super::gen_feed::{Feed, Reads, feeds, reads};

/// What generator `key`'s sine playing `settings` on `state`'s stream plays, and the lock
/// per running spectrum that `reads` it; `(None, [])` for anything but a sine. `lock_off`:
/// the spectra whose fit showed a generator's sine off the bin it was put on since that one
/// last fired.
pub(super) fn resolve(
    state: &State,
    settings: &GeneratorSettings,
    lock_off: &HashSet<(MeasId, GenKey)>,
    key: GenKey,
    reads: impl Fn(MeasId) -> bool,
) -> (Option<Played>, Vec<SpectrumBinLock>) {
    let Signal::Sine { freq, on_bin } = settings.signal else {
        return (None, Vec::new());
    };
    let as_typed = Played {
        freq,
        bins_of: None,
    };
    let Some(open) = state.stream.open.as_ref().filter(|_| on_bin) else {
        return (Some(as_typed), Vec::new());
    };
    let fs = f64::from(open.sample_rate_hz);
    let judged_after = TimingConfig::for_rate(fs).drift_min_span_s;
    let mut locks = Vec::new();
    let mut shortest: Option<usize> = None;
    for m in state
        .measurements
        .iter()
        .filter(|m| m.running && reads(m.id))
    {
        let MeasKind::Spectrum { config } = &m.config.kind else {
            continue;
        };
        // A spectrum measured with a sine it plays as typed keeps out of the lock.
        if let Some(s) = &m.config.stimulus
            && let StimSignal::Sine { on_bin: false, .. } = s.signal
        {
            continue;
        }
        let lock = classify(state, open, config.input, judged_after, || {
            lock_off.contains(&(m.id, key))
        });
        if !matches!(lock, BinLock::DoesNotApply { .. }) {
            let n = config.resolution.sine_fft_len(fs);
            shortest = Some(shortest.map_or(n, |s| s.min(n)));
        }
        locks.push(SpectrumBinLock { meas: m.id, lock });
    }
    let played = match shortest {
        Some(n) => Played {
            freq: Hz(nearest_bin(freq.0, fs, n)),
            bins_of: u32::try_from(n).ok(),
        },
        None => as_typed,
    };
    (Some(played), locks)
}

/// Whether a sine on a bin of the output's clock is on a bin of `input` (§5.2 of the
/// design): a remote input and a fit off the bin contradict it; an output source is the
/// output's own samples, so otherwise it is; a drift past its threshold
/// says another clock; one callback, or a drift judged on a long enough span, says one; the
/// rest cannot be told.
fn classify(
    state: &State,
    open: &OpenStream,
    input: u16,
    judged_after: f64,
    fit_off_bin: impl Fn() -> bool,
) -> BinLock {
    let off = |why| BinLock::DoesNotApply { why };
    if remote_slot(input).is_some() {
        return off(LockOff::RemoteInput);
    }
    if fit_off_bin() {
        return off(LockOff::FitOffBin);
    }
    // The output's own samples share its clock, so the drift and callback tests below
    // have nothing to say about them.
    if output_source(input).is_some() {
        return BinLock::Applies;
    }
    let drift = state.timing.drift;
    if drift.is_some_and(|d| d.warning) {
        return off(LockOff::OtherClock);
    }
    if open.clock == ClockRelation::SingleCallback {
        return BinLock::Applies;
    }
    match drift {
        Some(d) if d.span.0 >= judged_after => BinLock::Applies,
        Some(_) => BinLock::CantTell {
            why: LockUnknown::DriftSpanShort,
        },
        // Nothing that times the loopback has played yet: sweeps do not.
        None if open.config.loopback.is_some() => BinLock::CantTell {
            why: LockUnknown::DriftSpanShort,
        },
        None => BinLock::CantTell {
            why: LockUnknown::NoLoopback,
        },
    }
}

impl Control {
    /// `g` as it plays on the state now: each firing sine's played frequency, on the bins
    /// of the spectra that read it, and per such spectrum the lock of the sine it reads.
    /// Every commit of the generators passes here, so the state never carries a played
    /// frequency the output does not.
    pub(super) fn with_lock(&self, g: &mut super::gen_model::Gen) {
        let fed = feeds(g);
        let mut locks = Vec::new();
        for v in &mut g.voices {
            v.played = match v.settings().filter(|_| v.firing) {
                Some(s) => {
                    let (played, l) =
                        resolve(self.store.state(), &s, &self.out.lock_off, v.key, |m| {
                            reads(&fed, m, self.hears(m)) == Reads::Sine(v.key)
                        });
                    locks.extend(l);
                    played
                }
                None => None,
            };
        }
        locks.sort_by_key(|b| b.meas.0);
        g.bin_lock = locks;
    }

    /// What generator `key` about to fire `settings` plays: on the bins of the spectra
    /// that will read it, the others as they stand.
    pub(super) fn played_at_fire(
        &self,
        key: GenKey,
        settings: &GeneratorSettings,
    ) -> Option<Played> {
        let mut fed = feeds(&self.generator);
        fed.retain(|f| f.key != key);
        fed.push(Feed {
            key,
            firing: true,
            sine: matches!(settings.signal, Signal::Sine { .. }),
            outputs: settings.outputs.clone(),
        });
        resolve(self.store.state(), settings, &self.out.lock_off, key, |m| {
            reads(&fed, m, self.hears(m)) == Reads::Sine(key)
        })
        .0
    }

    /// What the spectra, the stream or the clocks changed for a firing sine: a new played
    /// frequency or lock is committed (and so retuned), anything else leaves the state be.
    /// The commit's rev, when there was one.
    pub(super) fn sync_bin_lock(&mut self) -> Option<ac2_proto::units::Rev> {
        let g = &self.generator;
        if !g.any_firing() {
            return None;
        }
        let mut next = g.clone();
        self.with_lock(&mut next);
        (next != *g).then(|| self.commit_gen(next))
    }

    /// Moves each firing sine to the frequency the state says it plays. Only the phase
    /// step changes, so the waveform runs on at the same amplitude: no fade, no new source,
    /// no level the output limit has not admitted. The move is under one bin of the
    /// shortest locked FFT (both frequencies are within half a bin of the typed one).
    pub(super) fn retune(&mut self) {
        for v in self.generator.voices.iter().filter(|v| v.firing) {
            let (Some(played), Some(tone)) = (
                v.played,
                self.out
                    .slots
                    .get(&v.slot)
                    .and_then(|o| o.tone_ctl.as_ref()),
            ) else {
                continue;
            };
            if tone.freq_hz().to_bits() == played.freq.0.to_bits() {
                continue;
            }
            if let Err(e) = tone.set_freq_hz(played.freq.0) {
                tracing::warn!("sine not moved to {} Hz: {e}", played.freq.0);
            }
        }
    }

    /// A spectrum's fit read the sine it reads off the bin it was put on: its clock differs
    /// from the output's, whatever the stream claims. Kept until that sine fires anew, so a
    /// clock seen to differ once is not trusted on the next quiet frame. A report about
    /// another sine than the one it reads, or a spectrum the lock does not hold, changes
    /// nothing.
    pub(super) fn fit_off_bin(&mut self, meas: MeasId, played_hz: f64) {
        let g = &self.generator;
        let Reads::Sine(key) = reads(&feeds(g), meas, self.hears(meas)) else {
            return;
        };
        let current = g
            .voice(key)
            .and_then(|v| v.played)
            .is_some_and(|p| p.bins_of.is_some() && p.freq.0.to_bits() == played_hz.to_bits());
        let held = g
            .bin_lock
            .iter()
            .any(|b| b.meas == meas && !matches!(b.lock, BinLock::DoesNotApply { .. }));
        if current && held && self.out.lock_off.insert((meas, key)) {
            tracing::info!(
                "bin lock: measurement {} reads the sine off its bin",
                meas.0
            );
            self.sync_bin_lock();
        }
    }
}

#[cfg(test)]
#[path = "bin_lock_tests.rs"]
mod tests;
