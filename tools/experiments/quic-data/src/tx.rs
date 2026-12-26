//! The sending side's frame logic both transports share: slots, encoding, the keyframe rule.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use ac2_proto::{CodedFrame, Topic, encode_delta, encode_key};

use crate::flat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Today's: `[topic][msgpack header ++ deflate]`.
    Today,
    /// The fixed binary frame.
    Flat,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub format: Format,
    pub window: u32,
    /// Longest a topic goes without a keyframe; `None`: one only when needed.
    pub key_interval: Option<Duration>,
}

macro_rules! counters {
    ($($name:ident),*) => {
        #[derive(Debug, Default)]
        pub struct Counters { $(pub $name: AtomicU64),* }
        impl Counters {
            pub fn json(&self) -> serde_json::Value {
                serde_json::json!({ $(stringify!($name): self.$name.load(Relaxed)),* })
            }
        }
    };
}
counters!(
    put,
    sent,
    replaced,
    keyframes,
    deltas,
    frame_bytes,
    descriptions,
    desc_bytes,
    resets,
    lost_datagrams,
    resent,
    base_older,
    key_requests,
    audio_blocks,
    audio_dropped,
    audio_bytes,
    refused,
    datagrams,
    streams,
    lateness_max_us,
    cwnd,
    rtt_us,
    quic_lost_packets,
    mtu
);

pub fn add(c: &AtomicU64, n: u64) {
    c.fetch_add(n, Relaxed);
}

/// A topic's newest frame.
#[derive(Debug)]
pub struct Slot {
    pub frame: Arc<CodedFrame>,
    pub put: u64,
}

#[derive(Debug, Default)]
pub struct Slots {
    pub map: HashMap<Topic, Slot>,
    pub order: Vec<Topic>,
    puts: u64,
}

impl Slots {
    pub fn put(&mut self, f: Arc<CodedFrame>) {
        self.puts += 1;
        let t = f.topic;
        let s = Slot {
            frame: f,
            put: self.puts,
        };
        if self.map.insert(t, s).is_none() {
            self.order.push(t);
        }
    }
}

/// The keyframe rule of `ac2d`'s `chain.rs`, on whatever base the transport allows: the last
/// frame sent (an ordered transport) or the last one the receiver is known to have.
#[derive(Debug, Default)]
pub struct Keying {
    pub keyed_at: Option<Instant>,
    pub key_bytes: usize,
    pub key_due: bool,
    pub asked_at: Option<Instant>,
}

pub struct Message {
    pub parts: Vec<Vec<u8>>,
    pub key: bool,
}

impl Message {
    pub fn len(&self) -> usize {
        self.parts.iter().map(Vec::len).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub struct Enc {
    pub format: Format,
    flat: flat::Encoder,
}

impl Enc {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            flat: flat::Encoder::default(),
        }
    }

    /// The description `f` needs first, if any.
    pub fn describe(&mut self, f: &CodedFrame) -> Option<Vec<u8>> {
        match self.format {
            Format::Today => None,
            Format::Flat => self.flat.describe(f).expect("describable"),
        }
    }

    fn one(&self, f: &CodedFrame, base: Option<&CodedFrame>) -> Option<Vec<Vec<u8>>> {
        match (self.format, base) {
            (Format::Today, None) => Some(encode_key(f).expect("encodable")),
            (Format::Today, Some(b)) => encode_delta(f, b).expect("encodable"),
            (Format::Flat, b) => self.flat.live(f, b).expect("encodable").map(|m| vec![m]),
        }
    }

    pub fn form(
        &self,
        f: &CodedFrame,
        base: Option<&CodedFrame>,
        k: &Keying,
        interval: Option<Duration>,
        now: Instant,
    ) -> Message {
        let due = k.key_due
            || k.keyed_at
                .is_none_or(|t| interval.is_some_and(|i| now.duration_since(t) >= i));
        if !due
            && let Some(b) = base
            && let Some(parts) = self.one(f, Some(b))
        {
            let m = Message { parts, key: false };
            if m.len() < k.key_bytes {
                return m;
            }
        }
        Message {
            parts: self.one(f, None).expect("a keyframe always encodes"),
            key: true,
        }
    }
}

impl Keying {
    pub fn sent(&mut self, m: &Message, now: Instant, c: &Counters) {
        add(&c.sent, 1);
        add(&c.frame_bytes, m.len() as u64);
        if m.key {
            add(&c.keyframes, 1);
            self.keyed_at = Some(now);
            self.key_bytes = m.len();
            self.key_due = false;
        } else {
            add(&c.deltas, 1);
        }
    }

    pub fn ask(&mut self, now: Instant, c: &Counters) {
        add(&c.key_requests, 1);
        if self
            .asked_at
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250))
        {
            self.key_due = true;
            self.asked_at = Some(now);
        }
    }
}
