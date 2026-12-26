//! QUIC: one connection per consumer (an app, a rig), as ZeroMQ has one DEALER each.
//!
//! **Curves and meters.** A lost or abandoned frame must not break what follows, so a delta's
//! base is never "the frame sent last" but the newest frame the receiver is *known to have*:
//! in stream mode the transport's own acknowledgement of a whole stream tells the sender
//! (`SendStream::stopped`), in datagram mode the receiver says so. The receiver keeps the
//! frames since the base last named. A frame lost costs that frame, never a chain.
//!
//! The byte window of the ZeroMQ path is kept (unacknowledged frame bytes), and a frame that
//! waits for room is replaced by its topic's newer one.
//!
//! **Audio.** One ordered stream per channel, or one stream per block.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use ac2_proto::flow::{DataUp, decode_data_request, encode_data_request, frame_charge};
use ac2_proto::frame::encode_audio_header;
use ac2_proto::{CodedFrame, DataRequest, Subscription, Topic};
use quinn::{Connection, SendStream, VarInt};
use tokio::sync::mpsc;

use crate::content::{self, Item, now_ns};
use crate::flat;
use crate::rx::{AudioRx, Rx, SharedSeen};
use crate::tx::{Counters, Enc, Format, Keying, Options, Slots, add};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curves {
    /// One unidirectional stream per frame.
    Streams,
    /// A datagram where the frame fits one, else a stream.
    Datagrams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioMode {
    /// One ordered stream per channel.
    Ordered,
    /// One stream per block of a channel.
    Blocks,
}

#[derive(Debug, Clone, Copy)]
pub struct Quic {
    pub curves: Curves,
    pub audio: AudioMode,
    pub bbr: bool,
}

/// Longest message a stream may carry, bytes.
const LIMIT: usize = flat::MAX_MESSAGE;

/// Bytes of datagrams QUIC may hold back.
const DATAGRAMS_WAITING: usize = 8 * 1024;

/// The datagram that acknowledges frames: this byte, then (topic number u16, seq u32) each.
const ACK: u8 = 5;

pub fn transport(q: &Quic) -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.max_concurrent_uni_streams(4096u32.into());
    t.max_idle_timeout(Some(VarInt::from_u32(15_000).into()));
    t.keep_alive_interval(Some(Duration::from_secs(5)));
    // Datagrams wait here for the congestion window. More than a few would be old by then:
    // the rest waits in our slots, where a newer frame replaces it.
    t.datagram_send_buffer_size(DATAGRAMS_WAITING);
    if q.bbr {
        t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    }
    t
}

struct Out {
    order: u64,
    seq: u64,
    put: u64,
    charge: u64,
    at: Instant,
    /// `None`: it went as a datagram.
    stream: Option<SendStream>,
    frame: Arc<CodedFrame>,
}

#[derive(Default)]
struct Chain {
    /// Generation of the newest frame sent.
    sent: u64,
    acked: Option<Arc<CodedFrame>>,
    key: Keying,
    out: Vec<Out>,
}

struct Session {
    conn: Connection,
    q: Quic,
    o: Options,
    c: Arc<Counters>,
    enc: Enc,
    slots: Slots,
    chains: HashMap<Topic, Chain>,
    numbers: Vec<Topic>,
    topics: HashSet<Topic>,
    in_flight: u64,
    cursor: usize,
    order: u64,
    acks: mpsc::UnboundedSender<(Topic, u64)>,
}

impl Session {
    async fn stream(&self, m: &[u8], first: bool) -> Option<SendStream> {
        let mut s = self.conn.open_uni().await.ok()?;
        if first {
            let _ = s.set_priority(1);
        }
        s.write_all(m).await.ok()?;
        s.finish().ok()?;
        add(&self.c.streams, 1);
        Some(s)
    }

    /// How long a frame may be unacknowledged before a newer one of its topic replaces it on
    /// the way: a round trip and the acknowledgement's own delay, with margin. Sooner, every
    /// frame of a topic faster than the round trip would be given up while arriving.
    fn patience(&self) -> Duration {
        self.conn.rtt().mul_f64(1.5) + Duration::from_millis(30)
    }

    async fn serve(&mut self) {
        let n = self.slots.order.len();
        let now = Instant::now();
        let patience = self.patience();
        let start = self.cursor % n.max(1);
        for i in 0..n {
            let at = (start + i) % n;
            let topic = self.slots.order[at];
            if !self.topics.contains(&topic) {
                continue;
            }
            let slot = &self.slots.map[&topic];
            let (put, frame) = (slot.put, Arc::clone(&slot.frame));
            let chain = self.chains.entry(topic).or_default();
            if chain.sent == put {
                continue;
            }
            // What the newer frame makes pointless.
            let c = &self.c;
            let mut freed = 0;
            chain.out.retain_mut(|x| {
                let give_up = now.duration_since(x.at) > patience;
                if give_up {
                    if let Some(s) = &mut x.stream {
                        let _ = s.reset(VarInt::from_u32(0));
                        add(&c.resets, 1);
                    } else {
                        add(&c.lost_datagrams, 1);
                    }
                    freed += x.charge;
                }
                !give_up
            });
            self.in_flight -= freed;
            let desc = self.enc.describe(&frame);
            if let Some(d) = &desc {
                if !self.numbers.contains(&topic) {
                    self.numbers.push(topic);
                }
                add(&self.c.descriptions, 1);
                add(&self.c.desc_bytes, d.len() as u64);
                self.stream(d, true).await;
            }
            let chain = self.chains.entry(topic).or_default();
            let base = chain.acked.clone();
            let m = self.enc.form(
                &frame,
                base.as_deref(),
                &chain.key,
                self.o.key_interval,
                now,
            );
            let charge = u64::from(frame_charge(m.len()));
            if self.in_flight > 0 && self.in_flight + charge > u64::from(self.o.window) {
                self.cursor = at;
                return;
            }
            if self.q.curves == Curves::Datagrams
                && self.conn.datagram_send_buffer_space() < m.len() + 64
            {
                // Full: the next acknowledgement or tick tries again.
                self.cursor = at;
                return;
            }
            let chain = self.chains.entry(topic).or_default();
            chain.key.sent(&m, now, &self.c);
            if !m.key
                && let Some(b) = &base
                && chain
                    .out
                    .last()
                    .is_some_and(|x| x.frame.stamp.seq > b.stamp.seq)
            {
                add(&self.c.base_older, 1);
            }
            let bytes = match m.parts.as_slice() {
                [t, b] => {
                    let mut v = Vec::with_capacity(1 + t.len() + b.len());
                    v.push(t.len() as u8);
                    v.extend_from_slice(t);
                    v.extend_from_slice(b);
                    v
                }
                [one] => one.clone(),
                _ => unreachable!("one or two parts"),
            };
            self.go(topic, frame, put, bytes, charge, false).await;
            self.cursor = at + 1;
        }
    }

    async fn go(
        &mut self,
        topic: Topic,
        frame: Arc<CodedFrame>,
        put: u64,
        bytes: Vec<u8>,
        charge: u64,
        reliable: bool,
    ) {
        self.order += 1;
        let order = self.order;
        let fits = !reliable
            && self.q.curves == Curves::Datagrams
            && self
                .conn
                .max_datagram_size()
                .is_some_and(|m| bytes.len() <= m);
        let stream = if fits {
            if self.conn.send_datagram(bytes.into()).is_err() {
                add(&self.c.refused, 1);
            }
            add(&self.c.datagrams, 1);
            None
        } else {
            let s = self.stream(&bytes, false).await;
            if let Some(s) = &s
                && self.q.curves == Curves::Streams
            {
                let (done, tx) = (s.stopped(), self.acks.clone());
                tokio::spawn(async move {
                    if matches!(done.await, Ok(None)) {
                        let _ = tx.send((topic, order));
                    }
                });
            }
            s
        };
        self.in_flight += charge;
        let chain = self.chains.entry(topic).or_default();
        chain.sent = put;
        chain.out.push(Out {
            order,
            seq: frame.stamp.seq,
            put,
            charge,
            at: Instant::now(),
            stream,
            frame,
        });
    }

    /// The receiver has frame `i` of the topic's outstanding ones: it is the next base, and
    /// every older one is pointless.
    fn has(&mut self, topic: Topic, find: impl Fn(&Out) -> bool) {
        let Some(chain) = self.chains.get_mut(&topic) else {
            return;
        };
        let Some(i) = chain.out.iter().position(find) else {
            return;
        };
        for (j, mut x) in chain.out.drain(..=i).enumerate() {
            self.in_flight -= x.charge;
            if j < i
                && let Some(s) = &mut x.stream
                && s.reset(VarInt::from_u32(0)).is_ok()
            {
                add(&self.c.resets, 1);
            }
            if j == i {
                chain.acked = Some(x.frame);
            }
        }
    }

    fn acked(&mut self, d: &[u8]) {
        if d.first() != Some(&ACK) || !(d.len() - 1).is_multiple_of(6) {
            return;
        }
        for x in d[1..].chunks_exact(6) {
            let number = usize::from(u16::from_le_bytes([x[0], x[1]]));
            let seq = u32::from_le_bytes([x[2], x[3], x[4], x[5]]);
            if let Some(&t) = self.numbers.get(number) {
                self.has(t, |o| o.seq as u32 == seq);
            }
        }
    }

    /// Datagram mode: the topic's newest frame, if the network lost it and no newer one is
    /// coming, goes again on a stream. Without this the last frame of a stopped measurement
    /// could be missing for good.
    async fn repair(&mut self) {
        if self.q.curves != Curves::Datagrams {
            return;
        }
        let (now, patience) = (Instant::now(), self.patience());
        let lost: Vec<Topic> = self
            .chains
            .iter()
            .filter(|(_, c)| {
                c.out.last().is_some_and(|x| {
                    x.stream.is_none() && x.put == c.sent && now.duration_since(x.at) > patience
                })
            })
            .map(|(t, _)| *t)
            .collect();
        for t in lost {
            let Some(chain) = self.chains.get_mut(&t) else {
                continue;
            };
            let freed: u64 = chain
                .out
                .iter()
                .filter(|x| x.stream.is_none())
                .map(|x| x.charge)
                .sum();
            let Some(last) = chain.out.last().map(|x| (Arc::clone(&x.frame), x.put)) else {
                continue;
            };
            chain.out.retain(|x| x.stream.is_some());
            self.in_flight -= freed;
            let base = chain.acked.clone();
            let m = self
                .enc
                .form(&last.0, base.as_deref(), &chain.key, None, now);
            let charge = u64::from(frame_charge(m.len()));
            add(&self.c.resent, 1);
            let bytes = m.parts.concat();
            self.go(t, last.0, last.1, bytes, charge, true).await;
        }
    }
}

/// Requests the consumer sends on its one stream: `[u16 length][ac2's data request]`.
async fn requests(conn: Connection, tx: mpsc::UnboundedSender<DataUp>) {
    let Ok(mut s) = conn.accept_uni().await else {
        return;
    };
    loop {
        let mut n = [0; 2];
        if s.read_exact(&mut n).await.is_err() {
            return;
        }
        let mut b = vec![0; usize::from(u16::from_le_bytes(n))];
        if s.read_exact(&mut b).await.is_err() {
            return;
        }
        if let Ok(r) = decode_data_request(&b) {
            let _ = tx.send(r.msg);
        }
    }
}

fn path(conn: &Connection, c: &Counters) {
    let s = conn.stats().path;
    c.cwnd.store(s.cwnd, Relaxed);
    c.rtt_us.store(s.rtt.as_micros() as u64, Relaxed);
    c.quic_lost_packets.store(s.lost_packets, Relaxed);
    c.mtu.store(u64::from(s.current_mtu), Relaxed);
}

/// Serves one connection until it closes.
pub async fn serve(
    conn: Connection,
    q: Quic,
    o: Options,
    c: Arc<Counters>,
    mut items: mpsc::UnboundedReceiver<Item>,
) {
    let (up_tx, mut up) = mpsc::unbounded_channel();
    tokio::spawn(requests(conn.clone(), up_tx));
    let (acks, mut acked) = mpsc::unbounded_channel();
    let mut s = Session {
        enc: Enc::new(o.format),
        conn: conn.clone(),
        q,
        o,
        c: Arc::clone(&c),
        slots: Slots::default(),
        chains: HashMap::new(),
        numbers: Vec::new(),
        topics: HashSet::new(),
        in_flight: 0,
        cursor: 0,
        order: 0,
        acks,
    };
    let mut channels = Vec::new();
    // The first request says what the consumer is: audio is a rig's, frames an app's.
    while let Some(m) = up.recv().await {
        if let DataUp::Subscribe {
            sub: Subscription::Topic(t),
        } = m
        {
            if let Topic::Audio { channel } = t {
                channels.push(channel);
            } else {
                s.topics.insert(t);
            }
        }
        if up.is_empty() && !(channels.is_empty() && s.topics.is_empty()) {
            break;
        }
    }
    if !channels.is_empty() {
        audio(conn, q, o, c, items, channels, up).await;
        return;
    }
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            i = items.recv() => match i {
                Some(i) => {
                    let mut next = Some(i);
                    while let Some(i) = next {
                        if let Item::Frame(f) = i {
                            add(&c.put, 1);
                            let old = s.slots.map.get(&f.topic).map(|x| x.put);
                            if let Some(p) = old
                                && s.topics.contains(&f.topic)
                                && s.chains.get(&f.topic).is_none_or(|c| c.sent != p)
                            {
                                add(&c.replaced, 1);
                            }
                            s.slots.put(f);
                        }
                        next = items.try_recv().ok();
                    }
                }
                None => break,
            },
            Some((t, order)) = acked.recv() => {
                s.has(t, |o| o.order == order);
                while let Ok((t, order)) = acked.try_recv() {
                    s.has(t, |o| o.order == order);
                }
            }
            d = s.conn.read_datagram() => match d {
                Ok(d) => s.acked(&d),
                Err(_) => break,
            },
            Some(m) = up.recv() => match m {
                DataUp::Keyframe { topic } => {
                    s.chains.entry(topic).or_default().key.ask(Instant::now(), &c);
                }
                DataUp::Subscribe { sub: Subscription::Topic(t) } => { s.topics.insert(t); }
                _ => {}
            },
            _ = tick.tick() => {
                s.repair().await;
                path(&s.conn, &c);
            }
        }
        s.serve().await;
    }
}

/// `[u32 length][message]`, the framing of an ordered stream.
fn framed(m: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + m.len());
    v.extend_from_slice(&(m.len() as u32).to_le_bytes());
    v.extend_from_slice(m);
    v
}

fn audio_message(format: Format, ch: u16, k: u64) -> Vec<u8> {
    let h = content::audio_header(k);
    let s = content::samples(ch, k);
    match format {
        Format::Flat => flat::encode_audio(ch, 0, &h, &s),
        Format::Today => {
            let t = Topic::Audio { channel: ch }.to_bytes();
            let head = encode_audio_header(&h).expect("header");
            let mut v = Vec::with_capacity(3 + t.len() + head.len() + s.len());
            v.push(t.len() as u8);
            v.extend_from_slice(&t);
            v.extend_from_slice(&(head.len() as u16).to_le_bytes());
            v.extend_from_slice(&head);
            v.extend_from_slice(&s);
            v
        }
    }
}

async fn audio(
    conn: Connection,
    q: Quic,
    o: Options,
    c: Arc<Counters>,
    mut items: mpsc::UnboundedReceiver<Item>,
    mut channels: Vec<u16>,
    mut up: mpsc::UnboundedReceiver<DataUp>,
) {
    if q.audio == AudioMode::Ordered {
        // What an ordered stream has not had acknowledged is bounded here: the block after
        // it waits in our FIFO, where the oldest can still be dropped.
        conn.set_send_window(u64::from(o.window));
    }
    let mut streams: HashMap<u16, SendStream> = HashMap::new();
    let mut fifo: VecDeque<(u16, Vec<u8>)> = VecDeque::new();
    let mut queued = 0u64;
    let mut in_flight = 0u64;
    let (done_tx, mut done) = mpsc::unbounded_channel::<u64>();
    // The block being written to its ordered stream, and how far.
    let mut part: Option<(u16, Vec<u8>, usize)> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut described = HashSet::new();
    loop {
        while let Ok(m) = up.try_recv() {
            if let DataUp::Subscribe {
                sub: Subscription::Topic(Topic::Audio { channel }),
            } = m
                && !channels.contains(&channel)
            {
                channels.push(channel);
            }
        }
        for &ch in &channels {
            if !described.insert(ch) {
                continue;
            }
            let d = flat::encode_audio_desc(ch, 0, ch, &content::audio_header(0));
            let Ok(mut s) = conn.open_uni().await else {
                return;
            };
            if q.audio == AudioMode::Ordered {
                if o.format == Format::Flat {
                    let _ = s.write_all(&framed(&d)).await;
                }
                streams.insert(ch, s);
            } else if o.format == Format::Flat {
                let _ = s.write_all(&d).await;
                let _ = s.finish();
            }
        }
        // What may go now.
        if q.audio == AudioMode::Blocks {
            while let Some((_, m)) = fifo.front() {
                let n = u64::from(frame_charge(m.len()));
                if in_flight > 0 && in_flight + n > u64::from(o.window) {
                    break;
                }
                let Some((_, m)) = fifo.pop_front() else {
                    break;
                };
                queued -= n;
                let Ok(mut s) = conn.open_uni().await else {
                    return;
                };
                if s.write_all(&m).await.is_err() {
                    return;
                }
                let _ = s.finish();
                add(&c.audio_blocks, 1);
                add(&c.audio_bytes, m.len() as u64);
                in_flight += n;
                let (end, tx) = (s.stopped(), done_tx.clone());
                tokio::spawn(async move {
                    let _ = end.await;
                    let _ = tx.send(n);
                });
            }
        } else if part.is_none()
            && let Some((ch, m)) = fifo.pop_front()
        {
            queued -= u64::from(frame_charge(m.len()));
            add(&c.audio_blocks, 1);
            add(&c.audio_bytes, m.len() as u64);
            part = Some((ch, framed(&m), 0));
        }
        let write = async {
            match &part {
                Some((ch, m, at)) => match streams.get_mut(ch) {
                    Some(s) => s.write(&m[*at..]).await.ok(),
                    None => None,
                },
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            n = write => {
                let Some(n) = n else { return };
                if let Some((_, m, at)) = &mut part {
                    *at += n;
                    if *at == m.len() {
                        part = None;
                    }
                }
            }
            i = items.recv() => {
                let Some(i) = i else { return };
                if let Item::Audio(k) = i {
                    for &ch in &channels {
                        let m = audio_message(o.format, ch, k);
                        let n = u64::from(frame_charge(m.len()));
                        while !fifo.is_empty() && queued + n > u64::from(o.window) {
                            if let Some((_, old)) = fifo.pop_front() {
                                queued -= u64::from(frame_charge(old.len()));
                                add(&c.audio_dropped, 1);
                            }
                        }
                        fifo.push_back((ch, m));
                        queued += n;
                    }
                }
            }
            Some(n) = done.recv() => in_flight -= n,
            _ = conn.closed() => return,
            _ = tick.tick() => path(&conn, &c),
        }
    }
}

/// What one connection takes.
pub enum Taker {
    Frames(Rx),
    Audio(AudioRx),
}

async fn say(s: &mut SendStream, m: DataUp) {
    let b = encode_data_request(&DataRequest::new(m)).expect("request");
    let mut v = (b.len() as u16).to_le_bytes().to_vec();
    v.extend_from_slice(&b);
    let _ = s.write_all(&v).await;
}

/// Follows until the connection closes or `stop` resolves.
pub async fn follow(
    conn: Connection,
    q: Quic,
    subs: Vec<Topic>,
    window: u32,
    mut taker: Taker,
    seen: SharedSeen,
) {
    seen.lock()
        .expect("not poisoned")
        .connected_ns
        .get_or_insert(now_ns());
    let Ok(mut out) = conn.open_uni().await else {
        return;
    };
    say(&mut out, DataUp::Window { bytes: window }).await;
    for t in subs {
        say(
            &mut out,
            DataUp::Subscribe {
                sub: Subscription::Topic(t),
            },
        )
        .await;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let many = matches!(taker, Taker::Audio(_)) && q.audio == AudioMode::Ordered;
    {
        let (conn, tx) = (conn.clone(), tx.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    if !many {
                        // A reset stream ends in an error: nothing of it is used.
                        if let Ok(m) = s.read_to_end(LIMIT).await {
                            let _ = tx.send(m);
                        }
                        return;
                    }
                    loop {
                        let mut n = [0; 4];
                        if s.read_exact(&mut n).await.is_err() {
                            return;
                        }
                        let n = u32::from_le_bytes(n) as usize;
                        if n > LIMIT {
                            return;
                        }
                        let mut m = vec![0; n];
                        if s.read_exact(&mut m).await.is_err() {
                            return;
                        }
                        let _ = tx.send(m);
                    }
                });
            }
        });
    }
    if q.curves == Curves::Datagrams && matches!(taker, Taker::Frames(_)) {
        let (conn, tx) = (conn.clone(), tx.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                let _ = tx.send(d.to_vec());
            }
        });
    }
    let mut early: Vec<Vec<u8>> = Vec::new();
    loop {
        let m = tokio::select! {
            m = rx.recv() => m,
            _ = conn.closed() => return,
        };
        let mut next = m;
        while let Some(m) = next {
            match &mut taker {
                Taker::Frames(r) => r.message(m),
                Taker::Audio(a) => take_audio(a, m, &mut early),
            }
            next = rx.try_recv().ok();
        }
        if let Taker::Frames(r) = &mut taker {
            for topic in std::mem::take(&mut r.asks) {
                say(&mut out, DataUp::Keyframe { topic }).await;
            }
            if q.curves == Curves::Datagrams {
                // The newest of every topic that moved lately, so a lost acknowledgement is
                // covered by the next one.
                let now = now_ns();
                let mut v = vec![ACK];
                for (n, (seq, at)) in &r.acks {
                    if now - at < 100_000_000 {
                        v.extend_from_slice(&n.to_le_bytes());
                        v.extend_from_slice(&seq.to_le_bytes());
                    }
                }
                let _ = conn.send_datagram(v.into());
            }
        }
    }
}

fn take_audio(a: &mut AudioRx, m: Vec<u8>, early: &mut Vec<Vec<u8>>) {
    let one = |a: &mut AudioRx, m: &[u8]| match a.format {
        Format::Flat => a.parts(&[m]),
        Format::Today => {
            let split = || {
                let n = usize::from(*m.first()?);
                let h = m.get(1 + n..3 + n)?;
                let h = usize::from(u16::from_le_bytes([h[0], h[1]]));
                Some([
                    m.get(1..1 + n)?,
                    m.get(3 + n..3 + n + h)?,
                    m.get(3 + n + h..)?,
                ])
            };
            a.parts(&split().unwrap_or([&[], &[], &[]]))
        }
    };
    if !one(a, &m) {
        // A block overtook its description: kept until that is here.
        if early.len() < 256 {
            early.push(m);
        }
    } else if !early.is_empty() {
        let all = std::mem::take(early);
        for m in all {
            if !one(a, &m) {
                early.push(m);
            }
        }
    }
}
