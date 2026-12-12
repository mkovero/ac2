//! The daemon's standing refusal of this client's data connections, for a caller that shows
//! the connection's state ([`crate::refusal`]).

use ac2_proto::DataRefusal;

use super::Client;

impl Client {
    /// Why the daemon refuses one of this client's data connections, while it does: the
    /// client is then served in part or not at all, and a wait for frames or keepalives
    /// reports [`crate::ClientError::DataRefused`]. Cleared once the connection is served.
    pub fn data_refused(&self) -> Option<DataRefusal> {
        self.inner.core.io.data_refused()
    }
}
