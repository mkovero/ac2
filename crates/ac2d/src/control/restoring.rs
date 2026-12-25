//! The start while the stored session is read. The read grows with the session (its traces
//! are text to parse), so it runs on its own thread, and this one answers meanwhile who the
//! daemon is and that it is restoring ([`AutosaveState::Restoring`]). Everything else waits
//! for the session as it always did: no job, link or audio runs, no command is taken, and
//! nothing is written to the autosave.

use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Instant;

use ac2_proto::model::AutosaveState;

use super::{Control, ControlMsg};
use crate::Ended;
use crate::autosave::{self, Read};

/// Tells the control thread the reader ended, however it ended.
struct Done(Sender<ControlMsg>);

impl Drop for Done {
    fn drop(&mut self) {
        let _ = self.0.send(ControlMsg::Restored);
    }
}

impl Control {
    /// Whether the stored session is still being read or taken in.
    pub(super) fn restoring(&self) -> bool {
        self.store.state().autosave.state == AutosaveState::Restoring
    }

    /// What the autosave in `dir` holds, clients answered while it is read. `Err`: the
    /// daemon is to end.
    pub(super) fn read_autosave(
        &mut self,
        dir: &Path,
        rx: &Receiver<ControlMsg>,
    ) -> Result<Read, Ended> {
        let steps = self.s.session_upgrade;
        let (from, done) = (dir.to_owned(), Done(self.s.to_self.clone()));
        let reader = std::thread::Builder::new()
            .name("ac2d-restore".into())
            .spawn(move || {
                let _done = done;
                autosave::restore(&from, steps)
            });
        let reader = match reader {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("autosave: read on the control thread, no thread for it: {e}");
                return Ok(autosave::restore(dir, steps));
            }
        };
        let ended = self.answer_while_restoring(rx);
        // Waited for on a stop too: the reader may be setting a damaged folder aside, and
        // whoever opens the folder next must find it whole.
        let read = reader
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        ended.map_or(Ok(read), Err)
    }

    /// Serves the wire until the reader ends (`None`), or the daemon is to.
    fn answer_while_restoring(&mut self, rx: &Receiver<ControlMsg>) -> Option<Ended> {
        let mut later = Vec::new();
        let ended = loop {
            let now = Instant::now();
            if now >= self.ka.due {
                self.send_ka();
                self.ka.due = now + self.s.keepalive;
            }
            self.s.server.network.tick(&self.s.outbox, now);
            self.server_sync();
            let wake = self
                .s
                .server
                .network
                .due()
                .map_or(self.ka.due, |d| d.min(self.ka.due));
            match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
                Ok(ControlMsg::Request {
                    route,
                    peer,
                    payload,
                }) => self.on_request(&route, peer, &payload),
                Ok(ControlMsg::NetFailed { epoch, reason }) => self.net_failed(epoch, reason),
                Ok(ControlMsg::Restored) => break None,
                Ok(ControlMsg::Fatal(why)) => {
                    tracing::error!("fatal: {why}");
                    break Some(Ended::Fatal(why));
                }
                Ok(ControlMsg::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                    break Some(Ended::Stopped);
                }
                Ok(m) => later.push(m),
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        for m in later {
            let _ = self.s.to_self.send(m);
        }
        ended
    }
}
