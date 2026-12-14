//! Stimulus lease (Q6): acquire, refresh in the background while held, release on drop.
//!
//! The daemon fades out and disarms 1.5 s after the last refresh, so a client that dies or
//! loses the network can never leave a stimulus running. This helper refreshes every
//! 0.5 s with a short per-try deadline, so one lost message is resent well inside the
//! expiry window.

use ac2_proto::{GenArmArgs, GenSettingsArgs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ac2_proto::model::{ArmWhat, Detach, GenKey, GenWhich, Generator, Lease, StimSpec};
use ac2_proto::units::{LeaseToken, MeasId, Rev};
use ac2_proto::{Command, ErrorCode, ReplyBody};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::client::{Client, Retry};
use crate::error::ClientError;
use crate::expect_body;

/// Refresh period.
pub const REFRESH_EVERY: Duration = Duration::from_millis(500);

/// Per-try deadline of a refresh: two tries fit in one refresh period.
const REFRESH_RETRY: Retry = Retry {
    timeout: Duration::from_millis(250),
    retries: 1,
};

/// What happens to the output when the lease is dropped without [`StimulusLease::end`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDrop {
    /// `gen.release` (stops, disarms, releases).
    Release,
    /// `gen.stop` then `gen.release`: the foreground-CLI rule that output never outlives the
    /// command, even if the token was just invalidated daemon-side.
    StopAndRelease,
}

/// Why the lease is no longer held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseLost {
    /// The daemon refused a refresh (expired or taken over with force).
    Refused {
        /// Error code.
        code: ErrorCode,
        /// Message.
        msg: String,
    },
}

/// A held stimulus lease.
#[derive(Debug)]
pub struct StimulusLease {
    client: Client,
    token: LeaseToken,
    id: Rev,
    expires_in: Duration,
    on_drop: OnDrop,
    lost: watch::Receiver<Option<LeaseLost>>,
    ended: Arc<AtomicBool>,
    refresher: JoinHandle<()>,
    /// The generator this lease last armed or fired under its gate: a measurement's is
    /// keyed by the measurement, not the lease, so the stop at the end must name it to stop
    /// it.
    armed: Mutex<Option<GenKey>>,
}

impl Client {
    /// `gen.acquire`, then refresh in the background until the lease is ended or dropped.
    pub async fn acquire_lease(&self, on_drop: OnDrop) -> Result<StimulusLease, ClientError> {
        let op = "gen.acquire";
        let r = self
            .call(Command::GenAcquire {
                instance: self.instance(),
            })
            .await?;
        let lease: Lease = expect_body!(op, r, ReplyBody::Lease(l) => l)?;
        let (lost_tx, lost_rx) = watch::channel(None);
        let ended = Arc::new(AtomicBool::new(false));
        let refresher = tokio::spawn(refresh_loop(
            self.clone(),
            lease.lease_token,
            lost_tx,
            ended.clone(),
        ));
        Ok(StimulusLease {
            client: self.clone(),
            token: lease.lease_token,
            id: lease.lease,
            expires_in: Duration::from_millis(u64::from(lease.expires_in_ms)),
            on_drop,
            lost: lost_rx,
            ended,
            refresher,
            armed: Mutex::new(None),
        })
    }
}

async fn refresh_loop(
    client: Client,
    token: LeaseToken,
    lost: watch::Sender<Option<LeaseLost>>,
    ended: Arc<AtomicBool>,
) {
    let mut tick = tokio::time::interval(REFRESH_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    loop {
        tick.tick().await;
        if ended.load(Ordering::Acquire) {
            return;
        }
        match client
            .call_with(Command::GenRefresh { lease_token: token }, REFRESH_RETRY)
            .await
        {
            Ok(_) => {}
            Err(ClientError::Daemon(e)) => {
                lost.send_replace(Some(LeaseLost::Refused {
                    code: e.code,
                    msg: e.msg,
                }));
                return;
            }
            // Timeouts: the next period tries again; the daemon's expiry is the backstop.
            Err(ClientError::Closed) => return,
            Err(_) => {}
        }
    }
}

impl StimulusLease {
    /// The token.
    pub fn token(&self) -> LeaseToken {
        self.token
    }

    /// Expiry the daemon granted.
    pub fn expires_in(&self) -> Duration {
        self.expires_in
    }

    /// Why the lease was lost, if it was.
    pub fn lost(&self) -> Option<LeaseLost> {
        self.lost.borrow().clone()
    }

    /// Resolves when the lease is lost.
    pub async fn wait_lost(&mut self) -> LeaseLost {
        loop {
            if let Some(l) = self.lost.borrow_and_update().clone() {
                return l;
            }
            if self.lost.changed().await.is_err() {
                // The refresher ended without a loss: only after `end`. Never resolve.
                std::future::pending::<()>().await;
            }
        }
    }

    /// The lease's id: the generator `rev` its acquisition made, which every published
    /// state of this lease carries in `generator.leases`, and which names its own
    /// generator (`GenKey::Adhoc`).
    pub fn id(&self) -> Rev {
        self.id
    }

    async fn generator_call(
        &self,
        op: &'static str,
        cmd: Command,
    ) -> Result<Generator, ClientError> {
        let r = self.client.call(cmd).await?;
        expect_body!(op, r, ReplyBody::Generator(g) => g)
    }

    /// `gen.arm` of this lease's own (ad-hoc) generator playing `spec`, silent (also
    /// refreshes the lease).
    pub async fn arm(&self, spec: impl Into<StimSpec>) -> Result<Generator, ClientError> {
        self.arm_what(ArmWhat::Adhoc { spec: spec.into() }).await
    }

    /// `gen.arm` of measurement `meas`'s generator: its stored stimulus, or its run.
    pub async fn arm_meas(&self, meas: MeasId) -> Result<Generator, ClientError> {
        self.arm_what(ArmWhat::Meas { meas }).await
    }

    async fn arm_what(&self, what: ArmWhat) -> Result<Generator, ClientError> {
        let key = match &what {
            ArmWhat::Adhoc { .. } => self.own_key(),
            ArmWhat::Meas { meas } => GenKey::Meas { meas: *meas },
        };
        let cmd = Command::GenArm(GenArmArgs {
            lease_token: self.token,
            what,
        });
        let g = self.generator_call("gen.arm", cmd).await?;
        *self.armed.lock().unwrap_or_else(PoisonError::into_inner) = Some(key);
        Ok(g)
    }

    /// The generator this lease last armed.
    pub fn armed(&self) -> Option<GenKey> {
        *self.armed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key of this lease's own (ad-hoc) generator.
    pub fn own_key(&self) -> GenKey {
        GenKey::Adhoc { lease: self.id }
    }

    /// `gen.fire` of this lease's own generator (also refreshes the lease).
    pub async fn fire(&self) -> Result<Generator, ClientError> {
        self.fire_gen(self.own_key()).await
    }

    /// `gen.fire` of the generator `key` (also refreshes the lease): under this lease's
    /// gate, so the stop at the lease's end names it as one this lease armed.
    pub async fn fire_gen(&self, key: GenKey) -> Result<Generator, ClientError> {
        let g = self.fire_with(key, None).await?;
        *self.armed.lock().unwrap_or_else(PoisonError::into_inner) = Some(key);
        Ok(g)
    }

    /// `gen.fire` of measurement generator `key` detached from this lease: it plays on
    /// after the lease ends, until a `gen.stop` or the time `detach` names. The lease no
    /// longer names `key` as one it armed, so its end does not stop the detached output.
    pub async fn fire_detached(
        &self,
        key: GenKey,
        detach: Detach,
    ) -> Result<Generator, ClientError> {
        let g = self.fire_with(key, Some(detach)).await?;
        let mut armed = self.armed.lock().unwrap_or_else(PoisonError::into_inner);
        if *armed == Some(key) {
            *armed = None;
        }
        Ok(g)
    }

    async fn fire_with(
        &self,
        key: GenKey,
        detach: Option<Detach>,
    ) -> Result<Generator, ClientError> {
        let cmd = Command::GenFire {
            lease_token: self.token,
            r#gen: key,
            detach,
        };
        self.generator_call("gen.fire", cmd).await
    }

    /// `gen.settings`: a new spec for this lease's own generator while armed or firing,
    /// never arming or firing it (also refreshes the lease).
    pub async fn settings(&self, spec: impl Into<StimSpec>) -> Result<Generator, ClientError> {
        let cmd = Command::GenSettings(GenSettingsArgs {
            lease_token: self.token,
            r#gen: self.id,
            spec: spec.into(),
        });
        self.generator_call("gen.settings", cmd).await
    }

    /// `gen.stop` of this lease's own generator and of the measurement's it last armed:
    /// another client's plays on.
    fn stop_own(&self) -> Command {
        let mut gens = vec![self.own_key()];
        if let Some(k) = *self.armed.lock().unwrap_or_else(PoisonError::into_inner)
            && k != self.own_key()
        {
            gens.push(k);
        }
        Command::GenStop {
            which: GenWhich::Gens { gens },
        }
    }

    /// Stops output (per [`OnDrop`]) and releases the lease, waiting for the replies.
    pub async fn end(self) -> Result<(), ClientError> {
        self.end_at().await.map(drop)
    }

    /// [`Self::end`], answered with the newest generator revision its replies carried: a
    /// mirror up to it may still show the generator as it was before the stop. `None` when
    /// nothing was sent (the lease was lost).
    pub async fn end_at(self) -> Result<Option<Rev>, ClientError> {
        self.ended.store(true, Ordering::Release);
        self.refresher.abort();
        // After a loss the output may be someone else's: never stop it from here.
        let stop = if self.on_drop == OnDrop::StopAndRelease && self.lost().is_none() {
            self.generator_call("gen.stop", self.stop_own())
                .await
                .map(|g| Some(g.rev))
        } else {
            Ok(None)
        };
        let release = if self.lost().is_none() {
            let cmd = Command::GenRelease {
                lease_token: self.token,
            };
            self.generator_call("gen.release", cmd)
                .await
                .map(|g| Some(g.rev))
        } else {
            Ok(None)
        };
        Ok(stop?.max(release?))
    }
}

impl Drop for StimulusLease {
    fn drop(&mut self) {
        self.refresher.abort();
        if self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        // No await in drop: queue the requests; the I/O thread sends them before it stops.
        let core = self.client.core();
        if self.on_drop == OnDrop::StopAndRelease && self.lost().is_none() {
            core.send_nowait(self.stop_own());
        }
        if self.lost().is_none() {
            core.send_nowait(Command::GenRelease {
                lease_token: self.token,
            });
        }
    }
}
