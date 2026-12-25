//! Data subscriptions and the latest-frame view (Q2).
//!
//! The data DEALER is never read frame by frame. [`DataState::drain`] reads everything
//! queued (until EAGAIN, bounded) and applies it in order: frames of one topic arrive in
//! send order over the one connection, each a keyframe or a delta on the frame before it.
//! A delta applies only on the exact frame it names as its base and only if the result
//! matches its CRC; otherwise it is refused, the last applied frame is kept, and a keyframe
//! is asked for at most once per [`KEYFRAME_ASK_GAP`]. From the refusal until a keyframe
//! applies the topic is [`TopicFrame::broken`] and STALE (drawn dimmed): the kept frame is
//! the one before the loss, so it is never shown as live, and never a curve built on the
//! wrong base. The daemon sends a keyframe at least every 500 ms per subscriber regardless,
//! so a lost request costs at most that. A delta with no frame held yet
//! waits for the keyframe its subscription brings without asking. Values are built only
//! for the newest frame per topic of a drain. Malformed frames are counted, frames of older
//! stream epochs or another daemon incarnation discarded.
//!
//! Flow control (`docs/protocol.md` §5.8): the connection states its window, and every
//! drain returns credit for what it read, so the daemon sends this consumer what it takes:
//! a consumer that drains rarely (a slow display, a starved link) receives the newest frame
//! of each topic in turn instead of a backlog. A reconnect is a new connection to the
//! daemon, which knows nothing of it: the window and every subscription are stated again
//! as the socket monitor reports the new handshake, and when the daemon asks (`rejoin`).
//!
//! A consumer can sleep until data is queued instead of polling: see
//! [`crate::Client::data_changed`] and [`crate::Client::wait_data`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ac2_proto::flow::{FLOW_TOPIC, frame_charge, outside_window};
use ac2_proto::frame::{FrameStamp, MAX_PARTS};
use ac2_proto::units::{DaemonIncarnation, StreamEpoch};
use ac2_proto::{
    CodedFrame, DataRefusal, DataRequest, DataUp, FlowNotice, Frame, GridId, Subscription, Topic,
    WireFrame, decode_notice, decode_wire, encode_data_request,
};
use ac2_zmq::{Monitor, MonitorEvent, Part, Socket};

use crate::error::ClientError;
use crate::mirror::MirrorView;
use crate::refusal::DataRefusals;

/// No new frame on a topic for this long, or a frame older than this: STALE.
pub const STALE_AFTER: Duration = Duration::from_secs(1);
/// The same for the streams that come once a second by design
/// ([`ac2_proto::Stream::once_a_second`]: `leq`, `band_leq`): three missed.
pub const STALE_AFTER_LEQ: Duration = Duration::from_secs(3);

/// When a topic's newest frame counts as stale.
pub fn stale_after(t: &Topic) -> Duration {
    match t {
        Topic::Data { stream, .. } if stream.once_a_second() => STALE_AFTER_LEQ,
        _ => STALE_AFTER,
    }
}

/// Whether a topic's newest frame is STALE: the daemon not responding, or no new frame or a
/// frame age past the topic's threshold ([`stale_after`]).
pub fn is_stale(t: &Topic, responding: bool, since_new: Duration, age: Option<f64>) -> bool {
    let after = stale_after(t);
    !responding || since_new > after || age.is_some_and(|a| a > after.as_secs_f64())
}

/// Most messages read by one drain; bounds the time spent when the publisher outpaces us.
pub const DRAIN_LIMIT: usize = 4096;

/// Shortest interval between two keyframe requests for one topic: the daemon's refresh
/// interval, so a receiver asks at most as often as an unchanged result is re-sent.
pub const KEYFRAME_ASK_GAP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
struct Kept {
    /// Topic text, made once per topic and shared with every [`Latest`] built from it.
    name: Arc<str>,
    /// The frame applied last, as codes: the base of the next delta.
    coded: CodedFrame,
    /// Its values; `None` until the first applied frame has been built.
    frame: Option<Arc<Frame>>,
    /// Applied since its values were last built.
    fresh: bool,
    /// When a newer `seq` than the one before was last applied.
    received: Instant,
    /// When a keyframe was last asked for.
    asked_at: Option<Instant>,
    /// A delta was refused since the frame applied last: the chain waits for a keyframe.
    broken: bool,
}

/// Owner of the data DEALER, the subscriptions and the decoded frames.
#[derive(Debug)]
pub(crate) struct DataState {
    sock: Socket,
    /// The DEALER's connection events: a new handshake is a new peer to the daemon.
    monitor: Monitor,
    window: u32,
    subs: HashMap<Subscription, usize>,
    kept: HashMap<Topic, Kept>,
    malformed: u64,
    discarded: u64,
    refused: u64,
    /// Bytes received from the daemon ([`ClientConfig::received_bytes`](crate::ClientConfig)).
    received: Arc<AtomicU64>,
    /// Read and not yet credited: frame bytes (as charged), and messages outside the window.
    owed: (u32, u32),
    /// Topics whose chain broke: a keyframe request is due.
    asks: Vec<Topic>,
    /// Log every data frame read ([`crate::ClientConfig::record_arrivals`]).
    record: bool,
    /// When the data DEALER last read anything, or last stated everything.
    heard: Instant,
    /// Where the daemon's refusal of this connection is held ([`crate::refusal`]).
    refusals: Arc<DataRefusals>,
    /// Arrivals read by [`DataState::refusal`], handed to the next drain.
    carried: Vec<Arrival>,
}

/// Silence on the data DEALER after which the daemon is told everything again. A daemon
/// that knows a connection sends it something at least once a second (a `ka` when nothing
/// else), so three missed seconds mean it may hold nothing for it: a reconnect whose
/// handshake the monitor did not report (its event queue full, or a transport that
/// reports none). Stating it again to a daemon that does know it changes nothing.
pub(crate) const SILENT_RESTATE: Duration = Duration::from_secs(3);

/// One data frame as a drain read it ([`crate::ClientConfig::record_arrivals`]).
#[derive(Debug, Clone)]
pub struct Arrival {
    /// Topic.
    pub topic: Topic,
    /// The frame's `seq`.
    pub seq: u64,
    /// A keyframe, not a delta.
    pub keyframe: bool,
    /// Stamp of the frame it became; `None` when it was not applied (a delta on another
    /// base or failing its CRC, a frame of an older epoch or incarnation, a delta before
    /// the first keyframe).
    pub stamp: Option<FrameStamp>,
    /// Message bytes, all parts, as ZeroMQ delivered them (no CURVE or TCP overhead).
    pub bytes: usize,
    /// When the drain read it (local monotonic clock).
    pub at: Instant,
    /// The same instant on the local wall clock, ns since the Unix epoch.
    pub wall_ns: i128,
}

/// The newest frame of one topic.
#[derive(Debug, Clone)]
pub struct TopicFrame {
    /// Topic.
    pub topic: Topic,
    /// Frame.
    pub frame: Arc<Frame>,
    /// When the drain read it off the socket (local monotonic clock); frames of one drain
    /// each have their own, in the order they were read.
    pub received: Instant,
    /// Time from `received` of the newest `seq` on this topic to the drain's `now`; zero
    /// for a frame read after `now`, during that drain.
    pub since_new: Duration,
    /// Frame age, `now_local + offset − capture_wall_ns`, seconds; `None` until a keepalive
    /// gave a clock offset.
    pub age: Option<f64>,
    /// STALE (Q2): no new frame for 1 s, age above 1 s (3 s for the once-a-second `leq` and
    /// `band_leq`, [`stale_after`]), the daemon not responding, or [`Self::broken`].
    pub stale: bool,
    /// A delta after `frame` was lost or refused and no keyframe has applied since: `frame`
    /// is the last one received whole, not the newest the daemon sent.
    pub broken: bool,
}

/// Result of one drain.
#[derive(Debug, Clone, Default)]
pub struct Latest {
    /// Newest frame per topic, by topic text.
    pub frames: BTreeMap<Arc<str>, TopicFrame>,
    /// Messages read by this drain (including superseded ones, which are never decoded).
    pub read: usize,
    /// Malformed frames dropped since the client started.
    pub malformed_total: u64,
    /// Frames of an older epoch or another incarnation discarded since the client started.
    pub discarded_total: u64,
    /// Deltas refused since the client started: not on the frame held, or not matching
    /// their CRC.
    pub refused_total: u64,
    /// The daemon's keepalives arrive.
    pub responding: bool,
    /// Every data frame this drain read, in order; empty unless
    /// [`crate::ClientConfig::record_arrivals`].
    pub arrivals: Vec<Arrival>,
}

/// Topic text without a heap allocation (every topic is far shorter than the buffer).
struct TopicText {
    buf: [u8; 64],
    len: usize,
}

impl std::fmt::Write for TopicText {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(std::fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl Latest {
    /// The frame of `topic`.
    pub fn get(&self, topic: &Topic) -> Option<&TopicFrame> {
        let mut t = TopicText {
            buf: [0; 64],
            len: 0,
        };
        if write!(t, "{topic}").is_ok() {
            let s = std::str::from_utf8(&t.buf[..t.len]).ok()?;
            self.frames.get(s)
        } else {
            self.frames.get(topic.to_string().as_str())
        }
    }

    /// Every grid referenced by a kept frame.
    pub fn grid_ids(&self) -> BTreeSet<GridId> {
        self.frames
            .values()
            .filter_map(|f| f.frame.stamp.grid_id)
            .collect()
    }
}

fn current(s: &FrameStamp, inc: Option<DaemonIncarnation>, epoch: Option<StreamEpoch>) -> bool {
    inc.is_none_or(|i| s.daemon_incarnation == i) && epoch.is_none_or(|e| s.stream_epoch >= e)
}

/// Frame age in seconds at local wall time `now_wall_ns`, given the `daemon − local` offset.
pub fn frame_age(f: &Frame, now_wall_ns: i128, offset_ns: Option<i128>) -> Option<f64> {
    let off = offset_ns?;
    let age_ns = now_wall_ns + off - i128::from(f.stamp.capture_wall_ns.0);
    Some(age_ns as f64 / 1e9)
}

fn decode(parts: &[Part]) -> Option<WireFrame> {
    let mut refs: [&[u8]; MAX_PARTS] = [&[]; MAX_PARTS];
    if parts.len() > refs.len() {
        return None;
    }
    for (r, p) in refs.iter_mut().zip(parts) {
        *r = p;
    }
    decode_wire(&refs[..parts.len()]).ok()
}

/// Whether a keyframe of stamp `s` replaces the frame held (`held`): a newer `seq`, or
/// another incarnation or epoch.
fn newer(s: &FrameStamp, held: &FrameStamp) -> bool {
    s.daemon_incarnation != held.daemon_incarnation
        || s.stream_epoch != held.stream_epoch
        || s.seq > held.seq
}

/// Sends `msg` on a data DEALER without blocking. A message that finds the queue full is
/// dropped: the queue fills only while the connection is down, and the next connection is
/// a new peer, which is told everything again.
pub(crate) fn send_up(sock: &Socket, msg: DataUp) -> Result<(), ClientError> {
    let b = encode_data_request(&DataRequest::new(msg))
        .map_err(|e| ClientError::Invalid(format!("data request: {e}")))?;
    match sock.try_send(&[b]) {
        Ok(()) | Err(ac2_zmq::Error::WouldBlock) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Whether a monitor reported a completed handshake (draining what it holds).
pub(crate) fn handshook(m: &Monitor) -> bool {
    let mut seen = false;
    while let Ok(Some(ev)) = m.try_recv() {
        seen |= ev.event == MonitorEvent::HandshakeSucceeded;
    }
    seen
}

impl DataState {
    /// Over `sock`, a DEALER connected to the data endpoint, granting `window` bytes.
    pub(crate) fn new(
        sock: Socket,
        monitor: Monitor,
        window: u32,
        received: Arc<AtomicU64>,
        record: bool,
        refusals: Arc<DataRefusals>,
    ) -> Result<Self, ClientError> {
        send_up(&sock, DataUp::Window { bytes: window })?;
        Ok(Self {
            sock,
            monitor,
            window,
            received,
            subs: HashMap::new(),
            kept: HashMap::new(),
            malformed: 0,
            discarded: 0,
            refused: 0,
            owed: (0, 0),
            asks: Vec::new(),
            record,
            heard: Instant::now(),
            refusals,
            carried: Vec::new(),
        })
    }

    /// The window and every subscription, to a daemon that knows nothing of this
    /// connection.
    fn restate(&mut self) -> Result<(), ClientError> {
        send_up(&self.sock, DataUp::Window { bytes: self.window })?;
        for s in self.subs.keys() {
            send_up(&self.sock, DataUp::Subscribe { sub: *s })?;
        }
        Ok(())
    }

    fn credit(&mut self) -> Result<(), ClientError> {
        let (bytes, events) = std::mem::take(&mut self.owed);
        if bytes > 0 || events > 0 {
            send_up(&self.sock, DataUp::Credit { bytes, events })?;
        }
        Ok(())
    }

    fn wants(&self, t: &Topic) -> bool {
        self.subs.keys().any(|s| s.matches(t))
    }

    /// One message, in order: a keyframe replaces the frame held, a delta applies on it.
    /// Returns the stamp of the frame held after it, if it was applied.
    fn apply(&mut self, w: WireFrame, view: &MirrorView, now: Instant) -> Option<FrameStamp> {
        let topic = w.topic();
        match w {
            WireFrame::Key(k) => {
                if !current(&k.stamp, view.incarnation, view.stream_epoch) {
                    self.discarded += 1;
                    return None;
                }
                let stamp = k.stamp;
                match self.kept.get_mut(&topic) {
                    Some(kp) => {
                        let bump = newer(&k.stamp, &kp.coded.stamp);
                        // The same frame again (a subscriber joined): nothing new to draw,
                        // unless it came with an array or peaks it did not have.
                        if bump || k.stamp.seq == kp.coded.stamp.seq {
                            kp.fresh |=
                                bump || k.arrays != kp.coded.arrays || k.meta != kp.coded.meta;
                            kp.coded = k;
                            kp.broken = false;
                            if bump {
                                kp.received = now;
                            }
                            return Some(stamp);
                        }
                        None
                    }
                    None => {
                        self.kept.insert(
                            topic,
                            Kept {
                                name: Arc::from(topic.to_string()),
                                coded: k,
                                frame: None,
                                fresh: true,
                                received: now,
                                asked_at: None,
                                broken: false,
                            },
                        );
                        Some(stamp)
                    }
                }
            }
            WireFrame::Delta(d) => {
                // No frame held yet: the keyframe the subscription brings is on its way.
                let kp = self.kept.get_mut(&topic)?;
                match d.apply(&kp.coded) {
                    Ok(c) => {
                        // A standing frame sent again with other peaks is no newer.
                        if newer(&c.stamp, &kp.coded.stamp) {
                            kp.received = now;
                        }
                        kp.coded = c;
                        kp.fresh = true;
                        Some(kp.coded.stamp)
                    }
                    Err(_) => {
                        self.refused += 1;
                        kp.broken = true;
                        if kp
                            .asked_at
                            .is_none_or(|t| now.saturating_duration_since(t) >= KEYFRAME_ASK_GAP)
                        {
                            kp.asked_at = Some(now);
                            self.asks.push(topic);
                        }
                        None
                    }
                }
            }
        }
    }

    /// The data DEALER, for waiting on it.
    pub(crate) fn socket(&self) -> &Socket {
        &self.sock
    }

    /// The DEALER's monitor, for waiting on it: a new connection is to be told everything.
    pub(crate) fn monitor_socket(&self) -> &Socket {
        self.monitor.socket()
    }

    pub(crate) fn subscribe(&mut self, sub: Subscription) -> Result<(), ClientError> {
        let n = self.subs.entry(sub).or_insert(0);
        *n += 1;
        if *n == 1 {
            send_up(&self.sock, DataUp::Subscribe { sub })?;
        }
        Ok(())
    }

    pub(crate) fn unsubscribe(&mut self, sub: Subscription) -> Result<(), ClientError> {
        let Some(n) = self.subs.get_mut(&sub) else {
            return Err(ClientError::Invalid(format!(
                "not subscribed to {:?}",
                String::from_utf8_lossy(&sub.prefix())
            )));
        };
        *n -= 1;
        if *n > 0 {
            return Ok(());
        }
        self.subs.remove(&sub);
        // What is still queued under it is skipped as it is read.
        send_up(&self.sock, DataUp::Unsubscribe { sub })?;
        let subs = &self.subs;
        self.kept.retain(|t, _| subs.keys().any(|s| s.matches(t)));
        Ok(())
    }

    /// The daemon's standing refusal of this connection, after reading what is queued: only a
    /// drain sees the traffic that ends a refusal, and a caller asking why it is not served
    /// may have no consumer draining. What the read applied stays kept for the next drain,
    /// its arrivals included.
    pub(crate) fn refusal(
        &mut self,
        view: &MirrorView,
        now: Instant,
        now_wall_ns: i128,
    ) -> Option<DataRefusal> {
        self.refusals.data.get()?;
        let mut read = Latest::default();
        // Any failure of the read leaves the refusal as it stood, which is the answer.
        let _ = self.drain(view, now, now_wall_ns, &mut read);
        self.carried = read.arrivals;
        self.refusals.data.get()
    }

    /// Drains the DEALER into `out`: applies every message in order, builds the values of
    /// the newest frame per topic, and recomputes age and STALE of every kept frame at
    /// `now`, the instant the drain began; each frame read is stamped with its own read
    /// time. `out` is updated in place, so a caller that keeps it reuses its map and topic
    /// names. Credit for what was read goes back before it returns, and keyframe requests
    /// for chains that broke.
    pub(crate) fn drain(
        &mut self,
        view: &MirrorView,
        now: Instant,
        now_wall_ns: i128,
        out: &mut Latest,
    ) -> Result<(), ClientError> {
        let inc = view.incarnation;
        let epoch = view.stream_epoch;
        if handshook(&self.monitor) {
            self.restate()?;
            self.heard = now;
        }
        let mut read = 0;
        out.arrivals.clear();
        out.arrivals.append(&mut self.carried);
        while read < DRAIN_LIMIT {
            let Some(parts) = self.sock.try_recv_parts()? else {
                break;
            };
            read += 1;
            self.heard = now;
            let bytes: usize = parts.iter().map(|p| p.len()).sum();
            self.received.fetch_add(bytes as u64, Ordering::Relaxed);
            let Some(first) = parts.first() else { continue };
            // Credit on receipt: a frame refused below still took its share of the link.
            // Anything but a notice is the daemon serving this connection: admitted.
            if &first[..] != FLOW_TOPIC {
                self.refusals.data.clear();
            }
            if outside_window(first) {
                self.owed.1 = self.owed.1.saturating_add(1);
                if &first[..] == FLOW_TOPIC
                    && let Some(body) = parts.get(1)
                {
                    match decode_notice(body) {
                        Ok(FlowNotice::Rejoin) => self.restate()?,
                        Ok(FlowNotice::Refused { reason }) => self.refusals.data.set(reason),
                        _ => {}
                    }
                }
                // The keepalives a quiet connection is sent are not read.
                continue;
            }
            self.owed.0 = self.owed.0.saturating_add(frame_charge(bytes));
            if self.owed.0 >= self.window / 2 {
                // The daemon may be waiting for this credit; it need not wait for the drain.
                self.credit()?;
            }
            // Queued before an unsubscribe went out: skipped.
            match Topic::parse(first) {
                Ok(t) if self.wants(&t) => {}
                _ => continue,
            }
            match decode(&parts) {
                Some(w) => {
                    // Each frame's own read time, not the drain's `now`: a drain can hold
                    // several, and one that reached the socket while the drain ran was read
                    // after `now` — stamping it `now` would date it before it was read.
                    let at = Instant::now();
                    if self.record {
                        let wall_ns = crate::io::wall_ns();
                        let (topic, keyframe) = (w.topic(), matches!(w, WireFrame::Key(_)));
                        let seq = w.seq();
                        let stamp = self.apply(w, view, at);
                        out.arrivals.push(Arrival {
                            topic,
                            seq,
                            keyframe,
                            stamp,
                            bytes,
                            at,
                            wall_ns,
                        });
                    } else {
                        self.apply(w, view, at);
                    }
                }
                None => self.malformed += 1,
            }
        }
        if now.saturating_duration_since(self.heard) >= SILENT_RESTATE {
            self.restate()?;
            self.heard = now;
        }
        self.credit()?;
        // A chain that broke: its next frame as a keyframe. Not waited for; a lost request
        // is asked again after `KEYFRAME_ASK_GAP` while deltas keep failing.
        for topic in std::mem::take(&mut self.asks) {
            send_up(&self.sock, DataUp::Keyframe { topic })?;
        }
        // Refused, the connection is served no frame: a consumer waiting for one is told why
        // instead of waiting out its own deadline.
        if let Some(r) = self.refusals.data.get() {
            return Err(r.into());
        }

        // Values only for the newest frame of each topic.
        for kp in self.kept.values_mut().filter(|k| k.fresh) {
            kp.fresh = false;
            match kp.coded.to_frame() {
                Ok(f) => kp.frame = Some(Arc::new(f)),
                Err(_) => self.malformed += 1,
            }
        }

        // Kept frames from an older epoch or another incarnation go too.
        let before = self.kept.len();
        self.kept.retain(|_, k| current(&k.coded.stamp, inc, epoch));
        self.discarded += (before - self.kept.len()) as u64;

        let responding = view.responding(now);
        out.frames
            .retain(|_, tf| self.kept.get(&tf.topic).is_some_and(|k| k.frame.is_some()));
        for (topic, k) in &self.kept {
            let Some(frame) = &k.frame else { continue };
            let since_new = now.saturating_duration_since(k.received);
            let age = frame_age(frame, now_wall_ns, view.clock_offset_ns);
            let stale = k.broken || is_stale(topic, responding, since_new, age);
            let tf = TopicFrame {
                topic: *topic,
                frame: frame.clone(),
                received: k.received,
                since_new,
                age,
                stale,
                broken: k.broken,
            };
            match out.frames.get_mut(&*k.name) {
                Some(slot) => *slot = tf,
                None => {
                    out.frames.insert(k.name.clone(), tf);
                }
            }
        }
        out.read = read;
        out.malformed_total = self.malformed;
        out.discarded_total = self.discarded;
        out.refused_total = self.refused;
        out.responding = responding;
        Ok(())
    }
}

#[cfg(test)]
mod stale_tests {
    use super::*;
    use ac2_proto::Stream;
    use ac2_proto::units::MeasId;

    fn topic(stream: Stream) -> Topic {
        Topic::Data {
            meas: MeasId(1),
            stream,
        }
    }

    /// A once-a-second frame arriving a little after its second is not stale; one at the
    /// display rate is.
    #[test]
    fn once_a_second_streams_wait_three_seconds() {
        let late = Duration::from_millis(1500);
        for s in [Stream::Leq, Stream::BandLeq] {
            assert!(!is_stale(&topic(s), true, late, Some(1.5)), "{s:?}");
            assert!(is_stale(&topic(s), true, late, Some(3.1)), "{s:?}");
            assert!(is_stale(&topic(s), false, late, Some(0.1)), "{s:?}");
        }
        for s in Stream::ALL.into_iter().filter(|s| !s.once_a_second()) {
            assert!(is_stale(&topic(s), true, late, Some(1.5)), "{s:?}");
        }
    }
}

/// The chain rules on frames handed straight to [`DataState::apply`] and [`DataState::drain`]
/// at chosen instants: a delta on a frame the client never held, a lost frame, a frame of
/// an old epoch or another daemon, a daemon clock far from the local one. A working daemon
/// produces none of these on demand, so they are put in by hand.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod chain_tests {
    use super::*;
    use crate::mirror::Mirror;
    use ac2_proto::frame::FrameData;
    use ac2_proto::units::{MeasId, WallNs};
    use ac2_proto::{Stream, encode_delta, encode_frame, encode_key, samples};
    use ac2_zmq::{Context, SocketType};

    const TF1: Topic = Topic::Data {
        meas: MeasId(1),
        stream: Stream::Tf,
    };
    const IR1: Topic = Topic::Data {
        meas: MeasId(1),
        stream: Stream::Ir,
    };

    /// Over a DEALER connected to nothing: what it would send up (credit, keyframe
    /// requests) finds no peer and is dropped, which `send_up` allows.
    fn data_state() -> DataState {
        let ctx = Context::new().unwrap();
        let sock = ctx.socket(SocketType::Dealer).unwrap();
        let monitor = sock.monitor().unwrap();
        DataState::new(
            sock,
            monitor,
            1 << 20,
            Arc::default(),
            false,
            Arc::default(),
        )
        .unwrap()
    }

    /// A mirror of the sample frames' daemon and epoch, its keepalives arriving, its clock
    /// `offset_ns` ahead of the local one.
    fn view(now: Instant, offset_ns: i128) -> MirrorView {
        let s = samples::stamp(None);
        let mut v = Mirror::new(true).view();
        v.incarnation = Some(s.daemon_incarnation);
        v.stream_epoch = Some(s.stream_epoch);
        v.last_ka = Some(now);
        v.clock_offset_ns = Some(offset_ns);
        v
    }

    /// The `name` sample chain on measurement 1.
    fn chain(name: &str) -> Vec<CodedFrame> {
        let (_, frames) = samples::chains()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap();
        frames
            .into_iter()
            .map(|mut fr| {
                match &mut fr.data {
                    FrameData::Tf(t) => t.meas = MeasId(1),
                    FrameData::Ir(r) => r.meas = MeasId(1),
                    _ => {}
                }
                CodedFrame::from_frame(&fr).unwrap()
            })
            .collect()
    }

    fn wire(parts: Vec<Vec<u8>>) -> WireFrame {
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        decode_wire(&refs).unwrap()
    }

    fn key(x: &CodedFrame) -> WireFrame {
        wire(encode_key(x).unwrap())
    }

    fn delta(x: &CodedFrame, base: &CodedFrame) -> WireFrame {
        wire(encode_delta(x, base).unwrap().unwrap())
    }

    /// A reconnect whose handshake the monitor never reports (none on inproc): the daemon
    /// sent nothing for [`SILENT_RESTATE`], so the window and subscriptions go again, and
    /// again after each further silence; a daemon that keeps talking is not told twice.
    #[test]
    fn silence_states_the_window_and_subscriptions_again() {
        let ctx = Context::new().unwrap();
        let router = ctx.socket(SocketType::Router).unwrap();
        router.bind("inproc://silent-restate").unwrap();
        let sock = ctx.socket(SocketType::Dealer).unwrap();
        let monitor = sock.monitor().unwrap();
        sock.connect("inproc://silent-restate").unwrap();
        let mut d = DataState::new(
            sock,
            monitor,
            1 << 20,
            Arc::default(),
            false,
            Arc::default(),
        )
        .unwrap();
        let t0 = d.heard;
        let sub = Subscription::Meas(MeasId(1));
        d.subscribe(sub).unwrap();
        let received = |r: &Socket| {
            let mut got = Vec::new();
            while let Some(m) = r.recv_timeout(Duration::from_millis(100)).unwrap() {
                let f = m.frames();
                got.push(ac2_proto::decode_data_request(&f[f.len() - 1]).unwrap().msg);
            }
            got
        };
        let stated = vec![DataUp::Window { bytes: 1 << 20 }, DataUp::Subscribe { sub }];
        assert_eq!(received(&router), stated);
        let mut out = Latest::default();
        let drain = |d: &mut DataState, at: Instant, out: &mut Latest| {
            d.drain(&view(at, 0), at, 0, out).unwrap();
        };
        drain(&mut d, t0 + SILENT_RESTATE / 2, &mut out);
        assert_eq!(received(&router), [], "not silent long enough");
        drain(&mut d, t0 + SILENT_RESTATE, &mut out);
        assert_eq!(received(&router), stated);
        drain(&mut d, t0 + SILENT_RESTATE * 3 / 2, &mut out);
        assert_eq!(received(&router), [], "stated just now");
        drain(&mut d, t0 + SILENT_RESTATE * 2, &mut out);
        assert_eq!(received(&router), stated);
    }

    /// Frames that reach the socket after a drain began are stamped when each was read, in
    /// the order read: never the drain's `now`, which is before they arrived.
    #[test]
    fn each_frame_is_stamped_when_it_was_read() {
        let ctx = Context::new().unwrap();
        let router = ctx.socket(SocketType::Router).unwrap();
        router.bind("inproc://read-stamp").unwrap();
        let sock = ctx.socket(SocketType::Dealer).unwrap();
        sock.set_routing_id(b"app").unwrap();
        let monitor = sock.monitor().unwrap();
        sock.connect("inproc://read-stamp").unwrap();
        let mut d = DataState::new(
            sock,
            monitor,
            1 << 20,
            Arc::default(),
            false,
            Arc::default(),
        )
        .unwrap();
        d.subscribe(Subscription::Meas(MeasId(1))).unwrap();
        // The window and the subscription: the connection is up once they are in.
        while router
            .recv_timeout(Duration::from_millis(100))
            .unwrap()
            .is_some()
        {}

        let began = Instant::now();
        let send = |x: &CodedFrame| {
            std::thread::sleep(Duration::from_millis(2));
            let mut parts = vec![b"app".to_vec()];
            parts.extend(encode_key(x).unwrap());
            let before = Instant::now();
            router.send(&parts).unwrap();
            before
        };
        let sent_tf = send(&chain("tf")[0]);
        let sent_ir = send(&chain("ir")[0]);
        assert!(d.socket().wait_readable(Duration::from_secs(1)).unwrap());
        let mut out = Latest::default();
        d.drain(&view(began, 0), began, 0, &mut out).unwrap();
        assert_eq!(out.read, 2);
        let (tf, ir) = (out.get(&TF1).unwrap(), out.get(&IR1).unwrap());
        assert!(tf.received >= sent_tf, "TF stamped before it was sent");
        assert!(ir.received >= sent_ir, "IR stamped before it was sent");
        assert!(
            tf.received <= ir.received,
            "read in order, stamped out of order"
        );
        assert_eq!(tf.since_new, Duration::ZERO, "read after the drain's `now`");
    }

    /// A drain at `now`, the local wall clock at the capture of `at` plus `late_ns`.
    fn drain(d: &mut DataState, now: Instant, at: &CodedFrame, late_ns: i128) -> Latest {
        let mut out = Latest::default();
        let wall = i128::from(at.stamp.capture_wall_ns.0) + late_ns;
        d.drain(&view(now, 0), now, wall, &mut out).unwrap();
        out
    }

    fn shown(l: &Latest, t: &Topic) -> Option<(u64, bool)> {
        l.get(t).map(|f| (f.frame.stamp.seq, f.stale))
    }

    fn same_values(l: &Latest, t: &Topic, want: &CodedFrame) {
        let got = &l.get(t).unwrap().frame;
        assert_eq!(
            encode_frame(got).unwrap(),
            encode_frame(&want.to_frame().unwrap()).unwrap()
        );
    }

    /// A frame standing since before its group delay was asked for comes once more with it.
    #[test]
    fn a_frame_sent_again_with_another_array_is_new_to_draw() {
        let t0 = Instant::now();
        let mut d = data_state();
        let whole = chain("tf").remove(0);
        let mut bare = whole.to_frame().unwrap();
        let FrameData::Tf(t) = &mut bare.data else {
            panic!("not a tf");
        };
        t.group_delay.take().expect("the sample has one");
        let bare = CodedFrame::from_frame(&bare).unwrap();
        d.apply(key(&bare), &view(t0, 0), t0).unwrap();
        same_values(&drain(&mut d, t0, &bare, 0), &TF1, &bare);
        d.apply(key(&whole), &view(t0, 0), t0).unwrap();
        same_values(&drain(&mut d, t0, &whole, 0), &TF1, &whole);
    }

    #[test]
    fn a_broken_chain_keeps_the_last_frame_and_asks_once() {
        let t0 = Instant::now();
        let v = view(t0, 0);
        let mut d = data_state();
        let tf = chain("tf");

        // In order: each delta applies on the frame before it.
        assert!(d.apply(key(&tf[0]), &v, t0).is_some());
        assert!(d.apply(delta(&tf[1], &tf[0]), &v, t0).is_some());
        let l = drain(&mut d, t0, &tf[1], 0);
        assert_eq!(shown(&l, &TF1), Some((tf[1].stamp.seq, false)));
        same_values(&l, &TF1, &tf[1]);

        // `tf[2]` is lost: the delta on it is refused, the frame before stays, one keyframe
        // is asked for. The kept frame is the one before the loss: broken and STALE at once,
        // never shown as live while the frames it misses go by.
        assert!(!l.get(&TF1).unwrap().broken);
        assert!(d.apply(delta(&tf[3], &tf[2]), &v, t0).is_none());
        assert_eq!(d.asks, [TF1]);
        let l = drain(&mut d, t0, &tf[1], 0);
        assert_eq!(l.refused_total, 1);
        assert_eq!(shown(&l, &TF1), Some((tf[1].stamp.seq, true)));
        assert!(l.get(&TF1).unwrap().broken);
        same_values(&l, &TF1, &tf[1]);

        // Refused again within the gap: no second request; after it, one more.
        let t1 = t0 + KEYFRAME_ASK_GAP / 2;
        assert!(d.apply(delta(&tf[3], &tf[2]), &view(t1, 0), t1).is_none());
        assert!(d.asks.is_empty(), "asked twice within the gap");
        let t2 = t0 + KEYFRAME_ASK_GAP;
        assert!(d.apply(delta(&tf[3], &tf[2]), &view(t2, 0), t2).is_none());
        assert_eq!(d.asks, [TF1]);

        // No new frame: the kept frame goes STALE, never replaced by a wrong one.
        let t3 = t0 + STALE_AFTER + Duration::from_millis(10);
        let l = drain(&mut d, t3, &tf[1], 0);
        assert_eq!(l.refused_total, 3);
        assert_eq!(shown(&l, &TF1), Some((tf[1].stamp.seq, true)));

        // The keyframe brings it back, and the chain goes on from it.
        let v3 = view(t3, 0);
        assert!(d.apply(key(&tf[2]), &v3, t3).is_some());
        assert!(d.apply(delta(&tf[3], &tf[2]), &v3, t3).is_some());
        let l = drain(&mut d, t3, &tf[3], 0);
        assert_eq!(shown(&l, &TF1), Some((tf[3].stamp.seq, false)));
        assert!(!l.get(&TF1).unwrap().broken);
        same_values(&l, &TF1, &tf[3]);
        assert_eq!(l.malformed_total, 0);
    }

    #[test]
    fn a_delta_before_any_keyframe_waits_for_it() {
        let t0 = Instant::now();
        let v = view(t0, 0);
        let mut d = data_state();
        let ir = chain("ir");

        // A new subscription may see deltas before its keyframe: nothing held, nothing asked.
        assert!(d.apply(delta(&ir[1], &ir[0]), &v, t0).is_none());
        let l = drain(&mut d, t0, &ir[1], 0);
        assert!(l.get(&IR1).is_none());
        assert_eq!(l.refused_total, 0);
        assert!(d.asks.is_empty());

        // Its keyframe, then a delta whose exponent changed.
        assert!(d.apply(key(&ir[1]), &v, t0).is_some());
        assert!(d.apply(delta(&ir[2], &ir[1]), &v, t0).is_some());
        let l = drain(&mut d, t0, &ir[2], 0);
        assert_eq!(shown(&l, &IR1), Some((ir[2].stamp.seq, false)));
        same_values(&l, &IR1, &ir[2]);
    }

    /// Only the newest frame of the current epoch and daemon is kept: an older `seq`, an
    /// older epoch with a higher `seq`, and another incarnation are all passed over.
    #[test]
    fn frames_of_an_old_epoch_or_another_daemon_are_discarded() {
        let t0 = Instant::now();
        let v = view(t0, 0);
        let mut d = data_state();
        let tf = chain("tf");
        assert!(d.apply(key(&tf[1]), &v, t0).is_some());
        assert!(d.apply(key(&tf[0]), &v, t0).is_none(), "an older seq");
        let mut old = tf[3].clone();
        old.stamp.seq += 100;
        old.stamp.stream_epoch = StreamEpoch(old.stamp.stream_epoch.0 - 1);
        assert!(d.apply(key(&old), &v, t0).is_none());
        let mut other = tf[3].clone();
        other.stamp.seq += 200;
        other.stamp.daemon_incarnation = DaemonIncarnation(1);
        assert!(d.apply(key(&other), &v, t0).is_none());
        let l = drain(&mut d, t0, &tf[1], 0);
        assert_eq!(l.discarded_total, 2);
        assert_eq!(shown(&l, &TF1), Some((tf[1].stamp.seq, false)));
    }

    /// Age is read on the daemon's clock: a daemon 30 s ahead of this host shows a frame
    /// just captured as new, not as from the future, and an old capture as STALE however
    /// recently it arrived.
    #[test]
    fn frame_age_uses_the_clock_offset() {
        const AHEAD: i128 = 30_000_000_000;
        let t0 = Instant::now();
        let mut d = data_state();
        let tf = chain("tf");
        let local = i128::from(tf[0].stamp.capture_wall_ns.0) - AHEAD;
        let mut out = Latest::default();
        assert!(d.apply(key(&tf[0]), &view(t0, AHEAD), t0).is_some());
        d.drain(&view(t0, AHEAD), t0, local, &mut out).unwrap();
        let t = out.get(&TF1).unwrap();
        assert!(t.age.unwrap().abs() < 1e-6, "age {:?}", t.age);
        assert!(!t.stale);

        let mut old = tf[1].clone();
        old.stamp.capture_wall_ns = WallNs(tf[0].stamp.capture_wall_ns.0 - 3_000_000_000);
        assert!(d.apply(key(&old), &view(t0, AHEAD), t0).is_some());
        d.drain(&view(t0, AHEAD), t0, local, &mut out).unwrap();
        let t = out.get(&TF1).unwrap();
        assert_eq!(t.frame.stamp.seq, old.stamp.seq);
        assert!(t.stale);
        assert!((t.age.unwrap() - 3.0).abs() < 1e-6);
    }
}
