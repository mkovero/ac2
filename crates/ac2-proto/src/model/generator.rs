//! Signal generator: signals, band limits, ESS spec, settings, audit and lease.

use serde::{Deserialize, Serialize};

use crate::units::{ClientId, Dbfs, Hz, MeasId, Rev, Samples, Seconds, WallNs};

/// Butterworth band-limit slope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOrder {
    /// 12 dB/oct.
    Second,
    /// 24 dB/oct.
    Fourth,
}

/// Optional band limits on noise.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BandLimit {
    /// High-pass corner.
    pub highpass: Option<Hz>,
    /// Low-pass corner.
    pub lowpass: Option<Hz>,
    /// Slope.
    pub order: FilterOrder,
}

/// Exponential sine sweep.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EssSpec {
    /// Start frequency.
    pub start: Hz,
    /// End frequency.
    pub end: Hz,
    /// Requested duration.
    pub duration: Seconds,
    /// Fade-in.
    pub fade_in: Seconds,
    /// Fade-out.
    pub fade_out: Seconds,
}

impl EssSpec {
    /// Default start frequency of a sweep measurement, Hz.
    pub const DEFAULT_START_HZ: f64 = 20.0;
    /// Default end frequency, Hz.
    pub const DEFAULT_END_HZ: f64 = 20_000.0;
    /// Default requested duration, s.
    pub const DEFAULT_DURATION_S: f64 = 3.0;

    /// A sweep from `start` to `end` in about `duration`, fading in over its first 1/6
    /// octave and out over its last 1/24 octave: it starts and stops without a step, and the
    /// fades stay short enough to leave the band's ends measured.
    pub fn with_fades(start: Hz, end: Hz, duration: Seconds) -> Self {
        let rate = duration.0 / (end.0 / start.0).ln();
        let fade = |octaves: f64| {
            let s = rate * std::f64::consts::LN_2 * octaves;
            Seconds(if s.is_finite() && s > 0.0 { s } else { 0.0 })
        };
        Self {
            start,
            end,
            duration,
            fade_in: fade(1.0 / 6.0),
            fade_out: fade(1.0 / 24.0),
        }
    }
}

/// Generator signal.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Signal {
    /// White noise.
    White,
    /// Pink noise.
    Pink,
    /// Periodic pink noise.
    PeriodicPink {
        /// Period (power of two).
        period: Samples,
    },
    /// Sine.
    Sine {
        /// Frequency as typed.
        freq: Hz,
        /// Played on the nearest bin of the running spectra's shared FFT
        /// ([`Generator::played`]); `false`: played as typed, never moved. A sweep's own
        /// sines ignore it.
        on_bin: bool,
    },
    /// One exponential sine sweep.
    Ess {
        /// Sweep.
        sweep: EssSpec,
    },
}

/// Generator settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratorSettings {
    /// Signal.
    pub signal: Signal,
    /// RMS level.
    pub level: Dbfs,
    /// Band limits (noise only).
    pub band: Option<BandLimit>,
    /// Output channels carrying the stimulus (zero-based).
    pub outputs: Vec<u16>,
}

/// A signal the plain generator plays for a live measurement: never a sweep, which a sweep
/// measurement owns with its own run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeasSignal {
    /// White noise.
    White,
    /// Pink noise.
    Pink,
    /// Periodic pink noise.
    PeriodicPink {
        /// Period (power of two).
        period: Samples,
    },
    /// Sine.
    Sine {
        /// Frequency as typed.
        freq: Hz,
        /// Played on the nearest bin of the running spectra's shared FFT
        /// ([`Generator::played`]); `false`: played as typed, never moved. A sweep's own
        /// sines ignore it.
        on_bin: bool,
    },
}

impl MeasSignal {
    /// The generator signal it is.
    pub fn signal(self) -> Signal {
        match self {
            Self::White => Signal::White,
            Self::Pink => Signal::Pink,
            Self::PeriodicPink { period } => Signal::PeriodicPink { period },
            Self::Sine { freq, on_bin } => Signal::Sine { freq, on_bin },
        }
    }

    /// `s` as a live measurement's signal; `None` for a sweep.
    pub fn of(s: Signal) -> Option<Self> {
        Some(match s {
            Signal::White => Self::White,
            Signal::Pink => Self::Pink,
            Signal::PeriodicPink { period } => Self::PeriodicPink { period },
            Signal::Sine { freq, on_bin } => Self::Sine { freq, on_bin },
            Signal::Ess { .. } => return None,
        })
    }

    /// A noise, which a band limit shapes (a sine has no band).
    pub fn noise(self) -> bool {
        !matches!(self, Self::Sine { .. })
    }
}

/// The stimulus a live measurement (transfer, spectrum, RTA, SPL) is measured with: what
/// the generator plays when armed from it. The daemon keeps and checks it and plays
/// nothing from it; a client arms it with `gen.arm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasStimulus {
    /// Signal.
    pub signal: MeasSignal,
    /// RMS level.
    pub level: Dbfs,
    /// Band limits (noise only).
    pub band: Option<BandLimit>,
    /// Output channels carrying the stimulus (zero-based).
    pub outputs: Vec<u16>,
}

impl MeasStimulus {
    /// The generator settings that play it.
    pub fn settings(&self) -> GeneratorSettings {
        GeneratorSettings {
            signal: self.signal.signal(),
            level: self.level,
            band: self.band,
            outputs: self.outputs.clone(),
        }
    }

    /// `s` as a measurement's stimulus; `None` for a sweep.
    pub fn of(s: &GeneratorSettings) -> Option<Self> {
        Some(Self {
            signal: MeasSignal::of(s.signal)?,
            level: s.level,
            band: s.band,
            outputs: s.outputs.clone(),
        })
    }
}

/// Audited generator action (Q6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenAction {
    /// Lease acquired.
    Acquire,
    /// Lease taken over with force.
    Force,
    /// Armed.
    Arm,
    /// Fired.
    Fire,
    /// Settings changed while armed or firing (`gen.settings`).
    Set,
    /// Stopped (universal).
    Stop,
    /// Lease released.
    Release,
    /// Lease expired.
    Expiry,
    /// The system maximum level (`ceiling`) was lowered.
    CeilingLowered,
    /// The system maximum level (`ceiling`) was raised (an explicit confirmation).
    CeilingRaised,
    /// A loopback detection (`stream.detect_loopback`) is playing its burst: `firing` for
    /// the burst's length, with the burst as the settings.
    LoopbackBurst,
}

/// Last audited action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenAudit {
    /// Action.
    pub action: GenAction,
    /// Client that caused it; for `expiry`, the owner whose lease expired.
    pub client: Option<ClientId>,
    /// When.
    pub at: WallNs,
}

/// Generator entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    /// The generator's own revision: the state rev of the last commit that changed its
    /// owner, lease, armed, firing or settings (whoever made it: a command, a run, the
    /// daemon disarming on a lowered max or an expiry). Every generator command's reply
    /// carries it, so a client tells which of a reply and a published state is newer by it
    /// alone, never by comparing values.
    pub rev: Rev,
    /// The lease the state belongs to: the generator `rev` its acquisition made (the same
    /// as the `lease` of its `gen.acquire` reply); `None` without a holder. A state of an
    /// earlier lease names another.
    pub lease: Option<Rev>,
    /// Lease holder.
    pub owner: Option<ClientId>,
    /// The lease holder is connected on the rig's own host (the local pair), as the daemon
    /// saw its connection: an id never says it. `false` without a holder.
    pub owner_local: bool,
    /// Armed.
    pub armed: bool,
    /// Emitting.
    pub firing: bool,
    /// Current settings, if ever set.
    pub settings: Option<GeneratorSettings>,
    /// System maximum level, dBFS RMS: every emission above it is refused, and the output
    /// path limits samples to the matching peak. Any client may lower it; raising it needs
    /// an explicit confirmation and nothing armed or playing (`gen.ceiling`). Kept by the
    /// daemon across restarts when its outputs reach hardware.
    pub ceiling: Dbfs,
    /// Set while `ceiling` is in force for this run only: a lowering the rig settings file
    /// could not keep (a lower level is always taken). Cleared once the file holds it.
    pub ceiling_not_stored: Option<CeilingNotStored>,
    /// The hard upper bound of `ceiling`, fixed when the daemon started (`ac2d
    /// --max-level`): `ceiling` never exceeds it.
    pub ceiling_bound: Dbfs,
    /// Last audited action.
    pub last_action: Option<GenAudit>,
    /// The sine it fires as played: the typed frequency, or the bin the lock put it on.
    /// `None` unless a sine fires.
    pub played: Option<Played>,
    /// Whether the bin lock applies to each running spectrum the firing sine is locked to
    /// (every running spectrum whose own stimulus does not turn the lock off), by
    /// measurement; empty unless a sine with `on_bin` fires.
    pub bin_lock: Vec<SpectrumBinLock>,
}

/// The frequency a firing sine plays.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Played {
    /// Frequency.
    pub freq: Hz,
    /// The FFT length whose nearest bin it is on: the shortest sine FFT
    /// (`SpecResolution::sine_fft_len`) of the spectra in `bin_lock` the lock does not
    /// exclude. `None`: played as typed (lock off, or no such spectrum).
    pub bins_of: Option<u32>,
}

/// The bin lock as it stands for one running spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpectrumBinLock {
    /// The spectrum measurement.
    pub meas: MeasId,
    /// Whether the sine is on its bins.
    pub lock: BinLock,
}

/// Whether a sine put on a bin of the generator's clock is on a bin of a spectrum's input:
/// only if both run on one clock, which the evidence shows, leaves open, or contradicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum BinLock {
    /// One clock: a local input, and the drift measured on a span long enough to judge
    /// shows none, or one callback carries both and no drift contradicts it.
    Applies,
    /// Not one clock: the spectrum is left out of the FFT the sine is put on, and reads it
    /// between bins.
    DoesNotApply {
        /// Why.
        why: LockOff,
    },
    /// No evidence either way; the spectrum still counts for the FFT.
    CantTell {
        /// Why.
        why: LockUnknown,
    },
}

/// Why the bin lock does not apply to a spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockOff {
    /// The drift between output and input says another clock.
    OtherClock,
    /// An input of another rig: its rate agrees with this one only within its servo's
    /// bound.
    RemoteInput,
    /// The fitted frequency is off the bin the sine was put on by more than the fit's own
    /// uncertainty: whatever the clocks claim, they differ. Kept until the sine fires anew.
    FitOffBin,
}

/// Why it cannot be told whether the bin lock applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockUnknown {
    /// Output and input are not in one callback and no loopback measures their drift.
    NoLoopback,
    /// The drift is measured, but over a span still too short to judge.
    DriftSpanShort,
}

/// Why the max level in force is not in the rig settings file, and what a restart takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CeilingNotStored {
    /// Why the file does not hold it.
    pub reason: String,
    /// The level the file holds, as read whole or last written: what a restart takes.
    /// `None` when the file says nothing the daemon read (the next start takes what it
    /// reads there, or starts quiet).
    pub restart_takes: Option<Dbfs>,
}

/// Lease grant (reply to `gen.acquire` / `gen.refresh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    /// Token to carry in stimulus commands.
    pub lease_token: crate::units::LeaseToken,
    /// Time until expiry without refresh.
    pub expires_in_ms: u32,
    /// The lease's id: the generator `rev` its acquisition made, which every state of this
    /// lease carries as `generator.lease`.
    pub lease: Rev,
}
