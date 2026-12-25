//! The I/O thread: owns the two client-facing ROUTERs (ctrl and data) and the inproc PULL
//! that the rest of the daemon feeds, and polls the three with `zmq_poll`. No other thread
//! touches a client-facing socket.
//!
//! Two pairs: the local one for the daemon's whole life, and the network one (CURVE) while
//! attached. Control attaches and detaches the network pair in band (`TAG_ATTACH`,
//! `TAG_DETACH`), so the switch is ordered with every reply and event; a closing pair is
//! dropped on a closer thread, never here.
//!
//! - ctrl ROUTER: each request is handed to the control thread ([`crate::inbox`]) with its
//!   route (pair and routing id) and, on the network, its ZAP identity; replies come back through the PULL.
//! - data ROUTER: one peer per client connection ([`crate::peers`]): its subscriptions
//!   update the shared [`Interest`], its credit paces what it is sent. Frames come from the
//!   jobs as codes ([`crate::outbox::FrameTx`]) into per-topic latest slots; each peer is
//!   sent the newest frame of each of its topics in turn, as its credit allows and each at
//!   most at the publish rate (bounded freshness, Q2), as a keyframe or a delta on its own
//!   chain ([`crate::chain`]). Events and keepalives go to every peer at once, outside
//!   credit.
//! - Network: the ZAP handler's status is checked every iteration; if it has exited, the
//!   network pair is closed (a CURVE server without a handler fails open) and control is
//!   told, which retries with a new context. Local clients are served on throughout.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ac2_proto::{CodedFrame, Topic};
use ac2_zmq::{Error as ZmqError, Message, Part, PollItem, Socket, poll};

use crate::chain::Slot;
use crate::control::ControlMsg;
use crate::derived::{Derived, Known};
use crate::inbox::Inbox;
use crate::network::{NetReason, Pair};
use crate::outbox::{
    FrameRx, TAG_ATTACH, TAG_AUDIO, TAG_CLEAR, TAG_DETACH, TAG_EVENT, TAG_FRAME, TAG_KA, TAG_REPLY,
    TAG_REVOKE, TAG_STOP,
};
use crate::peers::{DataClient, Outside, Peers};
use crate::route::{CurvePeer, NetEpoch, Origin, Peer, Route};

/// Topics with at least one subscriber, shared with jobs that compute optional derivations
/// only when someone receives them: the subscription prefixes of every data peer, counted
/// per peer holding them.
#[derive(Debug, Default)]
pub(crate) struct Interest {
    prefixes: Mutex<HashMap<Vec<u8>, usize>>,
    /// Advances whenever the set of prefixes changes, so a thread asking every block keeps
    /// its answers and asks again only after a change.
    generation: AtomicU64,
}

impl Interest {
    fn prefixes(&self) -> MutexGuard<'_, HashMap<Vec<u8>, usize>> {
        self.prefixes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn wants(&self, topic: &[u8]) -> bool {
        self.prefixes().keys().any(|p| topic.starts_with(p))
    }

    /// Whether any subscription lies under `prefix` (`audio/`: is any channel streamed).
    pub(crate) fn any_under(&self, prefix: &[u8]) -> bool {
        self.prefixes().keys().any(|p| p.starts_with(prefix))
    }

    /// The topics subscribed in full, those without frames of their own among them.
    pub(crate) fn topics(&self) -> Vec<Topic> {
        let parsed = |p: &Vec<u8>| Topic::parse(p).ok();
        self.prefixes().keys().filter_map(parsed).collect()
    }

    /// The count of changes to the set of prefixes. It advances once the set has changed,
    /// so an answer taken after reading the count is never older than the count: whoever
    /// keeps answers per count asks again at the first block after a subscription.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub(crate) fn add(&self, prefix: &[u8]) {
        let mut m = self.prefixes();
        let n = m.entry(prefix.to_vec()).or_default();
        *n += 1;
        if *n == 1 {
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    pub(crate) fn remove(&self, prefix: &[u8]) {
        let mut m = self.prefixes();
        if let Some(n) = m.get_mut(prefix) {
            *n -= 1;
            if *n == 0 {
                m.remove(prefix);
                self.generation.fetch_add(1, Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn subscribe(&self, prefix: &[u8]) {
        self.add(prefix);
    }

    #[cfg(test)]
    pub(crate) fn unsubscribe(&self, prefix: &[u8]) {
        self.remove(prefix);
    }

    /// Peers holding `prefix`.
    #[cfg(test)]
    pub(crate) fn count(&self, prefix: &[u8]) -> usize {
        self.prefixes().get(prefix).copied().unwrap_or(0)
    }
}

/// The sockets the I/O thread owns; the local pair is built (and bound) on the starting
/// thread so bind errors reach [`crate::Daemon::start`].
pub(crate) struct IoSockets {
    /// The local pair.
    pub(crate) router: Socket,
    pub(crate) data: Socket,
    pub(crate) pull: Socket,
    /// Frames from the jobs.
    pub(crate) frames: FrameRx,
    /// Network pairs, each taken when its `TAG_ATTACH` comes through the pipe.
    pub(crate) attach: AttachQueue,
    /// Where requests wait for the control thread.
    pub(crate) requests: Arc<Inbox>,
}

/// A network pair bound by control, to serve from its `TAG_ATTACH` on.
pub(crate) struct Attach {
    pub(crate) epoch: NetEpoch,
    pub(crate) pair: Pair,
}

/// Pairs bound by control and not yet attached. A queue both ends can reach, not a
/// channel: when the pipe refuses a pair's `TAG_ATTACH`, control takes the pair back and
/// closes it, or it would hold its port until the next attach.
#[derive(Clone, Default)]
pub(crate) struct AttachQueue(Arc<Mutex<Vec<Attach>>>);

impl AttachQueue {
    fn lock(&self) -> MutexGuard<'_, Vec<Attach>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn put(&self, a: Attach) {
        self.lock().push(a);
    }

    /// Pair `epoch` back out, before its tag went through.
    pub(crate) fn withdraw(&self, epoch: NetEpoch) -> Option<Attach> {
        let mut q = self.lock();
        let i = q.iter().position(|a| a.epoch == epoch)?;
        Some(q.swap_remove(i))
    }

    /// Pair `epoch`, for its `TAG_ATTACH`; older ones still queued were never attached
    /// (their tag lost) and are closed so they free their ports.
    fn take(&self, epoch: NetEpoch) -> Option<Attach> {
        let mut found = None;
        for a in std::mem::take(&mut *self.lock()) {
            if a.epoch == epoch {
                found = Some(a);
            } else if a.epoch < epoch {
                crate::network::close(a.pair);
            } else {
                self.lock().push(a);
            }
        }
        found
    }
}

/// The attached network pair and its data peers.
struct Net {
    epoch: NetEpoch,
    pair: Pair,
    peers: Peers,
}

/// Most messages taken from one socket per poll round, so no source starves the others.
const BATCH: usize = 256;

/// Longest poll with the network attached, so a dead ZAP handler is noticed within it.
const ZAP_CHECK: Duration = Duration::from_millis(100);
/// Longest poll with nothing held back: every input wakes the poll anyway, and a stalled
/// peer is looked for this often.
const IDLE_POLL: Duration = Duration::from_secs(1);

pub(crate) fn spawn(
    sockets: IoSockets,
    to_control: Sender<ControlMsg>,
    interest: Arc<Interest>,
    known: Known,
    fps: u32,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("ac2d-io".into())
        .spawn(move || run(sockets, &to_control, &interest, known, fps))
}

/// The newest frame per topic, and the order peers are served them in.
#[derive(Debug, Default)]
pub(crate) struct Slots {
    map: HashMap<Topic, Slot>,
    order: Vec<Topic>,
    put: u64,
}

impl Slots {
    /// Every frame queued into its topic's slot, replacing any frame still waiting there.
    fn take(&mut self, frames: &FrameRx) {
        while let Ok(f) = frames.try_recv() {
            self.put += 1;
            let topic = f.topic;
            let slot = Slot {
                frame: Arc::new(f),
                put: self.put,
            };
            if self.map.insert(topic, slot).is_none() {
                self.order.push(topic);
            }
        }
    }

    /// The newest frame of `topic`.
    pub(crate) fn get(&self, topic: &Topic) -> Option<&CodedFrame> {
        self.map.get(topic).map(|s| &*s.frame)
    }

    /// Puts `f` in place of the frame it was made from: every peer is sent it.
    pub(crate) fn replace(&mut self, f: CodedFrame) {
        if let Some(s) = self.map.get_mut(&f.topic) {
            self.put += 1;
            s.put = self.put;
            s.frame = Arc::new(f);
        }
    }

    fn clear(&mut self, prefix: &[u8]) {
        self.map.retain(|t, _| !t.to_bytes().starts_with(prefix));
        let map = &self.map;
        self.order.retain(|t| map.contains_key(t));
    }
}

/// Ends the network pair: its peers (and their interest) go now, its sockets and context
/// on a closer thread. `off`: the network was turned off, which its peers are told first;
/// the pair's linger lets that leave before it closes.
fn detach(n: Net, interest: &Interest, off: bool) {
    let Net {
        epoch,
        pair,
        mut peers,
    } = n;
    if off {
        peers.notify_all(&pair.data, ac2_proto::flow::FlowNotice::NetworkOff);
    }
    peers.drop_all(interest, "the network was detached");
    crate::network::close(pair);
    tracing::info!("network pair {} detached", epoch.0);
}

fn epoch_of(msg: &[Part]) -> Option<NetEpoch> {
    let [e] = msg else { return None };
    Some(NetEpoch(u64::from_le_bytes(
        <[u8; 8]>::try_from(&e[..]).ok()?,
    )))
}

/// Replies a full client queue refused, told as a count: a client that sends requests faster
/// than it reads replies loses hundreds within a second, and a line each would say no more.
#[derive(Default)]
struct ReplyDrops {
    /// Dropped since the last line.
    untold: u32,
    told_at: Option<std::time::Instant>,
}

impl ReplyDrops {
    /// No more than one line this often.
    const EVERY: std::time::Duration = std::time::Duration::from_secs(10);

    /// Counts one dropped reply; the line to log now, if one is due.
    /// `who` names the client of this one: the line names the latest.
    fn dropped(&mut self, now: std::time::Instant, who: &str) -> Option<String> {
        self.untold += 1;
        if self
            .told_at
            .is_some_and(|t| now.duration_since(t) < Self::EVERY)
        {
            return None;
        }
        let n = std::mem::take(&mut self.untold);
        self.told_at = Some(now);
        Some(format!(
            "{n} repl{} dropped, the latest to {who}: its queue is full (it asks faster than \
             it reads)",
            if n == 1 { "y" } else { "ies" }
        ))
    }
}

/// `side` says which ROUTER the client is on, for the line a dropped reply gets.
fn send_reply(router: &Socket, rid: &[u8], reply: &[u8], side: &str, drops: &mut ReplyDrops) {
    match router.try_send(&[rid, reply]) {
        Ok(()) => {}
        Err(ZmqError::HostUnreachable) => {
            tracing::debug!("reply to a departed client dropped");
        }
        Err(ZmqError::WouldBlock) => {
            let who = format!("{side} client {}", crate::util::hex(rid));
            if let Some(line) = drops.dropped(std::time::Instant::now(), &who) {
                tracing::warn!("{line}");
            }
        }
        Err(e) => tracing::warn!("reply send: {e}"),
    }
}

#[cfg(test)]
mod reply_drops_tests {
    use super::ReplyDrops;
    use std::time::{Duration, Instant};

    #[test]
    fn a_burst_is_one_line_and_the_next_line_carries_the_count() {
        let t0 = Instant::now();
        let mut d = ReplyDrops::default();
        let first = d.dropped(t0, "local client 00ab").unwrap_or_default();
        assert!(first.starts_with("1 reply dropped"), "{first}");
        for i in 1..300 {
            assert_eq!(d.dropped(t0 + Duration::from_millis(i), "x"), None);
        }
        let line = d
            .dropped(t0 + ReplyDrops::EVERY, "network client 00cd")
            .unwrap_or_default();
        assert!(
            line.starts_with("300 replies dropped, the latest to network client 00cd"),
            "{line}"
        );
    }
}

/// Reads a batch from a ctrl ROUTER.
fn ctrl_batch(router: &Socket, origin: Origin, requests: &Inbox, to_control: &Sender<ControlMsg>) {
    for _ in 0..BATCH {
        match router.try_recv() {
            Ok(Some(m)) => forward_request(m, origin, requests, to_control),
            Ok(None) => break,
            Err(e) => {
                tracing::warn!("ctrl recv: {e}");
                break;
            }
        }
    }
}

/// The ZAP identity of a network message; `None` (logged) without one, which our handler
/// never lets through: such a message is a bug and is not served.
fn curve_peer(m: &Message, what: &str) -> Option<CurvePeer> {
    match (m.user_id(), m.client_key()) {
        (Some(name), Some(key)) => Some(CurvePeer {
            name: name.to_owned(),
            key,
        }),
        (name, _) => {
            tracing::error!(
                "bug: {what} message on the network pair without a ZAP identity and key ({name:?}) dropped"
            );
            None
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run(s: IoSockets, to_control: &Sender<ControlMsg>, interest: &Interest, known: Known, fps: u32) {
    let IoSockets {
        router,
        data,
        pull,
        frames,
        attach,
        requests,
    } = s;
    let period = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
    // Shortest interval between two frames of one topic to one peer. Publishers pace
    // themselves on a cadence (`crate::cadence`) that keeps the average rate by sending some
    // frames early and never sends two within half a period, so this only stops a publisher
    // that bursts. A frame held back here waits for a timer of its own, which the OS may
    // defer.
    let min_gap = period / 2;
    let mut slots = Slots::default();
    let mut derived = Derived::new(known);
    let mut peers = Peers::default();
    let mut net: Option<Net> = None;
    let mut drops = ReplyDrops::default();
    let mut due: Option<Instant> = None;
    let evt_topic = match Part::copy_from(b"evt") {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("io thread cannot start: {e}");
            let _ = to_control.send(ControlMsg::Fatal(e.to_string()));
            return;
        }
    };
    loop {
        if let Some(n) = &net
            && let Err(e) = n.pair.secure.zap_status()
        {
            tracing::error!("{e}: closing the network sockets; local clients are served on");
            let epoch = n.epoch;
            if let Some(n) = net.take() {
                detach(n, interest, false);
            }
            let _ = to_control.send(ControlMsg::NetFailed {
                epoch,
                reason: NetReason::ZapFailed,
            });
        }
        let now = Instant::now();
        // With nothing held back the thread only needs to wake for socket traffic; with the
        // network attached it still looks at the ZAP handler regularly, since a CURVE server
        // whose handler died must close promptly.
        let idle = if net.is_some() { ZAP_CHECK } else { IDLE_POLL };
        let timeout = due
            .map_or(idle, |t| t.saturating_duration_since(now))
            .min(idle);

        let ready = {
            let mut items: Vec<PollItem<'_>> = Vec::with_capacity(5);
            items.push(PollItem::readable(&pull));
            items.push(PollItem::readable(&router));
            items.push(PollItem::readable(&data));
            if let Some(n) = &net {
                items.push(PollItem::readable(&n.pair.router));
                items.push(PollItem::readable(&n.pair.data));
            }
            if let Err(e) = poll(&mut items, Some(timeout)) {
                tracing::error!("poll failed: {e}");
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let mut r = [false; 5];
            for (i, it) in items.iter().enumerate() {
                r[i] = it.is_readable();
            }
            r
        };
        let [p_ready, r_ready, d_ready, nr_ready, nd_ready] = ready;

        if r_ready {
            ctrl_batch(&router, Origin::Local, &requests, to_control);
        }
        if nr_ready && let Some(n) = &net {
            ctrl_batch(
                &n.pair.router,
                Origin::Network(n.epoch),
                &requests,
                to_control,
            );
        }

        // Frames first: a subscription that arrives with them is served the newest.
        slots.take(&frames);

        if d_ready {
            let now = Instant::now();
            for _ in 0..BATCH {
                match data.try_recv() {
                    Ok(Some(m)) => {
                        peers.request(&data, DataClient::Local, m.into_frames(), interest, now);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("data recv: {e}");
                        break;
                    }
                }
            }
        }
        if nd_ready && let Some(n) = &mut net {
            let now = Instant::now();
            for _ in 0..BATCH {
                match n.pair.data.try_recv() {
                    Ok(Some(m)) => {
                        let Some(client) = curve_peer(&m, "data") else {
                            continue;
                        };
                        let admission = n.pair.secure.admission(&client.name, &client.key);
                        n.peers.request(
                            &n.pair.data,
                            DataClient::Curve(&client, admission),
                            m.into_frames(),
                            interest,
                            now,
                        );
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("network data recv: {e}");
                        break;
                    }
                }
            }
        }

        let mut stop = false;
        if p_ready {
            for _ in 0..(4 * BATCH) {
                let mut msg = match pull.try_recv_parts() {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("internal pipe recv: {e}");
                        break;
                    }
                };
                if msg.is_empty() || msg[0].len() != 1 {
                    continue;
                }
                let tag = msg.remove(0)[0];
                match tag {
                    TAG_REPLY => {
                        // [route, reply]
                        let [route, reply] = msg.as_slice() else {
                            continue;
                        };
                        let Some(route) = Route::decode(route) else {
                            tracing::error!("bug: reply with an unreadable route dropped");
                            continue;
                        };
                        match route.origin {
                            Origin::Local => {
                                send_reply(&router, &route.id, reply, "local", &mut drops)
                            }
                            Origin::Network(e) => match &net {
                                Some(n) if n.epoch == e => {
                                    send_reply(
                                        &n.pair.router,
                                        &route.id,
                                        reply,
                                        "network",
                                        &mut drops,
                                    );
                                }
                                // Its connection ended with that pair; a client of the
                                // pair now may hold the same routing id.
                                _ => tracing::debug!(
                                    "reply to a client of network pair {} dropped",
                                    e.0
                                ),
                            },
                        }
                    }
                    TAG_EVENT => {
                        let (body, net_body) = match msg.as_slice() {
                            [body] => (body, body),
                            [body, net_body] => (body, net_body),
                            _ => continue,
                        };
                        match (evt_topic.share(), body.share()) {
                            (Ok(t), Ok(b)) => {
                                let parts = [t, b];
                                peers.outside(&data, &parts, Outside::Event, interest);
                            }
                            (Err(e), _) | (_, Err(e)) => tracing::warn!("event not sent: {e}"),
                        }
                        if let Some(n) = &mut net {
                            match (evt_topic.share(), net_body.share()) {
                                (Ok(t), Ok(b)) => {
                                    let parts = [t, b];
                                    n.peers
                                        .outside(&n.pair.data, &parts, Outside::Event, interest);
                                }
                                (Err(e), _) | (_, Err(e)) => {
                                    tracing::warn!("event not sent: {e}");
                                }
                            }
                        }
                    }
                    TAG_KA if msg.len() == 2 => {
                        peers.outside(&data, &msg, Outside::Ka, interest);
                        if let Some(n) = &mut net {
                            n.peers.outside(&n.pair.data, &msg, Outside::Ka, interest);
                        }
                    }
                    // The frames themselves wait in the channel, drained below.
                    TAG_FRAME => {}
                    // Only rigs take audio, and another rig is always a network client.
                    TAG_AUDIO => {
                        if let Some(n) = &mut net
                            && msg.len() == 3
                            && let Ok(topic) = Topic::parse(&msg[0])
                        {
                            n.peers.audio(&n.pair.data, topic, msg, interest);
                        }
                    }
                    TAG_REVOKE => {
                        if let [key] = msg.as_slice()
                            && let Ok(k) = <[u8; 32]>::try_from(&key[..])
                            && let Some(n) = &mut net
                        {
                            n.peers.drop_key(
                                &n.pair.data,
                                &ac2_zmq::PublicKey::from_bytes(k),
                                interest,
                            );
                        }
                    }
                    TAG_CLEAR => {
                        if let [prefix] = msg.as_slice() {
                            // Frames queued before the clear go first, as they were sent.
                            slots.take(&frames);
                            slots.clear(prefix);
                            peers.clear(prefix);
                            if let Some(n) = &mut net {
                                n.peers.clear(prefix);
                            }
                        }
                    }
                    TAG_ATTACH => {
                        let Some(epoch) = epoch_of(&msg) else {
                            continue;
                        };
                        if let Some(old) = net.take() {
                            tracing::error!(
                                "bug: network pair {} attached over {}",
                                epoch.0,
                                old.epoch.0
                            );
                            detach(old, interest, false);
                        }
                        if let Some(a) = attach.take(epoch) {
                            tracing::info!("network pair {} attached", epoch.0);
                            net = Some(Net {
                                epoch,
                                pair: a.pair,
                                peers: Peers::default(),
                            });
                        } else {
                            // Control believes it listens: it must hear otherwise to retry.
                            tracing::error!(
                                "bug: network pair {} attached but not queued",
                                epoch.0
                            );
                            let _ = to_control.send(ControlMsg::NetFailed {
                                epoch,
                                reason: NetReason::NotHandedOver,
                            });
                        }
                    }
                    TAG_DETACH => {
                        let (Some(e), Some(off)) = (msg.first(), msg.get(1)) else {
                            continue;
                        };
                        if let Some(epoch) = epoch_of(std::slice::from_ref(e))
                            && net.as_ref().is_some_and(|n| n.epoch == epoch)
                            && let Some(n) = net.take()
                        {
                            detach(n, interest, off.first() == Some(&1));
                        }
                    }
                    TAG_STOP => stop = true,
                    _ => {}
                }
            }
        }

        // Every frame queued, wake-up or not: a wake-up dropped on a full pipe had others
        // before it.
        let now = Instant::now();
        slots.take(&frames);
        derived.add(&mut slots, interest);
        peers.sweep(now, interest);
        due = peers.serve(&data, &slots.map, &slots.order, now, min_gap, interest);
        if let Some(n) = &mut net {
            n.peers.sweep(now, interest);
            let d = n.peers.serve(
                &n.pair.data,
                &slots.map,
                &slots.order,
                now,
                min_gap,
                interest,
            );
            due = match (due, d) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }

        if stop {
            break;
        }
    }
    // Sockets close with linger 0 when dropped here; the network pair's short linger lets
    // its last events leave.
    drop(net);
    drop(router);
    drop(data);
    drop(pull);
    tracing::debug!("io thread stopped");
}

fn forward_request(m: Message, origin: Origin, requests: &Inbox, to_control: &Sender<ControlMsg>) {
    let curve = match origin {
        Origin::Local => None,
        Origin::Network(_) => match curve_peer(&m, "ctrl") {
            Some(c) => Some(c),
            None => return,
        },
    };
    let mut f = m.into_frames();
    if f.len() != 2 {
        tracing::warn!(
            "ctrl message with {} frames dropped (expected routing id + 1)",
            f.len()
        );
        return;
    }
    let payload = f.pop().unwrap_or_default();
    let id = f.pop().unwrap_or_default();
    let peer = curve.map_or_else(|| Peer::local(&id), Peer::from);
    if requests.put(Route { origin, id }, peer, payload) {
        let _ = to_control.send(ControlMsg::Request);
    }
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
