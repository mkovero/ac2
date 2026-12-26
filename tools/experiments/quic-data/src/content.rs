//! What is sent and when: the recorded session's frames and the synthetic raw audio.

use std::sync::Arc;
use std::time::Duration;

use ac2_proto::frame::{AudioFlags, AudioHeader};
use ac2_proto::model::StreamIncarnation;
use ac2_proto::units::{DaemonIncarnation, StreamEpoch};
use ac2_proto::{CodedFrame, PROTO_VERSION, Topic};

use crate::recording::Recorded;

pub const FS: u64 = 48_000;
pub const BLOCK: u64 = 256;

/// Which frames and how many audio channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Tf,
    Session,
    Audio(u16),
    Both(u16),
}

impl Content {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "tf" => Self::Tf,
            "session" => Self::Session,
            _ => {
                if let Some(n) = s.strip_prefix("audio") {
                    Self::Audio(n.parse().ok().filter(|n| (1..=64).contains(n))?)
                } else {
                    Self::Both(
                        s.strip_prefix("both")?
                            .parse()
                            .ok()
                            .filter(|n| (1..=64).contains(n))?,
                    )
                }
            }
        })
    }
    pub fn channels(self) -> u16 {
        match self {
            Self::Audio(n) | Self::Both(n) => n,
            _ => 0,
        }
    }
    pub fn frames(self) -> bool {
        !matches!(self, Self::Audio(_))
    }
    pub fn wants(self, t: &Topic) -> bool {
        match self {
            Self::Tf => t.to_bytes() == b"d/1/tf",
            Self::Audio(_) => false,
            _ => true,
        }
    }
}

/// One thing that becomes due.
#[derive(Debug, Clone)]
pub enum Item {
    Frame(Arc<CodedFrame>),
    /// Block `k` of every channel.
    Audio(u64),
}

/// Everything due before `length`, in time order.
pub fn schedule(rec: &[Recorded], c: Content, length: Duration) -> Vec<(Duration, Item)> {
    let mut v: Vec<(Duration, Item)> = rec
        .iter()
        .filter(|r| r.at < length && c.frames() && c.wants(&r.frame.topic))
        .map(|r| (r.at, Item::Frame(Arc::clone(&r.frame))))
        .collect();
    if c.channels() > 0 {
        let mut k = 0;
        while block_due(k) < length {
            v.push((block_due(k), Item::Audio(k)));
            k += 1;
        }
    }
    v.sort_by_key(|x| x.0);
    v
}

pub fn block_due(k: u64) -> Duration {
    Duration::from_nanos(k * BLOCK * 1_000_000_000 / FS)
}

/// The samples of a block, little-endian f32 in −1 … 1: noise made from the channel and block
/// alone, so the receiver knows what it must have received.
pub fn samples(channel: u16, k: u64) -> Vec<u8> {
    let mut x = (k << 16 | u64::from(channel)).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut out = Vec::with_capacity(BLOCK as usize * 4);
    for _ in 0..BLOCK {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let s = (x >> 40) as f32 / 8_388_608.0 - 1.0;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A block's header with values the size real ones have.
pub fn audio_header(k: u64) -> AudioHeader {
    let ns = block_due(k).as_nanos() as u64;
    AudioHeader {
        v: PROTO_VERSION,
        start_sample: 1_000_000_000 + k * BLOCK,
        frames: BLOCK as u32,
        flags: AudioFlags::NONE,
        capture_ns: Some(36_000_000_000_000 + ns),
        capture_system_ns: Some(1_766_000_000_000_000_000 + ns),
        sample_rate_hz: FS as u32,
        incarnation: StreamIncarnation {
            daemon: DaemonIncarnation(0x1234_5678_9abc_def0),
            epoch: StreamEpoch(3),
        },
    }
}

/// The block a header is of.
pub fn block_of(h: &AudioHeader) -> Option<u64> {
    h.start_sample.checked_sub(1_000_000_000).map(|x| x / BLOCK)
}

/// Monotonic clock, ns: one clock for every process of a machine, network namespaces or not.
pub fn now_ns() -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid timespec for the call to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

pub fn sleep_until_ns(t: u64) {
    let now = now_ns();
    if t > now {
        std::thread::sleep(Duration::from_nanos(t - now));
    }
}
