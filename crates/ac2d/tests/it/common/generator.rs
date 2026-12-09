//! The generator driven as a test does: armed and fired in one step, or set to play
//! whatever it did before.

use ac2_proto::model::{ArmWhat, GenKey, GenState, Generator, GeneratorSettings, Played, StimSpec};
use ac2_proto::units::{ClientId, LeaseToken, MeasId, Rev};
use ac2_proto::{Command, ProtoError, ReplyBody};
use ac2_proto::{GenArmArgs, GenSettingsArgs};

use super::Client;

/// `gen.arm` of `settings` ad hoc under `lease_token`.
pub fn arm_cmd(lease_token: LeaseToken, settings: GeneratorSettings) -> Command {
    Command::GenArm(GenArmArgs {
        lease_token,
        what: ArmWhat::Adhoc {
            spec: StimSpec::of(&settings),
        },
    })
}

/// `gen.arm` of measurement `meas`'s generator under `lease_token`.
pub fn arm_meas_cmd(lease_token: LeaseToken, meas: MeasId) -> Command {
    Command::GenArm(GenArmArgs {
        lease_token,
        what: ArmWhat::Meas { meas },
    })
}

/// `gen.fire` of lease `lease`'s ad-hoc generator under `lease_token`.
pub fn fire_cmd(lease_token: LeaseToken, lease: Rev) -> Command {
    Command::GenFire {
        lease_token,
        r#gen: GenKey::Adhoc { lease },
    }
}

/// `gen.settings` of lease `lease`'s ad-hoc generator under `lease_token`.
pub fn settings_cmd(lease_token: LeaseToken, lease: Rev, settings: GeneratorSettings) -> Command {
    Command::GenSettings(GenSettingsArgs {
        lease_token,
        r#gen: lease,
        spec: StimSpec::of(&settings),
    })
}

impl Client {
    /// A stimulus lease of this client, its id kept for [`Client::lease_of`].
    #[track_caller]
    pub fn acquire(&mut self) -> LeaseToken {
        let l = self.lease(Command::GenAcquire);
        self.leases.push((l.lease_token, l.lease));
        l.lease_token
    }

    /// The id of the lease of `token`: one [`Client::acquire`] took, else the only lease
    /// the daemon holds.
    #[track_caller]
    pub fn lease_of(&mut self, token: LeaseToken) -> Rev {
        match self.leases.iter().find(|(t, _)| *t == token) {
            Some((_, id)) => *id,
            None => self.lease_now(),
        }
    }

    /// `gen.arm` under `lease_token`, which must succeed: armed with `settings`, silent.
    #[track_caller]
    pub fn arm(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        self.generator(arm_cmd(lease_token, settings))
    }

    /// `gen.arm` of measurement `meas`'s generator under `lease_token`, which must succeed.
    #[track_caller]
    pub fn arm_meas(&mut self, lease_token: LeaseToken, meas: MeasId) -> Generator {
        self.generator(arm_meas_cmd(lease_token, meas))
    }

    /// `gen.fire` of the lease's ad-hoc generator under `lease_token`.
    pub fn fire(&mut self, lease_token: LeaseToken) -> Result<ReplyBody, ProtoError> {
        let lease = self.lease_of(lease_token);
        self.call(fire_cmd(lease_token, lease))
    }

    /// [`Client::fire`], which must succeed.
    #[track_caller]
    pub fn fire_ok(&mut self, lease_token: LeaseToken) -> Generator {
        let lease = self.lease_of(lease_token);
        self.generator(fire_cmd(lease_token, lease))
    }

    /// `gen.settings` of the lease's ad-hoc generator under `lease_token`.
    pub fn set(
        &mut self,
        lease_token: LeaseToken,
        settings: GeneratorSettings,
    ) -> Result<ReplyBody, ProtoError> {
        let lease = self.lease_of(lease_token);
        self.call(settings_cmd(lease_token, lease, settings))
    }

    /// [`Client::set`], which must succeed.
    #[track_caller]
    pub fn set_ok(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        let lease = self.lease_of(lease_token);
        self.generator(settings_cmd(lease_token, lease, settings))
    }

    /// The id of the only lease held now.
    #[track_caller]
    pub fn lease_now(&mut self) -> Rev {
        self.state().generator.lease_id().expect("a lease is held")
    }

    /// `gen.arm` then `gen.fire` under `lease_token`, both of which must succeed: `settings`
    /// playing.
    #[track_caller]
    pub fn arm_fire(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        self.arm(lease_token, settings);
        self.fire_ok(lease_token)
    }

    /// `settings` playing under `lease_token`: `gen.settings` on a generator that plays, so
    /// the source changes without a fade out and in, else [`Client::arm_fire`].
    #[track_caller]
    pub fn sound(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        if self.state().generator.firing() {
            self.set_ok(lease_token, settings)
        } else {
            self.arm_fire(lease_token, settings)
        }
    }

    /// `gen.arm` then `gen.fire` under `lease_token`, the first refusal returned.
    pub fn try_arm_fire(
        &mut self,
        lease_token: LeaseToken,
        settings: GeneratorSettings,
    ) -> Result<ReplyBody, ProtoError> {
        self.call(arm_cmd(lease_token, settings))?;
        self.fire(lease_token)
    }
}

/// `settings` playing under `lease`, or the first refusal: `gen.settings` on a playing
/// generator, so the source changes without a fade out and in, else `gen.arm` then
/// `gen.fire`.
pub async fn play(
    lease: &ac2_client::StimulusLease,
    settings: GeneratorSettings,
) -> Result<Generator, ac2_client::ClientError> {
    match lease.settings(settings.clone()).await {
        Ok(g) if g.firing() => Ok(g),
        Ok(_) => lease.fire().await,
        Err(ac2_client::ClientError::Daemon(e))
            if e.detail == Some(ac2_proto::ErrorDetail::NotArmed) =>
        {
            lease.arm(settings).await?;
            lease.fire().await
        }
        Err(e) => Err(e),
    }
}

/// The daemon's one generator read off the state: until generators per measurement, at most
/// one lease holds it and at most one generator is armed or firing.
pub trait OneGen {
    /// The armed or firing generator, if any.
    fn one(&self) -> Option<&GenState>;
    /// It is armed.
    fn armed(&self) -> bool {
        self.one().is_some_and(|g| g.armed)
    }
    /// The lease's holder.
    fn owner(&self) -> Option<ClientId>;
    /// The holder is local.
    fn owner_local(&self) -> bool;
    /// The lease's id.
    fn lease_id(&self) -> Option<Rev>;
    /// What a live generator plays, as the settings that armed it.
    fn settings(&self) -> Option<GeneratorSettings> {
        self.one()
            .and_then(|g| g.kind.spec())
            .map(ac2_proto::model::StimSpec::settings)
    }
    /// The sine it fires as played.
    fn played(&self) -> Option<Played> {
        self.one().and_then(|g| g.played)
    }
}

impl OneGen for Generator {
    #[track_caller]
    fn one(&self) -> Option<&GenState> {
        assert!(self.generators.len() <= 1, "{:?}", self.generators);
        self.generators.first()
    }
    #[track_caller]
    fn owner(&self) -> Option<ClientId> {
        assert!(self.leases.len() <= 1, "{:?}", self.leases);
        self.leases.first().map(|l| l.client.clone())
    }
    fn owner_local(&self) -> bool {
        self.leases.first().is_some_and(|l| l.local)
    }
    fn lease_id(&self) -> Option<Rev> {
        self.leases.first().map(|l| l.lease)
    }
}
