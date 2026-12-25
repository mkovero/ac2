//! How the link to the daemon stands, for a caller that watches it: silence, the mirror's
//! sync, a network turned off on the rig, and the daemon's refusal of a data connection
//! ([`crate::refusal`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_proto::DataRefusal;
use ac2_proto::model::State;

use super::Client;
use crate::error::{Asked, ClientError};

impl Client {
    /// Resolves once no keepalive has arrived for [`ClientConfig::dead_after`] (counted from
    /// the connect until the first one), with the length of the silence. The transport may
    /// still look connected: a peer that vanished without closing leaves the TCP connection
    /// half-open until the kernel's probes give up, and a subscription never sends, so a
    /// caller that wants to be sure drops this client and connects anew.
    pub async fn await_dead(&self) -> Duration {
        let dead_after = self.inner.dead_after;
        let mut rx = self.watch();
        loop {
            let silent = rx.borrow_and_update().silent_for(Instant::now());
            if silent >= dead_after {
                return silent;
            }
            tokio::select! {
                changed = rx.changed() => {
                    if changed.is_err() {
                        // The sync task is gone: nothing will ever arrive.
                        return silent;
                    }
                }
                () = tokio::time::sleep(dead_after - silent) => {}
            }
        }
    }

    /// Waits until the mirror is synced, at most `timeout`.
    pub async fn wait_synced(&self, timeout: Duration) -> Result<Arc<State>, ClientError> {
        let mut rx = self.watch();
        let fut = async {
            loop {
                let v = rx.borrow_and_update().clone();
                if let (true, Some(s)) = (v.synced(), v.state.clone()) {
                    return Ok(s);
                }
                if rx.changed().await.is_err() {
                    return Err(ClientError::Closed);
                }
            }
        };
        // A refused sync connection is sent no event: that, not a slow daemon, is why.
        tokio::time::timeout(timeout, fut).await.map_err(|_| {
            if self.view().restoring {
                return ClientError::Daemon(ac2_proto::ProtoError::restoring());
            }
            self.data_refused().map_or(
                ClientError::Timeout {
                    op: "state sync",
                    attempts: 1,
                    asked: Asked::Read,
                },
                Into::into,
            )
        })?
    }

    /// The rig said it turned its network off and was not heard from since (network only).
    pub fn network_turned_off(&self) -> bool {
        self.inner.core.io.network_off()
    }

    /// Why the daemon refuses one of this client's data connections, while it does: the
    /// client is then served in part or not at all, and a wait for frames or keepalives
    /// reports [`ClientError::DataRefused`]. Cleared once the connection is served.
    pub fn data_refused(&self) -> Option<DataRefusal> {
        if let Some(r) = self.inner.core.io.sync_refused() {
            return Some(r);
        }
        let view = self.view();
        self.lock_data()
            .ok()?
            .refusal(&view, Instant::now(), crate::io::wall_ns())
    }
}
