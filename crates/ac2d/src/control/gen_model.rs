//! The daemon's generators as they play: the clients' leases (liveness only) and one
//! generator per measurement or ad-hoc spec, each on its own slot of the output path. The
//! wire's lists of leases and generators are made from it ([`Gen::wire`]).

use std::time::Instant;

use ac2_audio::Slot;
use ac2_proto::model::{
    CeilingNotStored, Detached, GenAudit, GenKey, GenKind, GenState, Generator, GeneratorSettings,
    LeaseInfo, Played, Route, Signal, SpectrumBinLock, StimSpec,
};
use ac2_proto::units::{ClientInstance, Dbfs, Hz, LeaseToken, Rev, WallNs};

use crate::route::Peer;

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

    /// What it plays as plain generator settings, for what reads a sine off it: a live
    /// generator's own, a dynamics programme's carrier at its loudest burst (never moved
    /// onto a bin), none for a sweep.
    pub(crate) fn settings(&self) -> Option<GeneratorSettings> {
        match self {
            Self::Live(spec) => Some(spec.settings()),
            Self::Run {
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
}

/// A client connection's stimulus lease: it says the client is alive, nothing more. The
/// slots a lease fired last sound only while it is refreshed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeaseRow {
    pub(crate) token: LeaseToken,
    pub(crate) peer: Peer,
    /// The client process that acquired it: only it replaces this lease.
    pub(crate) instance: ClientInstance,
    pub(crate) deadline: Instant,
    /// The state rev its acquisition made; `None` until that commit.
    pub(crate) id: Option<Rev>,
}

/// One generator, armed (and maybe firing) on its own slot.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Voice {
    pub(crate) key: GenKey,
    pub(crate) plays: Plays,
    pub(crate) armed: bool,
    pub(crate) firing: bool,
    /// The sine it fires as played.
    pub(crate) played: Option<Played>,
    /// The output path's slot it plays on.
    pub(crate) slot: Slot,
    /// The lease whose gate the slot is under: the one that fired it last; `None` when
    /// detached or not firing.
    pub(crate) fired_by: Option<Rev>,
    /// Fired detached: no client's lease gates it.
    pub(crate) detached: Option<DetachedVoice>,
}

/// A generator firing detached from any client. Its slot stays under a gate all the same,
/// one the control loop itself moves while it runs, so a stuck control thread still
/// cannot keep it sounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DetachedVoice {
    /// When the daemon stops it (`gen.fire`'s `detach` time), on the monotonic clock and
    /// as the wall-clock time the state states; `None`: only a stop ends it.
    pub(crate) ends: Option<(Instant, WallNs)>,
}

impl Voice {
    /// What it plays as plain generator settings ([`Plays::settings`]).
    pub(crate) fn settings(&self) -> Option<GeneratorSettings> {
        self.plays.settings()
    }

    /// Whether it is a sweep or dynamics run's generator.
    pub(crate) fn is_run(&self) -> bool {
        matches!(self.plays, Plays::Run { .. })
    }
}

/// The generators as the control loop holds them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Gen {
    /// One per client connection that acquired one.
    pub(crate) leases: Vec<LeaseRow>,
    /// Every generator armed or firing; a stopped one leaves the list.
    pub(crate) voices: Vec<Voice>,
    pub(crate) bin_lock: Vec<SpectrumBinLock>,
    /// A loopback detection's burst plays.
    pub(crate) detecting: bool,
    /// Samples the open stream's output path limited.
    pub(crate) limited: u64,
    pub(crate) ceiling: Dbfs,
    pub(crate) ceiling_not_stored: Option<CeilingNotStored>,
    pub(crate) ceiling_bound: Dbfs,
    pub(crate) ceiling_bound_at_start: Dbfs,
    pub(crate) last_action: Option<GenAudit>,
}

impl Gen {
    /// Nothing armed, no lease, at `ceiling`.
    pub(crate) fn new(ceiling: Dbfs, ceiling_bound: Dbfs) -> Self {
        Self {
            leases: Vec::new(),
            voices: Vec::new(),
            bin_lock: Vec::new(),
            detecting: false,
            limited: 0,
            ceiling,
            ceiling_not_stored: None,
            ceiling_bound,
            ceiling_bound_at_start: ceiling_bound,
            last_action: None,
        }
    }

    /// The generator of `key`, armed or firing.
    pub(crate) fn voice(&self, key: GenKey) -> Option<&Voice> {
        self.voices.iter().find(|v| v.key == key)
    }

    /// The generator of `key`, to change.
    pub(crate) fn voice_mut(&mut self, key: GenKey) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.key == key)
    }

    /// The lease of `token` held by `peer`, still alive at `now`.
    pub(crate) fn lease_of(
        &self,
        peer: &Peer,
        token: LeaseToken,
        now: Instant,
    ) -> Option<&LeaseRow> {
        self.leases
            .iter()
            .find(|l| l.token == token && l.peer == *peer && l.deadline > now)
    }

    /// Whether any generator is armed or firing.
    pub(crate) fn any_armed(&self) -> bool {
        self.voices.iter().any(|v| v.armed || v.firing)
    }

    /// Whether any generator is firing.
    pub(crate) fn any_firing(&self) -> bool {
        self.voices.iter().any(|v| v.firing)
    }

    /// The wire entity; `rev` is the store's to stamp.
    pub(crate) fn wire(&self, rev: Rev) -> Generator {
        let leases = self
            .leases
            .iter()
            .filter_map(|l| {
                Some(LeaseInfo {
                    lease: l.id?,
                    client: l.peer.id().clone(),
                    local: l.peer.is_local(),
                })
            })
            .collect();
        let generators = self
            .voices
            .iter()
            .map(|v| GenState {
                key: v.key,
                kind: match &v.plays {
                    // A measurement's spec is the one it stores: the state names the
                    // measurement only.
                    Plays::Live(spec) => GenKind::Live {
                        spec: matches!(v.key, GenKey::Adhoc { .. }).then(|| spec.clone()),
                    },
                    Plays::Run { level, .. } => GenKind::Run { level: *level },
                },
                outputs: v.plays.routes(),
                played: v.played,
                armed: v.armed,
                firing: v.firing,
                detached: v.detached.map(|d| Detached {
                    until: d.ends.map(|(_, wall)| wall),
                }),
            })
            .collect();
        Generator {
            rev,
            leases,
            generators,
            detecting: self.detecting,
            limited: self.limited,
            ceiling: self.ceiling,
            ceiling_not_stored: self.ceiling_not_stored.clone(),
            ceiling_bound: self.ceiling_bound,
            ceiling_bound_at_start: self.ceiling_bound_at_start,
            last_action: self.last_action.clone(),
            bin_lock: self.bin_lock.clone(),
        }
    }
}
