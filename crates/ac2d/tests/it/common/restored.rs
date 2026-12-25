//! Calls of a client that finds the session: a daemon still reading its autosave is asked
//! again, as the real client does. `it::restoring` sees the daemon before that.

use std::time::{Duration, Instant};

use ac2_proto::model::AutosaveState;
use ac2_proto::{ErrorDetail, Reply, ReplyBody, Request};

use super::{CALL_TIMEOUT, Client};

fn restoring(r: &Reply) -> bool {
    match &r.result {
        Ok(ReplyBody::Snapshot(s)) => s.state.autosave.state == AutosaveState::Restoring,
        Ok(_) => false,
        Err(e) => e.detail == Some(ErrorDetail::Restoring),
    }
}

impl Client {
    pub fn call_req(&mut self, req: Request) -> Reply {
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            let r = self.call_once(&req, deadline);
            if !restoring(&r) || Instant::now() >= deadline {
                return r;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The daemon's reply to `req` as it stands, restoring or not.
    pub fn call_once(&mut self, req: &Request, deadline: Instant) -> Reply {
        self.send(req);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let r = self
                .recv(left)
                .unwrap_or_else(|| panic!("no reply to {}", req.cmd.name()));
            if r.id == req.id {
                return r;
            }
        }
    }
}
