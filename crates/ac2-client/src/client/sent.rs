//! A request sent now and answered later.

use std::sync::Arc;

use ac2_proto::{ReplyBody, Warning};

use super::{Call, CallCore, ReplyRx, Retry};
use crate::error::ClientError;

/// A request sent whose reply is still to come ([`crate::Client::send_warned`]).
#[derive(Debug)]
pub struct SentCall {
    pub(super) core: Arc<CallCore>,
    pub(super) op: &'static str,
    pub(super) file_op: bool,
    pub(super) read: bool,
    pub(super) id: u64,
    pub(super) bytes: Vec<u8>,
    pub(super) rx: ReplyRx,
    pub(super) retry: Retry,
}

impl SentCall {
    /// The reply, with its warnings; resent after a timeout as [`crate::Client::call`] does.
    pub async fn reply(mut self) -> Result<(ReplyBody, Vec<Warning>), ClientError> {
        let core = self.core.clone();
        let call = Call {
            op: self.op,
            id: self.id,
            bytes: &self.bytes,
            file_op: self.file_op,
            read: self.read,
        };
        core.finish(call, &mut self.rx, self.retry, &mut |_| {})
            .await
    }
}

impl Drop for SentCall {
    fn drop(&mut self) {
        let _ = self.core.forget(self.id);
    }
}
