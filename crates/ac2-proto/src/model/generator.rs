//! Signal generator: signals, band limits, a sweep measurement's ESS spec, settings, audit
//! and lease.

use serde::{Deserialize, Serialize};

use super::gen_state::{GenKey, GenState, LeaseInfo};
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
    /// Fade-in, played only where no lower start fits. A sweep run starts up to two octaves
    /// below `start` and fades in up to it, in place of this; `start` is kept, and this fades
    /// it in, where that sweep would start under 1 Hz or play less than one cycle per rate
    /// constant (`duration / ln(end / start)`): from about 1 Hz, or in a very short sweep
    /// (from 20 Hz to 20 kHz, about half a second). With `fade_out` it must fit in the sweep
    /// either way.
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
        /// ([`GenState::played`]); `false`: played as typed, never moved.
        on_bin: bool,
    },
}

/// A live generator's settings with every output at its level: what a client's bar and
/// tests build a [`StimSpec`] from.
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

/// Audited generator action (Q6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenAction {
    /// Lease acquired.
    Acquire,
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
    /// The max level was lowered.
    MaxLevelLowered,
    /// The max level was raised (typed twice).
    MaxLevelRaised,
    /// A loopback detection (`stream.detect_loopback`) is playing its burst: `detecting`
    /// for the burst's length.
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
    /// The generator it acted on; `None` for a lease, the max level or a detection.
    pub r#gen: Option<GenKey>,
    /// When.
    pub at: WallNs,
}

/// Generator entity: every armed or firing generator, the leases of the clients that
/// command them, and the limits every generator plays under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    /// The generator's own revision: the state rev of the last commit that changed what
    /// plays or may play (leases, generators, a detection, the bin lock), whoever made it:
    /// a command, a run, the daemon disarming on a lowered max or an expiry. Every
    /// generator command's reply carries it, so a client tells which of a reply and a
    /// published state is newer by it alone, never by comparing values.
    pub rev: Rev,
    /// The clients' leases: liveness only, any client may command any generator.
    pub leases: Vec<LeaseInfo>,
    /// Every armed or firing generator, one per key.
    pub generators: Vec<GenState>,
    /// A loopback detection (`stream.detect_loopback`) is playing its burst: on a stream of
    /// its own, never a generator.
    pub detecting: bool,
    /// Samples the output path limited or found not finite on the open stream: non-zero
    /// means a level reached the output above what admission let through.
    pub limited: u64,
    /// The max level, dBFS RMS: every emission above it is refused, and the output path
    /// limits samples to the matching peak. The one limit: up to 0 dBFS, set by
    /// `gen.max_level` only. Any controlling client may lower it; a raise is typed twice and
    /// needs nothing armed or playing. Kept by the daemon across restarts when its outputs
    /// reach hardware.
    pub max_level: Dbfs,
    /// Set while `max_level` is in force for this run only: a lowering the rig settings file
    /// could not keep (a lower level is always taken). Cleared once the file holds it.
    pub max_level_not_stored: Option<MaxLevelNotStored>,
    /// Who set `max_level` last. `None`: nobody did, it is the level the rig started with.
    pub max_level_by: Option<MaxLevelBy>,
    /// Last audited action.
    pub last_action: Option<GenAudit>,
    /// Whether the bin lock applies to each running spectrum the firing sine is locked to
    /// (every running spectrum whose own stimulus does not turn the lock off), by
    /// measurement; empty unless a sine with `on_bin` fires.
    pub bin_lock: Vec<SpectrumBinLock>,
}

impl Generator {
    /// Anything armed or firing: what a raise of the max or a detection waits for.
    pub fn armed_or_firing(&self) -> bool {
        self.generators.iter().any(|g| g.armed || g.firing)
    }

    /// Any generator firing.
    pub fn firing(&self) -> bool {
        self.generators.iter().any(|g| g.firing)
    }

    /// The generator of `key`, if armed or firing.
    pub fn gen_of(&self, key: GenKey) -> Option<&GenState> {
        self.generators.iter().find(|g| g.key == key)
    }

    /// The lease `lease`, if held.
    pub fn lease(&self, lease: Rev) -> Option<&LeaseInfo> {
        self.leases.iter().find(|l| l.lease == lease)
    }

    /// The lease a generator's key names, if held: an ad-hoc generator's own.
    pub fn lease_of(&self, key: GenKey) -> Option<&LeaseInfo> {
        match key {
            GenKey::Adhoc { lease } => self.lease(lease),
            GenKey::Meas { .. } => None,
        }
    }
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
    /// A loopback is there, but the drift is not measured yet or over a span still too short to
    /// judge.
    DriftSpanShort,
}

/// Who set the max level last, by a name a person knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaxLevelBy {
    /// A network client's name in the daemon's authorized list, or the program and its host
    /// (`CLI on <host>`, `app on <host>`). Kept with the level across restarts.
    pub name: String,
    /// The client that set it, for a client to tell its own change by; never shown. `None`
    /// for a change made before the daemon started: client ids do not outlive a connection.
    pub client: Option<ClientId>,
}

/// Why the max level in force is not in the rig settings file, and what a restart takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaxLevelNotStored {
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
