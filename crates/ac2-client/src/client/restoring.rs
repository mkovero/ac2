//! A daemon that started and is still reading its stored session: it answers who it is and
//! that it is restoring, and refuses the rest undone ([`ErrorDetail::Restoring`]).
//!
//! [`ErrorDetail::Restoring`]: ac2_proto::ErrorDetail::Restoring

use std::time::Duration;

use ac2_proto::model::AutosaveState;
use ac2_proto::{ProtoError, StateSnapshot};
use tokio::time::Instant;

use super::{Client, Retry};
use crate::error::ClientError;

/// How often a daemon restoring its session is asked again.
const AGAIN: Duration = Duration::from_millis(100);

impl Retry {
    /// When a call sent now gives up.
    pub(super) fn give_up(self) -> Instant {
        Instant::now() + self.timeout * self.retries.saturating_add(1)
    }
}

/// Waits until a daemon restoring its session is due another try; false when that would
/// be after `give_up`.
pub(super) async fn again_before(give_up: Instant) -> bool {
    let next = Instant::now() + AGAIN;
    if next >= give_up {
        return false;
    }
    tokio::time::sleep_until(next).await;
    true
}

impl Client {
    /// `state.snapshot`, fetched as a transfer when it does not fit one reply. A daemon
    /// still restoring its session is asked again for as long as a call would be, then this
    /// fails with [`ac2_proto::ErrorDetail::Restoring`]: what it holds is not the session.
    pub async fn snapshot(&self) -> Result<StateSnapshot, ClientError> {
        let give_up = self.inner.core.retry.give_up();
        loop {
            let s = self.snapshot_as_is().await?;
            if s.state.autosave.state != AutosaveState::Restoring {
                return Ok(s);
            }
            if !again_before(give_up).await {
                return Err(ClientError::Daemon(ProtoError::restoring()));
            }
        }
    }

    /// [`Self::snapshot`] of a daemon that may still be restoring its session, as it says.
    pub async fn snapshot_as_is(&self) -> Result<StateSnapshot, ClientError> {
        let core = &self.inner.core;
        crate::snapshot::take(core, core.retry, &mut || {}).await
    }
}
