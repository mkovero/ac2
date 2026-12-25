//! Ctrl requests between the I/O thread and the control thread, one queue per client,
//! served in turn.
//!
//! The control thread runs requests one at a time. In one queue for all, a client that sends
//! faster than it is served would make every other client wait for all it sent: long enough,
//! and an operator's lease refresh comes too late and the stimulus fades out. Served in
//! turn, a request waits for at most one of each other client; and the control thread takes
//! one per wake-up ([`ControlMsg::Request`](crate::control::ControlMsg::Request)), so its
//! other messages pass between them.
//!
//! What one client may have waiting is bounded. Past the bound a request is kept as its head
//! only, enough to answer it by its id: whether it is a copy of one already running or
//! answered is known only where the replies are ([`crate::dedup`]). A `gen.stop` is always
//! kept whole.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ac2_proto::{MAX_CTRL_BYTES, peek_op};

use crate::route::{Peer, Route};

/// Requests of one client that may wait. The app sends its edits without waiting for their
/// replies, a held key's or a dragged value's at up to the display's 60 a second, and all of
/// a stall's arrive at once: the 8 s after which a dead link is given up make about 500.
/// Everything else it sends is a few at a time (4 trace fetches, one chunk per transfer, one
/// history per meter shown). Twice that.
pub(crate) const WAITING: usize = 1024;
/// Bytes of them: four of the largest message there is.
const WAITING_BYTES: usize = 4 * MAX_CTRL_BYTES;
/// Requests over the bound kept to be refused. Past these a request is dropped unanswered,
/// as if lost on the way: the client's retry asks again.
const REFUSING: usize = 1024;
/// Requests in all, past which not even a `gen.stop` is kept: nobody stops this often, and
/// without an end a flood of them would be one of memory.
const STOPPING: usize = WAITING + 2 * REFUSING;
/// Bytes kept of a request over the bound. The id is among a request's first fields; a
/// `gen.stop` naming every generator is shorter than this too.
const HEAD: usize = 1024;

/// One request received.
#[derive(Debug)]
pub(crate) struct Incoming {
    pub(crate) route: Route,
    pub(crate) peer: Peer,
    pub(crate) payload: Vec<u8>,
    /// Over the client's bound: `payload` is only its head, and it is not to be run.
    pub(crate) over: bool,
}

#[derive(Debug, Default)]
struct Queue {
    waiting: VecDeque<Incoming>,
    /// Those of `waiting` over the bound.
    over: usize,
    /// Bytes of the others.
    bytes: usize,
}

#[derive(Debug, Default)]
struct Turns {
    /// Clients with a request waiting.
    queues: HashMap<Peer, Queue>,
    /// The same clients, the next to be served first.
    order: VecDeque<Peer>,
}

#[derive(Debug, Default)]
pub(crate) struct Inbox(Mutex<Turns>);

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Turns> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues a request; whether the control thread must be woken for it (nothing waited).
    pub(crate) fn put(&self, route: Route, peer: Peer, mut payload: Vec<u8>) -> bool {
        let mut t = self.lock();
        let Turns { queues, order } = &mut *t;
        let idle = order.is_empty();
        let q = queues.entry(peer.clone()).or_default();
        if q.waiting.is_empty() {
            order.push_back(peer.clone());
        }
        let fits = q.waiting.len() - q.over < WAITING
            && (q.bytes == 0 || q.bytes + payload.len() <= WAITING_BYTES);
        let stop = || payload.len() <= HEAD && peek_op(&payload) == Some("gen.stop");
        let over = !(fits || stop());
        if (over && q.over >= REFUSING) || q.waiting.len() >= STOPPING {
            tracing::debug!("request of {} over its bound dropped", peer.id().0);
            return false;
        }
        if over {
            payload.truncate(HEAD);
            payload.shrink_to_fit();
            q.over += 1;
        } else {
            q.bytes += payload.len();
        }
        q.waiting.push_back(Incoming {
            route,
            peer,
            payload,
            over,
        });
        idle
    }

    /// The next client's oldest request, and whether any other waits: the control thread
    /// then wakes itself again.
    pub(crate) fn take(&self) -> Option<(Incoming, bool)> {
        let mut t = self.lock();
        let Turns { queues, order } = &mut *t;
        let peer = order.pop_front()?;
        let q = queues.get_mut(&peer)?;
        let r = q.waiting.pop_front()?;
        if r.over {
            q.over -= 1;
        } else {
            q.bytes -= r.payload.len();
        }
        if q.waiting.is_empty() {
            queues.remove(&peer);
        } else {
            order.push_back(peer);
        }
        Some((r, !order.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use ac2_proto::model::GenWhich;
    use ac2_proto::units::RequestId;
    use ac2_proto::{Command, Request, encode_request, peek_id};

    use super::*;
    use crate::route::Origin;

    fn put(b: &Inbox, who: u8, payload: Vec<u8>) -> bool {
        let route = Route {
            origin: Origin::Local,
            id: vec![who],
        };
        b.put(route, Peer::local(&[who]), payload)
    }

    fn request(id: u64, cmd: Command) -> Vec<u8> {
        encode_request(&Request::new(RequestId(id), cmd)).unwrap()
    }

    #[test]
    fn clients_are_served_in_turn_and_each_in_its_order() {
        let b = Inbox::default();
        assert!(put(&b, 1, vec![1]), "the first wakes the control thread");
        assert!(!put(&b, 1, vec![2]));
        assert!(!put(&b, 1, vec![3]));
        assert!(!put(&b, 2, vec![4]));
        let mut got = Vec::new();
        while let Some((r, more)) = b.take() {
            got.push((r.payload[0], more));
        }
        assert_eq!(got, [(1, true), (4, true), (2, true), (3, false)]);
        assert!(put(&b, 2, vec![5]), "woken again once everything was taken");
    }

    #[test]
    fn past_the_bound_only_heads_and_stops_are_kept() {
        let b = Inbox::default();
        for i in 0..WAITING as u64 {
            put(&b, 1, request(i, Command::StateSnapshot));
        }
        let mut large = request(5000, Command::StateSnapshot);
        large.resize(1 << 20, 0);
        put(&b, 1, large);
        let all = GenWhich::All;
        let stop = request(5001, Command::GenStop { which: all });
        put(&b, 1, stop.clone());
        // Another client's bound is its own.
        put(&b, 2, request(1, Command::StateSnapshot));
        let mut last = Vec::new();
        while let Some((r, _)) = b.take() {
            if r.peer == Peer::local(&[2]) {
                assert!(!r.over);
            } else {
                last.push(r);
            }
        }
        assert_eq!(last.len(), WAITING + 2);
        assert!(last[..WAITING].iter().all(|r| !r.over));
        let head = &last[WAITING];
        assert!(head.over);
        assert_eq!(head.payload.len(), HEAD);
        assert_eq!(peek_id(&head.payload), Some(RequestId(5000)));
        assert!(!last[WAITING + 1].over);
        assert_eq!(last[WAITING + 1].payload, stop);
    }

    #[test]
    fn a_flood_is_bounded_in_bytes_and_count() {
        let b = Inbox::default();
        for _ in 0..10_000 {
            put(&b, 1, vec![0; 1 << 20]);
        }
        let (mut n, mut bytes) = (0, 0);
        while let Some((r, _)) = b.take() {
            n += 1;
            bytes += r.payload.capacity();
        }
        assert_eq!(n, 16 + REFUSING);
        assert!(bytes <= WAITING_BYTES + REFUSING * HEAD, "{bytes}");
    }
}
