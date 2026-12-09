//! The daemon's generators as they play: one per measurement that plays and one per client
//! that plays a spec of its own (ad hoc), each on outputs no other one owns. The wire's
//! list of generators is made from them ([`Gen::wire`]); the leases are the connections'
//! ([`super::Lease`]).

use ac2_proto::model::{
    CeilingNotStored, GenAudit, GenKey, GenKind, GenState, Generator, GeneratorSettings, LeaseInfo,
    Played, Route, Signal, SpectrumBinLock, StimSpec,
};
use ac2_proto::units::{Dbfs, Hz, Rev};

/// What a generator plays.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Plays {
    /// A steady signal: an ad-hoc spec, or a live measurement's stored stimulus.
    Live(StimSpec),
    /// A sweep or dynamics measurement's run, which plays the settings its measurement
    /// holds when it fires.
    Run {
        /// The run's level (a dynamics programme's loudest burst).
        level: Dbfs,
        /// Its outputs.
        outputs: Vec<u16>,
        /// A dynamics programme's carrier, which spectra read as the sine playing.
        carrier: Option<Hz>,
    },
}

impl Plays {
    /// The outputs it plays on, with their trims.
    pub(crate) fn routes(&self) -> Vec<Route> {
        match self {
            Self::Live(spec) => spec.routes.clone(),
            Self::Run { outputs, .. } => Self::run_routes(outputs),
        }
    }

    /// Its level: a live spec's, or a run's loudest.
    pub(crate) fn level(&self) -> Dbfs {
        match self {
            Self::Live(spec) => spec.signal.level(),
            Self::Run { level, .. } => *level,
        }
    }

    /// A run's outputs as routes: a run plays every output at its level.
    pub(crate) fn run_routes(outputs: &[u16]) -> Vec<Route> {
        outputs.iter().copied().map(Route::unity).collect()
    }

    /// Whether it plays `output`.
    pub(crate) fn claims(&self, output: u16) -> bool {
        match self {
            Self::Live(spec) => spec.routes.iter().any(|r| r.output == output),
            Self::Run { outputs, .. } => outputs.contains(&output),
        }
    }
}

/// One generator, armed: its outputs are reserved for it until it is stopped or disarmed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Voice {
    pub(crate) key: GenKey,
    /// What it plays.
    pub(crate) plays: Plays,
    /// Emitting.
    pub(crate) firing: bool,
    /// The sine it fires as played.
    pub(crate) played: Option<Played>,
}

impl Voice {
    /// Armed, silent.
    pub(crate) fn armed(key: GenKey, plays: Plays) -> Self {
        Self {
            key,
            plays,
            firing: false,
            played: None,
        }
    }

    /// What it plays as plain generator settings, for what reads a sine off it: a live
    /// generator's own, a dynamics programme's carrier at its loudest burst (never moved
    /// onto a bin), none for a sweep.
    pub(crate) fn settings(&self) -> Option<GeneratorSettings> {
        match &self.plays {
            Plays::Live(spec) => Some(spec.settings()),
            Plays::Run {
                level,
                outputs,
                carrier,
            } => carrier.map(|freq| GeneratorSettings {
                signal: Signal::Sine {
                    freq,
                    on_bin: false,
                },
                level: *level,
                band: None,
                outputs: outputs.clone(),
            }),
        }
    }

    /// Whether it fires a sine (a live one, or a dynamics programme's carrier).
    pub(crate) fn fires_sine(&self) -> bool {
        self.firing
            && self
                .settings()
                .is_some_and(|s| matches!(s.signal, Signal::Sine { .. }))
    }

    fn wire(&self) -> GenState {
        GenState {
            key: self.key,
            kind: match &self.plays {
                // A measurement's spec is the one it stores: the state names the measurement
                // only.
                Plays::Live(spec) => GenKind::Live {
                    spec: matches!(self.key, GenKey::Adhoc { .. }).then(|| spec.clone()),
                },
                Plays::Run { level, .. } => GenKind::Run { level: *level },
            },
            outputs: self.plays.routes(),
            played: self.played,
            armed: true,
            firing: self.firing,
        }
    }
}

/// The generators as the control loop holds them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Gen {
    /// Every generator armed or firing, in the order they were armed.
    pub(crate) voices: Vec<Voice>,
    /// The lock of the one sine whose tone the spectra read ([`Gen::tone_sine`]).
    pub(crate) bin_lock: Vec<SpectrumBinLock>,
    /// A loopback detection's burst plays.
    pub(crate) detecting: bool,
    /// Samples the open stream's output path limited.
    pub(crate) limited: u64,
    pub(crate) ceiling: Dbfs,
    pub(crate) ceiling_not_stored: Option<CeilingNotStored>,
    pub(crate) ceiling_bound: Dbfs,
    pub(crate) last_action: Option<GenAudit>,
}

impl Gen {
    /// Nothing armed, at `ceiling`.
    pub(crate) fn new(ceiling: Dbfs, ceiling_bound: Dbfs) -> Self {
        Self {
            voices: Vec::new(),
            bin_lock: Vec::new(),
            detecting: false,
            limited: 0,
            ceiling,
            ceiling_not_stored: None,
            ceiling_bound,
            last_action: None,
        }
    }

    /// Generator `key`, if armed.
    pub(crate) fn voice(&self, key: GenKey) -> Option<&Voice> {
        self.voices.iter().find(|v| v.key == key)
    }

    /// Generator `key`, if armed.
    pub(crate) fn voice_mut(&mut self, key: GenKey) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.key == key)
    }

    /// Generator `key` disarmed; whether it was armed.
    pub(crate) fn remove(&mut self, key: GenKey) -> bool {
        let n = self.voices.len();
        self.voices.retain(|v| v.key != key);
        self.voices.len() != n
    }

    /// Anything armed or firing.
    pub(crate) fn any_armed(&self) -> bool {
        !self.voices.is_empty()
    }

    /// Anything firing.
    pub(crate) fn any_firing(&self) -> bool {
        self.voices.iter().any(|v| v.firing)
    }

    /// The generator other than `except` that owns `output`.
    pub(crate) fn owner_of(&self, output: u16, except: GenKey) -> Option<GenKey> {
        self.voices
            .iter()
            .find(|v| v.key != except && v.plays.claims(output))
            .map(|v| v.key)
    }

    /// The sine the spectra read as the nominal tone: only when exactly one generator fires
    /// a sine, since with two a spectrum cannot tell which one its input hears.
    pub(crate) fn tone_sine(&self) -> Option<&Voice> {
        let mut sines = self.voices.iter().filter(|v| v.fires_sine());
        let one = sines.next()?;
        sines.next().is_none().then_some(one)
    }

    /// The wire entity with `leases`; `rev` is the store's to stamp.
    pub(crate) fn wire(&self, rev: Rev, leases: Vec<LeaseInfo>) -> Generator {
        Generator {
            rev,
            leases,
            generators: self.voices.iter().map(Voice::wire).collect(),
            detecting: self.detecting,
            limited: self.limited,
            ceiling: self.ceiling,
            ceiling_not_stored: self.ceiling_not_stored.clone(),
            ceiling_bound: self.ceiling_bound,
            last_action: self.last_action.clone(),
            bin_lock: self.bin_lock.clone(),
        }
    }
}
