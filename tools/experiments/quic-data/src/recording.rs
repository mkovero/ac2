//! A recorded session: every frame the daemon published, as its codes, with when it came.
//!
//! What is replayed is the codes, never the encoded bytes: what a delta is made against
//! depends on what was dropped or lost before it, so each sender encodes live.
//!
//! File: `[u64 t_ns][u8 topic length][topic][u32 body length][keyframe body]` per frame,
//! little-endian; the body is ac2-proto's own keyframe encoding, which is exact on the codes.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ac2_proto::{CodedFrame, Topic, WireFrame, decode_wire, encode_key};

/// One recorded frame.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// When it was published, from the start of the recording.
    pub at: Duration,
    pub frame: Arc<CodedFrame>,
}

pub fn put(out: &mut impl Write, at: Duration, f: &CodedFrame) -> Result<(), String> {
    let parts = encode_key(f).map_err(|e| e.to_string())?;
    let mut b = Vec::with_capacity(parts[1].len() + 64);
    b.extend_from_slice(&(at.as_nanos() as u64).to_le_bytes());
    b.push(parts[0].len() as u8);
    b.extend_from_slice(&parts[0]);
    b.extend_from_slice(&(parts[1].len() as u32).to_le_bytes());
    b.extend_from_slice(&parts[1]);
    out.write_all(&b).map_err(|e| e.to_string())
}

pub fn load(path: &Path) -> Result<Vec<Recorded>, String> {
    let mut all = Vec::new();
    std::fs::File::open(path)
        .and_then(|mut f| f.read_to_end(&mut all))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut b = &all[..];
    let mut out = Vec::new();
    fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
        if b.len() < n {
            return Err("recording cut short".into());
        }
        let (x, rest) = b.split_at(n);
        *b = rest;
        Ok(x)
    }
    while !b.is_empty() {
        let at = u64::from_le_bytes(take(&mut b, 8)?.try_into().expect("8 bytes"));
        let n = usize::from(take(&mut b, 1)?[0]);
        let topic = take(&mut b, n)?;
        let n = u32::from_le_bytes(take(&mut b, 4)?.try_into().expect("4 bytes")) as usize;
        let body = take(&mut b, n)?;
        let WireFrame::Key(frame) = decode_wire(&[topic, body]).map_err(|e| e.to_string())? else {
            return Err("a delta in the recording".into());
        };
        out.push(Recorded {
            at: Duration::from_nanos(at),
            frame: Arc::new(frame),
        });
    }
    Ok(out)
}

/// The recording's topics, in order of appearance.
pub fn topics(r: &[Recorded]) -> Vec<Topic> {
    let mut out: Vec<Topic> = Vec::new();
    for x in r {
        if !out.contains(&x.frame.topic) {
            out.push(x.frame.topic);
        }
    }
    out
}
