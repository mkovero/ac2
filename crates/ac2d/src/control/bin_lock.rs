//! The bin lock: the frequency a sine with `on_bin` plays, and whether that puts it on a bin
//! of each running spectrum.
//!
//! A sine whose period divides the FFT block has a whole number of cycles in it, so no
//! window leaks it into its neighbours; that holds only while the generator's clock and the
//! input's are one. The daemon resolves the frequency from the spectra that run, keeps a
//! firing sine there as they change, and says per spectrum whether the evidence shows the
//! clocks to be one ([`BinLock`]).

use std::collections::HashSet;

use ac2_core::timing::TimingConfig;
use ac2_proto::model::{
    BinLock, ClockRelation, GeneratorSettings, LockOff, LockUnknown, MeasKind, Played, Signal,
    SpectrumBinLock, State, StimSignal, nearest_bin, remote_slot,
};
use ac2_proto::units::{Hz, MeasId};

use super::Control;

/// What a sine playing `settings` on `state`'s stream plays, and the lock per running
/// spectrum it is locked to; `(None, [])` for anything but a sine. `lock_off`: the spectra
/// whose fit showed the sine off the bin it was put on since it last fired.
pub(super) fn resolve(
    state: &State,
    settings: &GeneratorSettings,
    lock_off: &HashSet<MeasId>,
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
    for m in state.measurements.iter().filter(|m| m.running) {
        let MeasKind::Spectrum { config } = &m.config.kind else {
            continue;
        };
        // A spectrum measured with a sine it plays as typed keeps out of the lock.
        if let Some(s) = &m.config.stimulus
            && let StimSignal::Sine { on_bin: false, .. } = s.signal
        {
            continue;
        }
        let lock = classify(state, open.clock, config.input, judged_after, || {
            lock_off.contains(&m.id)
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
/// design): a remote input and a fit off the bin contradict it; a drift past its threshold
/// says another clock; one callback, or a drift judged on a long enough span, says one; the
/// rest cannot be told.
fn classify(
    state: &State,
    clock: ClockRelation,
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
    let drift = state.timing.drift;
    if drift.is_some_and(|d| d.warning) {
        return off(LockOff::OtherClock);
    }
    if clock == ClockRelation::SingleCallback {
        return BinLock::Applies;
    }
    match drift {
        Some(d) if d.span.0 >= judged_after => BinLock::Applies,
        Some(_) => BinLock::CantTell {
            why: LockUnknown::DriftSpanShort,
        },
        None => BinLock::CantTell {
            why: LockUnknown::NoLoopback,
        },
    }
}

impl Control {
    /// `g` as it plays on the state now: each firing sine's played frequency, none for
    /// anything else, and the lock of the tone sine (the one sine firing, if one). Every
    /// commit of the generators passes here, so the state never carries a played frequency
    /// the output does not.
    pub(super) fn with_lock(&self, g: &mut super::gen_model::Gen) {
        for v in &mut g.voices {
            v.played = match v.settings().filter(|_| v.firing && v.fires_sine()) {
                Some(s) => resolve(self.store.state(), &s, &self.out.lock_off).0,
                None => None,
            };
        }
        g.bin_lock = match g.tone_sine().and_then(super::gen_model::Voice::settings) {
            Some(s) => resolve(self.store.state(), &s, &self.out.lock_off).1,
            None => Vec::new(),
        };
    }

    /// What the spectra, the stream or the clocks changed for a firing sine: a new played
    /// frequency or lock is committed (and so retuned), anything else leaves the state be.
    /// The commit's rev, when there was one.
    pub(super) fn sync_bin_lock(&mut self) -> Option<ac2_proto::units::Rev> {
        let g = &self.generator;
        if !g.voices.iter().any(|v| v.firing && v.fires_sine()) {
            return None;
        }
        let mut next = g.clone();
        self.with_lock(&mut next);
        let moved = next.bin_lock != g.bin_lock
            || next
                .voices
                .iter()
                .zip(&g.voices)
                .any(|(a, b)| a.played != b.played);
        moved.then(|| self.commit_gen(next))
    }

    /// Moves each firing sine to the frequency the state says it plays. Only the phase
    /// step changes, so the waveform runs on at the same amplitude: no fade, no new source,
    /// no level the output limit has not admitted. The move is under one bin of the
    /// shortest locked FFT (both frequencies are within half a bin of the typed one).
    pub(super) fn retune(&mut self) {
        for v in self.generator.voices.iter().filter(|v| v.firing) {
            let Some(played) = v.played else { continue };
            let Some(tone) = self.slot_out(v.key).and_then(|s| s.tone_ctl.as_ref()) else {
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

    /// A spectrum's fit read the sine off the bin it was put on: its clock differs from the
    /// output's, whatever the stream claims. Kept until the sine fires anew, so a clock seen
    /// to differ once is not trusted on the next quiet frame. A report about another sine
    /// than the one playing, or a spectrum the lock does not hold, changes nothing.
    pub(super) fn fit_off_bin(&mut self, meas: MeasId, played_hz: f64) {
        let g = &self.generator;
        let current = g
            .tone_sine()
            .and_then(|v| v.played)
            .is_some_and(|p| p.bins_of.is_some() && p.freq.0.to_bits() == played_hz.to_bits());
        let held = g
            .bin_lock
            .iter()
            .any(|b| b.meas == meas && !matches!(b.lock, BinLock::DoesNotApply { .. }));
        if current && held && self.out.lock_off.insert(meas) {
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
