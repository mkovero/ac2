//! The generator driven as a test does: armed and fired in one step, or set to play
//! whatever it did before.

use ac2_proto::model::{Generator, GeneratorSettings};
use ac2_proto::units::LeaseToken;
use ac2_proto::{Command, ProtoError, ReplyBody};
use ac2_proto::{GenArmArgs, GenSettingsArgs};

use super::Client;

impl Client {
    /// `gen.arm` under `lease_token`, which must succeed: armed with `settings`, silent.
    #[track_caller]
    pub fn arm(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        self.generator(Command::GenArm(GenArmArgs {
            lease_token,
            settings,
        }))
    }

    /// `gen.arm` then `gen.fire` under `lease_token`, both of which must succeed: `settings`
    /// playing.
    #[track_caller]
    pub fn arm_fire(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        self.arm(lease_token, settings);
        self.generator(Command::GenFire { lease_token })
    }

    /// `settings` playing under `lease_token`: `gen.settings` on a generator that plays, so
    /// the source changes without a fade out and in, else [`Client::arm_fire`].
    #[track_caller]
    pub fn sound(&mut self, lease_token: LeaseToken, settings: GeneratorSettings) -> Generator {
        if self.state().generator.firing {
            self.generator(Command::GenSettings(GenSettingsArgs {
                lease_token,
                settings,
            }))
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
        self.call(Command::GenArm(GenArmArgs {
            lease_token,
            settings,
        }))?;
        self.call(Command::GenFire { lease_token })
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
        Ok(g) if g.firing => Ok(g),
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
