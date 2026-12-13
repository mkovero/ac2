//! The daemon's one generator as it plays: one lease, one source on slot 0, keyed by the
//! lease (ad hoc) or by the measurement it was armed from. The wire's lists of leases and
//! generators are made from it ([`Gen::wire`]).

use ac2_proto::model::{
    CeilingNotStored, GenAction, GenAudit, GenKey, GenKind, GenState, Generator, GeneratorSettings,
    LeaseInfo, Played, Route, Signal, SpectrumBinLock, StimSpec,
};
use ac2_proto::units::{ClientId, Dbfs, Hz, Rev};

/// What the generator plays.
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
}

/// The generator as the control loop holds it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Gen {
    /// The lease's id: the state rev its acquisition made; `None` without a holder.
    pub(crate) lease: Option<Rev>,
    /// Lease holder.
    pub(crate) owner: Option<ClientId>,
    /// The holder is connected on the rig's own host.
    pub(crate) owner_local: bool,
    pub(crate) armed: bool,
    pub(crate) firing: bool,
    /// The generator armed or firing; kept after it stops, for the audit of the stop.
    pub(crate) key: Option<GenKey>,
    /// What it plays.
    pub(crate) plays: Option<Plays>,
    /// The sine it fires as played.
    pub(crate) played: Option<Played>,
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
    /// Disarmed with no holder, at `ceiling`.
    pub(crate) fn new(ceiling: Dbfs, ceiling_bound: Dbfs) -> Self {
        Self {
            lease: None,
            owner: None,
            owner_local: false,
            armed: false,
            firing: false,
            key: None,
            plays: None,
            played: None,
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

    /// Its key, while armed or firing.
    pub(crate) fn key(&self) -> Option<GenKey> {
        self.key.filter(|_| self.armed || self.firing)
    }

    /// What it plays as plain generator settings, for what reads a sine off it: a live
    /// generator's own, a dynamics programme's carrier at its loudest burst (never moved
    /// onto a bin), none for a sweep.
    pub(crate) fn settings(&self) -> Option<GeneratorSettings> {
        match self.plays.as_ref()? {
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

    /// The key an audit of `action` names: the generator acted on, none for a lease, the
    /// max level or a detection.
    /// A stop or an expiry is audited on the state after it, where nothing is armed or
    /// firing: its key is then none here, and the audit names the generator from the state
    /// before the change instead.
    pub(crate) fn audit_key(&self, action: GenAction) -> Option<GenKey> {
        match action {
            GenAction::Arm
            | GenAction::Fire
            | GenAction::Set
            | GenAction::Stop
            | GenAction::Expiry => self.key(),
            GenAction::Acquire
            | GenAction::Force
            | GenAction::Release
            | GenAction::CeilingLowered
            | GenAction::CeilingRaised
            | GenAction::LoopbackBurst => None,
        }
    }

    /// The wire entity; `rev` is the store's to stamp.
    pub(crate) fn wire(&self, rev: Rev) -> Generator {
        let leases = self
            .lease
            .zip(self.owner.clone())
            .map(|(lease, client)| LeaseInfo {
                lease,
                client,
                local: self.owner_local,
            })
            .into_iter()
            .collect();
        let generators = match (self.key(), &self.plays) {
            (Some(key), Some(plays)) => vec![GenState {
                key,
                kind: match plays {
                    // A measurement's spec is the one it stores: the state names the
                    // measurement only.
                    Plays::Live(spec) => GenKind::Live {
                        spec: matches!(key, GenKey::Adhoc { .. }).then(|| spec.clone()),
                    },
                    Plays::Run { level, .. } => GenKind::Run { level: *level },
                },
                outputs: plays.routes(),
                played: self.played,
                armed: self.armed,
                firing: self.firing,
            }],
            _ => Vec::new(),
        };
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
