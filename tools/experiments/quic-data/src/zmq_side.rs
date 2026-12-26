//! ZeroMQ: today's data path. `ac2d`'s ROUTER with its credit, slots, rotation and audio
//! FIFO (`peers.rs`, `chain.rs`), `ac2-client`'s and the rig link's DEALERs, the same socket
//! options. With [`Format::Flat`] each message is one part.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use ac2_proto::flow::{
    DATA_WINDOW_MAX, DataUp, EVENT_BOUND, FRAME_CHARGE_MIN, decode_data_request,
    encode_data_request, frame_charge,
};
use ac2_proto::frame::encode_audio_header;
use ac2_proto::{CodedFrame, DataRequest, Subscription, Topic};
use ac2_zmq::{
    AuthorizedKeys, Context, CurveClient, Interest, Part, PollItem, SecureContext, Socket,
    SocketType, TcpLiveness, poll,
};

use crate::content::{self, Item, now_ns};
use crate::flat;
use crate::rx::{AudioRx, Owed, Rx, SharedSeen};
use crate::tx::{Counters, Enc, Format, Keying, Message, Options, Slots, add};

pub const LIVENESS: TcpLiveness = TcpLiveness {
    idle: Duration::from_secs(5),
    interval: Duration::from_secs(1),
    count: 3,
    max_unacked: Duration::from_secs(15),
};
/// `ac2d`'s `DATA_SNDHWM` and `ac2-client`'s `DATA_RCVHWM`.
const HWM: u32 = 2 * (DATA_WINDOW_MAX / FRAME_CHARGE_MIN + 1 + EVENT_BOUND);
/// `ac2d`'s `NETWORK_SNDBUF`.
const SNDBUF: u32 = 64 * 1024;

#[derive(Default)]
struct Chain {
    base: Option<(u64, Arc<CodedFrame>)>,
    key: Keying,
}

struct Peer {
    rid: Vec<u8>,
    window: u32,
    in_flight: u64,
    topics: HashSet<Topic>,
    channels: Vec<u16>,
    chains: HashMap<Topic, Chain>,
    enc: Enc,
    cursor: usize,
    blocked: bool,
    audio: VecDeque<Vec<Part>>,
    audio_queued: u64,
}

fn charge(parts: &[Part]) -> u64 {
    u64::from(frame_charge(parts.iter().map(|p| p.len()).sum()))
}

fn send(sock: &Socket, rid: &[u8], parts: &[Part]) {
    let rid = Part::copy_from(rid).expect("part");
    let v: Vec<&Part> = std::iter::once(&rid).chain(parts).collect();
    if let Err(e) = sock.try_send_shared(&v) {
        eprintln!("send: {e}");
    }
}

fn to_parts(m: Vec<Vec<u8>>) -> Vec<Part> {
    m.into_iter()
        .map(|p| Part::from_vec(p).expect("part"))
        .collect()
}

impl Peer {
    fn new(rid: Vec<u8>, o: &Options) -> Self {
        Self {
            rid,
            window: o.window,
            in_flight: 0,
            topics: HashSet::new(),
            channels: Vec::new(),
            chains: HashMap::new(),
            enc: Enc::new(o.format),
            cursor: 0,
            blocked: false,
            audio: VecDeque::new(),
            audio_queued: 0,
        }
    }

    fn subscribe(&mut self, sock: &Socket, o: &Options, t: Topic) {
        if let Topic::Audio { channel } = t {
            if !self.channels.contains(&channel) {
                self.channels.push(channel);
                if o.format == Format::Flat {
                    let d = flat::encode_audio_desc(channel, 0, channel, &content::audio_header(0));
                    let parts = to_parts(vec![d]);
                    self.in_flight += charge(&parts);
                    send(sock, &self.rid, &parts);
                }
            }
        } else {
            self.topics.insert(t);
        }
    }

    fn audio(&mut self, sock: &Socket, o: &Options, k: u64, c: &Counters) {
        let h = content::audio_header(k);
        let head = encode_audio_header(&h).expect("header");
        for ch in self.channels.clone() {
            let s = content::samples(ch, k);
            let parts = to_parts(match o.format {
                Format::Today => vec![Topic::Audio { channel: ch }.to_bytes(), head.clone(), s],
                Format::Flat => vec![flat::encode_audio(ch, 0, &h, &s)],
            });
            let n = charge(&parts);
            while !self.audio.is_empty() && self.audio_queued + n > u64::from(self.window) {
                if let Some(old) = self.audio.pop_front() {
                    self.audio_queued -= charge(&old);
                    add(&c.audio_dropped, 1);
                }
            }
            self.audio.push_back(parts);
            self.audio_queued += n;
            self.flush(sock, c);
        }
    }

    fn flush(&mut self, sock: &Socket, c: &Counters) {
        while let Some(front) = self.audio.front() {
            let n = charge(front);
            if self.in_flight > 0 && self.in_flight + n > u64::from(self.window) {
                return;
            }
            send(sock, &self.rid, front);
            add(&c.audio_blocks, 1);
            add(&c.audio_bytes, front.iter().map(|p| p.len() as u64).sum());
            self.in_flight += n;
            self.audio_queued -= n;
            self.audio.pop_front();
        }
    }

    fn serve(&mut self, sock: &Socket, slots: &Slots, o: &Options, c: &Counters) {
        self.flush(sock, c);
        let n = slots.order.len();
        if self.blocked || n == 0 {
            return;
        }
        let now = Instant::now();
        let start = self.cursor % n;
        for i in 0..n {
            let at = (start + i) % n;
            let topic = slots.order[at];
            if !self.topics.contains(&topic) {
                continue;
            }
            let slot = &slots.map[&topic];
            let chain = self.chains.entry(topic).or_default();
            if chain.base.as_ref().is_some_and(|b| b.0 == slot.put) {
                continue;
            }
            if let Some(d) = self.enc.describe(&slot.frame) {
                add(&c.descriptions, 1);
                add(&c.desc_bytes, d.len() as u64);
                let parts = to_parts(vec![d]);
                self.in_flight += charge(&parts);
                send(sock, &self.rid, &parts);
            }
            let m: Message = self.enc.form(
                &slot.frame,
                chain.base.as_ref().map(|b| &*b.1),
                &chain.key,
                o.key_interval,
                now,
            );
            let n = u64::from(frame_charge(m.len()));
            if self.in_flight > 0 && self.in_flight + n > u64::from(self.window) {
                self.blocked = true;
                self.cursor = at;
                return;
            }
            chain.key.sent(&m, now, c);
            chain.base = Some((slot.put, Arc::clone(&slot.frame)));
            send(sock, &self.rid, &to_parts(m.parts));
            self.in_flight += n;
            self.cursor = at + 1;
        }
    }
}

/// The daemon's data side until `stop`. `wake` hands it the items, as the daemon's threads
/// hand its I/O thread theirs: an inproc PULL beside the ROUTER.
pub fn serve(
    ctx: &SecureContext,
    keys: &ac2_zmq::KeyPair,
    endpoint: &str,
    items: &std::sync::mpsc::Receiver<Item>,
    o: &Options,
    c: &Counters,
    stop: &AtomicBool,
) -> ac2_zmq::Result<()> {
    let sock = ctx.curve_server_socket(SocketType::Router, keys)?;
    sock.set_router_mandatory(true)?;
    sock.set_max_message_size(Some(
        ac2_proto::MAX_DATA_REQUEST_BYTES + ac2_proto::TRANSPORT_SLACK_BYTES,
    ))?;
    sock.set_send_hwm(HWM)?;
    sock.set_tcp_liveness(Some(LIVENESS))?;
    sock.set_send_buffer(Some(SNDBUF))?;
    sock.bind(endpoint)?;
    let wake = ctx.context().socket(SocketType::Pull)?;
    wake.set_recv_hwm(100_000)?;
    wake.bind(WAKE)?;
    let mut peers: Vec<Peer> = Vec::new();
    let mut slots = Slots::default();
    while !stop.load(Relaxed) {
        let mut p = [
            PollItem::new(&sock, Interest::Readable),
            PollItem::new(&wake, Interest::Readable),
        ];
        poll(&mut p, Some(Duration::from_millis(100)))?;
        while let Some(m) = sock.try_recv()? {
            let f = m.into_frames();
            let [rid, body] = f.as_slice() else { continue };
            let Ok(r) = decode_data_request(body) else {
                continue;
            };
            let at = match peers.iter().position(|p| p.rid == *rid) {
                Some(i) => i,
                None => {
                    peers.push(Peer::new(rid.clone(), o));
                    peers.len() - 1
                }
            };
            let p = &mut peers[at];
            match r.msg {
                DataUp::Window { bytes } => p.window = bytes,
                DataUp::Subscribe {
                    sub: Subscription::Topic(t),
                } => p.subscribe(&sock, o, t),
                DataUp::Keyframe { topic } => {
                    p.chains
                        .entry(topic)
                        .or_default()
                        .key
                        .ask(Instant::now(), c);
                }
                DataUp::Credit { bytes, .. } => {
                    p.in_flight = p.in_flight.saturating_sub(u64::from(bytes));
                    p.blocked = false;
                }
                _ => {}
            }
        }
        while wake.try_recv()?.is_some() {}
        while let Ok(i) = items.try_recv() {
            match i {
                Item::Frame(f) => {
                    add(&c.put, 1);
                    if let Some(s) = slots.map.get(&f.topic)
                        && peers.iter().any(|p| {
                            p.topics.contains(&f.topic)
                                && p.chains
                                    .get(&f.topic)
                                    .and_then(|c| c.base.as_ref())
                                    .is_none_or(|b| b.0 != s.put)
                        })
                    {
                        add(&c.replaced, 1);
                    }
                    slots.put(f);
                }
                Item::Audio(k) => {
                    for p in peers.iter_mut().filter(|p| !p.channels.is_empty()) {
                        p.audio(&sock, o, k, c);
                    }
                }
            }
        }
        for p in &mut peers {
            p.serve(&sock, &slots, o, c);
        }
    }
    Ok(())
}

pub const WAKE: &str = "inproc://quic-data-wake";

fn up(sock: &Socket, m: DataUp) {
    let b = encode_data_request(&DataRequest::new(m)).expect("request");
    if let Err(e) = sock.try_send(&[b]) {
        eprintln!("up: {e}");
    }
}

/// What one DEALER reads.
pub enum Taker {
    Frames(Rx),
    Audio(AudioRx),
}

#[allow(clippy::too_many_arguments)]
pub fn follow(
    curve: &CurveClient,
    endpoint: &str,
    subs: &[Topic],
    window: u32,
    mut taker: Taker,
    seen: &SharedSeen,
    stop: &AtomicBool,
) -> ac2_zmq::Result<()> {
    let ctx = Context::new()?;
    let sock = ctx.socket(SocketType::Dealer)?;
    sock.set_max_message_size(Some(
        ac2_proto::MAX_DATA_PART_BYTES + ac2_proto::TRANSPORT_SLACK_BYTES,
    ))?;
    if matches!(taker, Taker::Frames(_)) {
        // The app's client; the rig link leaves both at their defaults.
        sock.set_recv_hwm(HWM)?;
        sock.set_tcp_liveness(Some(LIVENESS))?;
    }
    sock.set_curve_client(curve)?;
    let monitor = sock.monitor()?;
    sock.connect(endpoint)?;
    let ask = || {
        up(&sock, DataUp::Window { bytes: window });
        for t in subs {
            up(
                &sock,
                DataUp::Subscribe {
                    sub: Subscription::Topic(*t),
                },
            );
        }
    };
    ask();
    let mut owed = Owed::default();
    let mut up_yet = false;
    let mut heard = Instant::now();
    while !stop.load(Relaxed) {
        let ready = sock.wait_readable(Duration::from_millis(if up_yet { 100 } else { 1 }))?;
        if !up_yet {
            while let Some(e) = monitor.try_recv()? {
                if e.event == ac2_zmq::MonitorEvent::HandshakeSucceeded {
                    up_yet = true;
                    let mut s = seen.lock().expect("not poisoned");
                    s.connected_ns.get_or_insert(now_ns());
                }
            }
        }
        if !ready {
            if heard.elapsed() > Duration::from_secs(3) {
                ask();
                heard = Instant::now();
            }
            continue;
        }
        heard = Instant::now();
        while let Some(parts) = sock.try_recv_parts()? {
            let v: Vec<&[u8]> = parts.iter().map(|p| &p[..]).collect();
            owed.read(v.iter().map(|p| p.len()).sum());
            if owed.0 >= window / 2
                && let Some(m) = owed.take()
            {
                up(&sock, m);
            }
            match &mut taker {
                Taker::Frames(r) => r.parts(&v),
                Taker::Audio(a) => {
                    a.parts(&v);
                }
            }
        }
        if let Some(m) = owed.take() {
            up(&sock, m);
        }
        if let Taker::Frames(r) = &mut taker {
            for topic in std::mem::take(&mut r.asks) {
                up(&sock, DataUp::Keyframe { topic });
            }
        }
    }
    Ok(())
}

/// The control channel, ZeroMQ in every case: a request of a small command's size answered
/// by a reply of a small state's size, and a keepalive four times a second (`ac2d`'s rate).
pub fn serve_ctrl(
    ctx: &SecureContext,
    keys: &ac2_zmq::KeyPair,
    endpoint: &str,
    stop: &AtomicBool,
) -> ac2_zmq::Result<()> {
    let sock = ctx.curve_server_socket(SocketType::Router, keys)?;
    sock.set_router_mandatory(true)?;
    sock.set_tcp_liveness(Some(LIVENESS))?;
    sock.bind(endpoint)?;
    let mut peer: Option<Vec<u8>> = None;
    let mut next = Instant::now();
    while !stop.load(Relaxed) {
        let left = next.saturating_duration_since(Instant::now());
        sock.wait_readable(left.min(Duration::from_millis(100)))?;
        while let Some(m) = sock.try_recv()? {
            let f = m.into_frames();
            let [rid, body] = f.as_slice() else { continue };
            peer = Some(rid.clone());
            let mut reply = vec![0u8; 300];
            reply[..8].copy_from_slice(&body[..8]);
            let _ = sock.try_send(&[&rid[..], &reply]);
        }
        if Instant::now() >= next {
            next += Duration::from_millis(250);
            if let Some(rid) = &peer {
                let _ = sock.try_send(&[&rid[..], &[0u8; 250]]);
            }
        }
    }
    Ok(())
}

/// Round trips of a command every 200 ms: (sent, took), ns.
pub fn follow_ctrl(
    curve: &CurveClient,
    endpoint: &str,
    stop: &AtomicBool,
) -> ac2_zmq::Result<Vec<(u64, u64)>> {
    let ctx = Context::new()?;
    let sock = ctx.socket(SocketType::Dealer)?;
    sock.set_tcp_liveness(Some(LIVENESS))?;
    sock.set_curve_client(curve)?;
    sock.connect(endpoint)?;
    let mut out = Vec::new();
    let mut next = Instant::now();
    while !stop.load(Relaxed) {
        if Instant::now() >= next {
            next += Duration::from_millis(200);
            let mut b = [0u8; 80];
            b[..8].copy_from_slice(&now_ns().to_le_bytes());
            let _ = sock.try_send(&[b]);
        }
        sock.wait_readable(
            next.saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        )?;
        while let Some(m) = sock.try_recv()? {
            if let Some(b) = m.frames().first()
                && b.len() == 300
            {
                let t = u64::from_le_bytes(b[..8].try_into().expect("8 bytes"));
                out.push((t, now_ns() - t));
            }
        }
    }
    Ok(out)
}

pub fn secure(dir: &std::path::Path) -> Result<(SecureContext, ac2_zmq::KeyPair), String> {
    let e = |x: &dyn std::fmt::Display| x.to_string();
    let mut allowed = AuthorizedKeys::new();
    allowed
        .insert(
            "client",
            crate::keys::curve_public(dir, "client")?,
            ac2_zmq::Role::Viewer,
        )
        .map_err(|x| e(&x))?;
    Ok((
        SecureContext::new("ac2", allowed, |_| {}).map_err(|x| e(&x))?,
        crate::keys::curve(dir, "server")?,
    ))
}
