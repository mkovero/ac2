//! A daemon's one generator as tests set and read it: one lease, at most one generator
//! under it, keyed by that lease. Setting a field writes the wire shape a daemon with one
//! generator publishes, so a test reads as the state it means.

use crate::model::{
    GenKey, GenKind, GenState, Generator, GeneratorSettings, LeaseInfo, Played, Route, StimSpec,
};
use crate::units::{ClientId, Rev};

/// The one generator of a [`Generator`] state, set and read field by field.
pub trait OneGen {
    /// The armed or firing generator, if any.
    fn one(&self) -> Option<&GenState>;
    /// The lease, if held.
    fn holder(&self) -> Option<&LeaseInfo>;
    /// The generator is armed.
    fn armed(&self) -> bool {
        self.one().is_some_and(|g| g.armed)
    }
    /// The lease holder.
    fn owner(&self) -> Option<&ClientId> {
        self.holder().map(|l| &l.client)
    }
    /// The holder is on the rig's own host.
    fn owner_local(&self) -> bool {
        self.holder().is_some_and(|l| l.local)
    }
    /// The lease's id.
    fn lease_id(&self) -> Option<Rev> {
        self.holder().map(|l| l.lease)
    }
    /// What the generator plays, as the settings that armed it; a run's sweep is not told.
    fn settings(&self) -> Option<GeneratorSettings> {
        self.one()
            .and_then(|g| g.kind.spec())
            .map(StimSpec::settings)
    }
    /// The sine it plays as played.
    fn played(&self) -> Option<Played> {
        self.one().and_then(|g| g.played)
    }

    /// The lease held by `owner` (its id kept, else `Rev(0)`, which no daemon names), or
    /// none.
    fn set_owner(&mut self, owner: Option<ClientId>);
    /// The holder is local.
    fn set_owner_local(&mut self, local: bool);
    /// The lease's id; none drops the lease.
    fn set_lease(&mut self, lease: Option<Rev>);
    /// Armed; neither armed nor firing, the generator is gone.
    fn set_armed(&mut self, armed: bool);
    /// Firing; neither armed nor firing, the generator is gone.
    fn set_firing(&mut self, firing: bool);
    /// What it plays: a live generator's settings, every output at its level.
    fn set_settings(&mut self, settings: Option<GeneratorSettings>);
    /// It is measurement `meas`'s run, at `level` on `outputs`.
    fn set_run(&mut self, meas: crate::units::MeasId, level: crate::units::Dbfs, outputs: &[u16]);
    /// It is measurement `meas`'s continuous generator, not an ad-hoc one.
    fn set_meas(&mut self, meas: crate::units::MeasId);
    /// The sine as played.
    fn set_played(&mut self, played: Option<Played>);
}

fn lease_of(g: &Generator) -> Rev {
    g.leases.first().map_or(Rev(0), |l| l.lease)
}

fn one_mut(g: &mut Generator) -> &mut GenState {
    if g.generators.is_empty() {
        let lease = lease_of(g);
        g.generators.push(GenState {
            key: GenKey::Adhoc { lease },
            kind: GenKind::Live { spec: None },
            outputs: Vec::new(),
            played: None,
            armed: false,
            firing: false,
            detached: None,
        });
    }
    &mut g.generators[0]
}

fn rekey(g: &mut Generator) {
    let lease = lease_of(g);
    for s in &mut g.generators {
        if let GenKey::Adhoc { .. } = s.key {
            s.key = GenKey::Adhoc { lease };
        }
    }
}

fn prune(g: &mut Generator) {
    g.generators.retain(|s| s.armed || s.firing);
}

impl OneGen for Generator {
    #[track_caller]
    fn one(&self) -> Option<&GenState> {
        assert!(self.generators.len() <= 1, "{:?}", self.generators);
        self.generators.first()
    }
    fn holder(&self) -> Option<&LeaseInfo> {
        self.leases.first()
    }

    fn set_owner(&mut self, owner: Option<ClientId>) {
        match owner {
            Some(client) => {
                let lease = lease_of(self);
                let local = self.owner_local();
                self.leases = vec![LeaseInfo {
                    lease,
                    client,
                    local,
                }];
            }
            None => self.leases.clear(),
        }
        rekey(self);
    }
    fn set_owner_local(&mut self, local: bool) {
        if let Some(l) = self.leases.first_mut() {
            l.local = local;
        }
    }
    fn set_lease(&mut self, lease: Option<Rev>) {
        match (lease, self.leases.first_mut()) {
            (Some(id), Some(l)) => l.lease = id,
            (Some(id), None) => self.leases.push(LeaseInfo {
                lease: id,
                client: ClientId(String::new()),
                local: false,
            }),
            (None, _) => self.leases.clear(),
        }
        rekey(self);
    }
    fn set_armed(&mut self, armed: bool) {
        one_mut(self).armed = armed;
        prune(self);
    }
    fn set_firing(&mut self, firing: bool) {
        one_mut(self).firing = firing;
        prune(self);
    }
    fn set_settings(&mut self, settings: Option<GeneratorSettings>) {
        let s = one_mut(self);
        match settings {
            Some(m) => {
                s.kind = GenKind::Live {
                    spec: Some(StimSpec::of(&m)),
                };
                s.outputs = m.outputs.iter().copied().map(Route::unity).collect();
            }
            None => {
                s.kind = GenKind::Live { spec: None };
                s.outputs.clear();
            }
        }
    }
    fn set_run(&mut self, meas: crate::units::MeasId, level: crate::units::Dbfs, outputs: &[u16]) {
        let s = one_mut(self);
        s.key = GenKey::Meas { meas };
        s.kind = GenKind::Run { level };
        s.outputs = outputs.iter().copied().map(Route::unity).collect();
    }
    fn set_meas(&mut self, meas: crate::units::MeasId) {
        one_mut(self).key = GenKey::Meas { meas };
    }
    fn set_played(&mut self, played: Option<Played>) {
        one_mut(self).played = played;
    }
}
