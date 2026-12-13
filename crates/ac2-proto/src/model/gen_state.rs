//! What each generator plays and where: the stimulus spec, its routes with their trims, a
//! generator's key and its state.

use serde::{Deserialize, Serialize};

use super::generator::{BandLimit, GeneratorSettings, Played, Signal};
use crate::units::{ClientId, Db, Dbfs, Hz, MeasId, Rev, Samples, WallNs};

/// One output a generator plays on, and how far below the generator's level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// Output channel (zero-based).
    pub output: u16,
    /// Gain on this output relative to the generator's level, never above 0 dB: the level
    /// is the loudest any output gets, so admitting the level admits every route.
    pub trim: Db,
}

impl Route {
    /// `output` at the generator's level.
    pub fn unity(output: u16) -> Self {
        Self {
            output,
            trim: Db(0.0),
        }
    }
}

/// Colour of a noise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoiseColour {
    /// White.
    White,
    /// Pink.
    Pink,
    /// Periodic pink.
    PeriodicPink {
        /// Period (power of two).
        period: Samples,
    },
}

/// A live generator's signal, with its level: only noise has a band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StimSignal {
    /// Noise.
    Noise {
        /// Colour.
        colour: NoiseColour,
        /// Band limits.
        band: Option<BandLimit>,
        /// RMS level.
        level: Dbfs,
    },
    /// Sine.
    Sine {
        /// Frequency as typed.
        freq: Hz,
        /// Played on the nearest bin of the running spectra's shared FFT
        /// ([`GenState::played`]); `false`: played as typed.
        on_bin: bool,
        /// RMS level.
        level: Dbfs,
    },
}

impl StimSignal {
    /// RMS level.
    pub fn level(&self) -> Dbfs {
        match *self {
            Self::Noise { level, .. } | Self::Sine { level, .. } => level,
        }
    }

    /// A noise, which a band limit shapes (a sine has no band).
    pub fn noise(&self) -> bool {
        matches!(self, Self::Noise { .. })
    }
}

/// What a live generator plays and where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StimSpec {
    /// Signal and level.
    pub signal: StimSignal,
    /// Outputs with their trims.
    pub routes: Vec<Route>,
}

impl StimSpec {
    /// The output channels it plays on, in route order.
    pub fn outputs(&self) -> Vec<u16> {
        self.routes.iter().map(|r| r.output).collect()
    }

    /// `s` as a spec, every output at the level.
    pub fn of(s: &GeneratorSettings) -> Self {
        let noise = |colour| StimSignal::Noise {
            colour,
            band: s.band,
            level: s.level,
        };
        let signal = match s.signal {
            Signal::White => noise(NoiseColour::White),
            Signal::Pink => noise(NoiseColour::Pink),
            Signal::PeriodicPink { period } => noise(NoiseColour::PeriodicPink { period }),
            Signal::Sine { freq, on_bin } => StimSignal::Sine {
                freq,
                on_bin,
                level: s.level,
            },
        };
        Self {
            signal,
            routes: s.outputs.iter().copied().map(Route::unity).collect(),
        }
    }

    /// The generator settings that play it: every route's output, its trim left out.
    pub fn settings(&self) -> GeneratorSettings {
        let (signal, band) = match self.signal {
            StimSignal::Noise { colour, band, .. } => (
                match colour {
                    NoiseColour::White => Signal::White,
                    NoiseColour::Pink => Signal::Pink,
                    NoiseColour::PeriodicPink { period } => Signal::PeriodicPink { period },
                },
                band,
            ),
            StimSignal::Sine { freq, on_bin, .. } => (Signal::Sine { freq, on_bin }, None),
        };
        GeneratorSettings {
            signal,
            level: self.signal.level(),
            band,
            outputs: self.routes.iter().map(|r| r.output).collect(),
        }
    }
}

impl From<GeneratorSettings> for StimSpec {
    fn from(s: GeneratorSettings) -> Self {
        Self::of(&s)
    }
}

/// Which generator: a measurement's, or a client's own (ad hoc).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GenKey {
    /// The generator of a measurement: its live stimulus, or its sweep or dynamics run.
    Meas {
        /// The measurement.
        meas: MeasId,
    },
    /// A client's own generator, named by its lease id ([`LeaseInfo::lease`]), never by
    /// its token.
    Adhoc {
        /// The lease.
        lease: Rev,
    },
}

/// What `gen.arm` arms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArmWhat {
    /// The measurement's generator ([`GenKey::Meas`]): a live measurement's stored stimulus,
    /// or a sweep or dynamics measurement's run, on the outputs its settings list.
    Meas {
        /// The measurement.
        meas: MeasId,
    },
    /// The caller's own generator ([`GenKey::Adhoc`], keyed by its lease) playing `spec`.
    Adhoc {
        /// What it plays and where.
        spec: StimSpec,
    },
}

/// What a generator plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GenKind {
    /// A steady signal.
    Live {
        /// The spec it plays: `Some` for an ad-hoc generator; a measurement's is in the
        /// measurement.
        spec: Option<StimSpec>,
    },
    /// A sweep or dynamics run.
    Run {
        /// Its level (a dynamics programme's highest burst).
        level: Dbfs,
    },
}

impl GenKind {
    /// The spec a live generator states.
    pub fn spec(&self) -> Option<&StimSpec> {
        match self {
            Self::Live { spec } => spec.as_ref(),
            Self::Run { .. } => None,
        }
    }
}

/// One armed or firing generator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenState {
    /// Which.
    pub key: GenKey,
    /// What it plays.
    pub kind: GenKind,
    /// The outputs it owns, with their trims.
    pub outputs: Vec<Route>,
    /// The sine it fires as played: the typed frequency, or the bin the lock put it on.
    /// `None` unless it fires a sine.
    pub played: Option<Played>,
    /// Armed: its outputs are reserved and a fire plays it.
    pub armed: bool,
    /// Emitting.
    pub firing: bool,
    /// Firing detached from any client (`gen.fire` with `detach`): it plays until stopped
    /// or until the time it states, whatever becomes of the client that fired it.
    pub detached: Option<Detached>,
}

/// How a detached generator plays on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detached {
    /// When the daemon stops it, on its own clock; `None`: only a stop ends it.
    pub until: Option<WallNs>,
}

/// How long a detached fire plays (`gen.fire`'s `detach`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Detach {
    /// Until `gen.stop` (of it, or of everything), or until the daemon stops it otherwise.
    UntilStopped,
    /// For `ms` milliseconds from the fire, then the daemon stops it as `gen.stop` would.
    For {
        /// Milliseconds, above zero.
        ms: u64,
    },
}

/// A client connection holding a stimulus lease: liveness only, never ownership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseInfo {
    /// The lease's id: the generator `rev` its acquisition made.
    pub lease: Rev,
    /// The client holding it.
    pub client: ClientId,
    /// Connected on the rig's own host (the local pair), as the daemon saw its connection:
    /// an id never says it.
    pub local: bool,
}

/// Which generators `gen.stop` stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GenWhich {
    /// Every generator, and a loopback detection's burst.
    All,
    /// These generators.
    Gens {
        /// Which.
        gens: Vec<GenKey>,
    },
}
