//! The daemon's one generator as it plays: one lease, one source on slot 0. The wire's
//! lists of leases and generators are made from it ([`Gen::wire`]).

use ac2_proto::model::{
    CeilingNotStored, GenAction, GenAudit, GenKey, GenKind, GenState, Generator, GeneratorSettings,
    LeaseInfo, Played, Route, Signal, SpectrumBinLock, StimSpec,
};
use ac2_proto::units::{ClientId, Dbfs, Rev};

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
    /// Current settings, if ever set.
    pub(crate) settings: Option<GeneratorSettings>,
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
            settings: None,
            played: None,
            bin_lock: Vec::new(),
            detecting: false,
            limited: 0,
            ceiling,
            ceiling_not_stored: None,
            ceiling_bound,
            last_action: None,
        }
    }

    /// Its key: every arm comes with settings under a lease, so the one generator is that
    /// lease's own.
    pub(crate) fn key(&self) -> Option<GenKey> {
        self.lease.map(|lease| GenKey::Adhoc { lease })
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
            | GenAction::Expiry => self.key().filter(|_| self.armed || self.firing),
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
        let state = |key, s: &GeneratorSettings| {
            GenState {
                key,
                // A sweep is a run's: its level is all a stimulus spec would say of it.
                kind: if matches!(s.signal, Signal::Ess { .. }) {
                    GenKind::Run { level: s.level }
                } else {
                    GenKind::Live {
                        spec: StimSpec::of(s),
                    }
                },
                outputs: s.outputs.iter().copied().map(Route::unity).collect(),
                played: self.played,
                armed: self.armed,
                firing: self.firing,
            }
        };
        let generators = match (self.key(), &self.settings) {
            (Some(key), Some(s)) if self.armed || self.firing => vec![state(key, s)],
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
            last_action: self.last_action.clone(),
            bin_lock: self.bin_lock.clone(),
        }
    }
}
