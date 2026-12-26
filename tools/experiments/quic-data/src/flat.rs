//! The proposed frame: a fixed little-endian header, the static things said once in a
//! *description* the frame refers to, and today's compressed payload unchanged.
//!
//! The byte tables are in the README. Every decoder checks the length before it reads, refuses
//! undefined bits and trailing bytes, and returns an error value: none panics.

use std::collections::HashMap;
use std::sync::Arc;

use ac2_proto::frame::{ArrayDesc, FrameStamp, Unit};
use ac2_proto::frame::{
    AudioFlags, AudioHeader, FrameMeta, LevelsMark, MAX_ARRAYS, MAX_N, MedianCoherence, NoTone,
    NoiseReading, ProtectionFlags, SpecHarmonics,
};
use ac2_proto::model::{AlignState, CurvePeaks, FreqRange, StreamIncarnation};
use ac2_proto::units::{DaemonIncarnation, Hz, Rev, SampleIndex, Seconds, StreamEpoch, WallNs};
use ac2_proto::{CodedFrame, GridId, PROTO_VERSION, Topic, decode_wire, encode_key};

use crate::packing::{self, array_size};

pub const DESC: u8 = 1;
pub const LIVE: u8 = 2;
pub const AUDIO_DESC: u8 = 3;
pub const AUDIO: u8 = 4;

/// Fixed part of a live frame, bytes.
pub const LIVE_HEADER: usize = 30;
/// Fixed part of an audio block, bytes.
pub const AUDIO_HEADER: usize = 30;
/// Fixed part of a description, bytes.
pub const DESC_HEADER: usize = 53;
pub const AUDIO_DESC_BYTES: usize = 23;
/// Largest message, bytes, as today's frame bound.
pub const MAX_MESSAGE: usize = ac2_proto::frame::MAX_FRAME_BYTES;
/// Descriptions a receiver keeps per topic: a frame in flight may still name an older one.
const KEEP_DESCS: usize = 8;

const F_PROTECTION: u8 = 1;
const F_PER_FRAME: u8 = 2;
const F_EXT: u8 = 4;
const F_ALL: u8 = 7;

const A_CAPTURE: u8 = 0x40;
const A_SYSTEM: u8 = 0x80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bad {
    /// Shorter or longer than its fields.
    Length,
    /// Not a message type, or a bit nothing defines.
    Undefined,
    /// A field outside its bounds, or not valid for the topic's kind.
    Field(&'static str),
    /// The description's static part does not parse.
    Static(String),
    /// Another protocol version.
    Version(u16),
    /// The frame names a description this end does not hold (yet).
    NoDescription,
    /// The delta's base is not the frame given.
    WrongBase,
    /// The payload does not inflate to the size the description implies.
    Payload,
    Crc,
}

/// Reads fields off the front, never past the end.
struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Bad> {
        if self.0.len() < n {
            return Err(Bad::Length);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn le(&mut self, n: usize) -> Result<u64, Bad> {
        Ok(self
            .take(n)?
            .iter()
            .rev()
            .fold(0, |a, &b| a << 8 | u64::from(b)))
    }
    fn u8(&mut self) -> Result<u8, Bad> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Bad> {
        Ok(self.le(2)? as u16)
    }
    fn u32(&mut self) -> Result<u32, Bad> {
        Ok(self.le(4)? as u32)
    }
    fn u48(&mut self) -> Result<u64, Bad> {
        self.le(6)
    }
    fn u64(&mut self) -> Result<u64, Bad> {
        self.le(8)
    }
    fn f32(&mut self) -> Result<f32, Bad> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn f64(&mut self) -> Result<f64, Bad> {
        Ok(f64::from_bits(self.u64()?))
    }
    fn end(&self) -> Result<(), Bad> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Bad::Length)
        }
    }
}

fn u48(out: &mut Vec<u8>, x: u64) {
    out.extend_from_slice(&x.to_le_bytes()[..6]);
}

/// The metadata that moves rarely and has structure of its own (peaks, an alignment's fit,
/// the generator's harmonics): absent from most frames, so it keeps ac2-proto's encoding in a
/// length-prefixed block instead of a byte table per type.
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Ext {
    align: Option<Box<AlignState>>,
    peaks: Option<Box<CurvePeaks>>,
    harmonics: Option<Box<SpecHarmonics>>,
    no_tone: Option<NoTone>,
}

/// `leq` and `band_leq` move whole, once a second.
fn whole_meta(m: &FrameMeta) -> bool {
    matches!(
        m,
        FrameMeta::Leq(_) | FrameMeta::BandLeq(_) | FrameMeta::Ka(_)
    )
}

/// The metadata without what a frame carries itself: what a description states.
fn static_of(m: &FrameMeta) -> FrameMeta {
    let mut m = m.clone();
    match &mut m {
        FrameMeta::Tf(t) => {
            t.filled = 1.0;
            t.settling = None;
            t.coherence = None;
            t.peaks = None;
            if let Some(x) = &mut t.math {
                x.align = None;
            }
        }
        FrameMeta::Bins(b) => {
            b.blocks = 0;
            b.eff_avg = 0.0;
        }
        FrameMeta::Spl(s) => {
            (s.level, s.lmax, s.lmin, s.leq, s.lpeak) = (0.0, 0.0, 0.0, 0.0, 0.0);
            s.duration = Seconds(0.0);
        }
        FrameMeta::Spec(s) => {
            if let Some(b) = &mut s.bands {
                for x in &mut b.bands {
                    x.age = None;
                }
            }
            s.harmonics = None;
            s.no_tone = None;
            s.peaks = None;
            if let Some(n) = &mut s.noise {
                n.reading = NoiseReading::Settling;
            }
        }
        FrameMeta::Rta(r) => r.peaks = None,
        FrameMeta::Ir(i) => {
            i.peak.amplitude = None;
            i.peak.etc = None;
        }
        FrameMeta::StreamGonio(g) | FrameMeta::PreviewGonio(g) => {
            for p in &mut g.pairs {
                p.gain_dbfs = 0.0;
            }
        }
        FrameMeta::SourceLevels(s) => s.mark = None,
        _ => {}
    }
    m
}

/// What the frame carries itself: the fixed per-frame block of its kind (none when every
/// field has its resting value) and the extension.
fn per_frame_of(m: &FrameMeta) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut b = Vec::new();
    let mut ext = Ext::default();
    match m {
        FrameMeta::Tf(t) => {
            let full = t.filled.to_bits() == 1.0f32.to_bits();
            let bits = u8::from(!full)
                | u8::from(t.settling.is_some()) << 1
                | u8::from(t.coherence.is_some()) << 2
                | u8::from(t.coherence.is_some_and(|c| c.median.is_some())) << 3;
            if bits != 0 {
                b.push(bits);
                if !full {
                    b.extend_from_slice(&t.filled.to_le_bytes());
                }
                if let Some(s) = t.settling {
                    b.extend_from_slice(&s.lo_hz.0.to_le_bytes());
                    b.extend_from_slice(&s.hi_hz.0.to_le_bytes());
                }
                if let Some(c) = t.coherence.and_then(|c| c.median) {
                    b.extend_from_slice(&c.to_le_bytes());
                }
            }
            ext.align = t.math.as_ref().and_then(|m| m.align.clone());
            ext.peaks = t.peaks.clone();
        }
        FrameMeta::Bins(x) => {
            b.extend_from_slice(&x.blocks.to_le_bytes());
            b.extend_from_slice(&x.eff_avg.to_le_bytes());
        }
        FrameMeta::Spl(s) => {
            for x in [s.level, s.lmax, s.lmin, s.leq, s.lpeak, s.duration.0] {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        FrameMeta::Spec(s) => {
            let level = match s.noise.as_ref().map(|n| n.reading) {
                Some(NoiseReading::Read { level }) => Some(level),
                _ => None,
            };
            let ages = s.bands.as_ref().map_or(&[][..], |b| &b.bands);
            if level.is_some() || ages.iter().any(|a| a.age.is_some()) {
                b.push(u8::from(level.is_some()));
                if let Some(l) = level {
                    b.extend_from_slice(&l.to_le_bytes());
                }
                for a in ages {
                    b.push(u8::from(a.age.is_some()));
                    b.extend_from_slice(&a.age.map_or(0.0, |x| x.0).to_le_bytes());
                }
            }
            ext.harmonics = s.harmonics.clone();
            ext.no_tone = s.no_tone;
            ext.peaks = s.peaks.clone();
        }
        FrameMeta::Rta(r) => ext.peaks = r.peaks.clone(),
        FrameMeta::Ir(i) => {
            b.push(u8::from(i.peak.amplitude.is_some()) | u8::from(i.peak.etc.is_some()) << 1);
            b.extend_from_slice(&i.peak.amplitude.unwrap_or(0.0).to_le_bytes());
            b.extend_from_slice(&i.peak.etc.map_or(0.0, |x| x.0).to_le_bytes());
        }
        FrameMeta::StreamGonio(g) | FrameMeta::PreviewGonio(g) => {
            for p in &g.pairs {
                b.extend_from_slice(&p.gain_dbfs.to_le_bytes());
            }
        }
        FrameMeta::SourceLevels(s) => {
            if let Some(m) = s.mark {
                for x in [m.sample.0, m.system_ns, m.breaks, m.moves] {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
        m if whole_meta(m) => {
            return Ok((b, rmp_serde::to_vec(m).map_err(|e| e.to_string())?));
        }
        _ => {}
    }
    let some = ext.align.is_some()
        || ext.peaks.is_some()
        || ext.harmonics.is_some()
        || ext.no_tone.is_some();
    let e = if some {
        rmp_serde::to_vec(&ext).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    Ok((b, e))
}

/// Bytes of the kind's per-frame block at the front of `r`, put into `m`.
fn read_per_frame(m: &mut FrameMeta, r: &mut Rd) -> Result<(), Bad> {
    match m {
        FrameMeta::Tf(t) => {
            let bits = r.u8()?;
            if bits == 0 || bits > 15 || (bits & 8 != 0 && bits & 4 == 0) {
                return Err(Bad::Undefined);
            }
            if bits & 1 != 0 {
                t.filled = r.f32()?;
            }
            if bits & 2 != 0 {
                t.settling = Some(FreqRange {
                    lo_hz: Hz(r.f64()?),
                    hi_hz: Hz(r.f64()?),
                });
            }
            if bits & 4 != 0 {
                t.coherence = Some(MedianCoherence {
                    median: if bits & 8 != 0 { Some(r.f64()?) } else { None },
                });
            }
        }
        FrameMeta::Bins(b) => {
            b.blocks = r.u64()?;
            b.eff_avg = r.f32()?;
        }
        FrameMeta::Spl(s) => {
            s.level = r.f64()?;
            s.lmax = r.f64()?;
            s.lmin = r.f64()?;
            s.leq = r.f64()?;
            s.lpeak = r.f64()?;
            s.duration = Seconds(r.f64()?);
        }
        FrameMeta::Spec(s) => {
            match (r.u8()?, &mut s.noise) {
                (0, _) => {}
                (1, Some(n)) => n.reading = NoiseReading::Read { level: r.f64()? },
                _ => return Err(Bad::Undefined),
            }
            for b in s.bands.iter_mut().flat_map(|b| &mut b.bands) {
                let some = r.u8()?;
                let x = r.f64()?;
                b.age = match some {
                    0 => None,
                    1 => Some(Seconds(x)),
                    _ => return Err(Bad::Undefined),
                };
            }
        }
        FrameMeta::Ir(i) => {
            let bits = r.u8()?;
            if bits > 3 {
                return Err(Bad::Undefined);
            }
            let (a, e) = (r.f64()?, r.f64()?);
            i.peak.amplitude = (bits & 1 != 0).then_some(a);
            i.peak.etc = (bits & 2 != 0).then_some(ac2_proto::units::Db(e));
        }
        FrameMeta::StreamGonio(g) | FrameMeta::PreviewGonio(g) => {
            for p in &mut g.pairs {
                p.gain_dbfs = r.f32()?;
            }
        }
        FrameMeta::SourceLevels(s) => {
            s.mark = Some(LevelsMark {
                sample: SampleIndex(r.u64()?),
                system_ns: r.u64()?,
                breaks: r.u64()?,
                moves: r.u64()?,
            });
        }
        _ => return Err(Bad::Field("per-frame block of a kind that has none")),
    }
    Ok(())
}

fn read_ext(m: &mut FrameMeta, b: &[u8]) -> Result<(), Bad> {
    let bad = |e: rmp_serde::decode::Error| Bad::Static(e.to_string());
    if whole_meta(m) {
        let x: FrameMeta = rmp_serde::from_slice(b).map_err(bad)?;
        if std::mem::discriminant(&x) != std::mem::discriminant(m) {
            return Err(Bad::Field("extension of another kind"));
        }
        *m = x;
        return Ok(());
    }
    let x: Ext = rmp_serde::from_slice(b).map_err(bad)?;
    match m {
        FrameMeta::Tf(t) => {
            t.peaks = x.peaks;
            match (&mut t.math, x.align) {
                (Some(m), a) => m.align = a,
                (None, None) => {}
                (None, Some(_)) => return Err(Bad::Field("alignment without math")),
            }
        }
        FrameMeta::Spec(s) => {
            s.peaks = x.peaks;
            s.harmonics = x.harmonics;
            s.no_tone = x.no_tone;
        }
        FrameMeta::Rta(r) => r.peaks = x.peaks,
        _ => return Err(Bad::Field("extension of a kind that has none")),
    }
    Ok(())
}

/// The static things of a topic: everything a frame refers to by the description's id.
#[derive(Debug, Clone)]
pub struct Description {
    pub topic: Topic,
    pub id: u16,
    pub seq_origin: u64,
    pub stream_epoch: StreamEpoch,
    pub incarnation: DaemonIncarnation,
    pub config_rev: Rev,
    pub config_applied_at: SampleIndex,
    pub grid_id: Option<GridId>,
    pub n: u32,
    pub arrays: Vec<ArrayDesc>,
    pub meta: FrameMeta,
}

/// One topic's sending side.
#[derive(Debug)]
struct Sent {
    number: u16,
    desc: Description,
    static_bytes: Vec<u8>,
}

/// Encodes for one connection: topic numbers and the description each topic is at.
#[derive(Debug, Default)]
pub struct Encoder {
    topics: HashMap<Topic, Sent>,
}

/// Whether the arrays and what identifies them are the same: the codes line up, so a delta
/// means something. Metadata and configuration may differ: they are the description's.
pub fn chains(f: &CodedFrame, base: &CodedFrame) -> bool {
    let (a, b) = (&f.stamp, &base.stamp);
    f.topic == base.topic
        && a.stream_epoch == b.stream_epoch
        && a.daemon_incarnation == b.daemon_incarnation
        && a.grid_id == b.grid_id
        && f.n == base.n
        && f.arrays == base.arrays
        && f.codes.len() == base.codes.len()
        && a.seq > b.seq
        && a.seq - b.seq <= u64::from(u16::MAX)
}

impl Encoder {
    /// The description message that must reach the receiver for `f` to be read, if the one
    /// it has does not serve.
    pub fn describe(&mut self, f: &CodedFrame) -> Result<Option<Vec<u8>>, String> {
        let s = &f.stamp;
        // A kind whose metadata moves whole carries it in every frame: its description holds
        // one instance of it, never looked at again.
        let moves = whole_meta(&f.meta);
        let meta = static_of(&f.meta);
        let sb = if moves {
            Vec::new()
        } else {
            rmp_serde::to_vec(&meta).map_err(|e| e.to_string())?
        };
        let next = self.topics.len() as u16;
        let (number, id) = match self.topics.get(&f.topic) {
            Some(t) => {
                let d = &t.desc;
                if d.stream_epoch == s.stream_epoch
                    && d.incarnation == s.daemon_incarnation
                    && d.config_rev == s.config_rev
                    && d.config_applied_at == s.config_applied_at
                    && d.grid_id == s.grid_id
                    && d.n == f.n
                    && d.arrays == f.arrays
                    && t.static_bytes == sb
                    && s.seq >= d.seq_origin
                    && s.seq - d.seq_origin <= u64::from(u32::MAX)
                {
                    return Ok(None);
                }
                (t.number, d.id.wrapping_add(1))
            }
            None => (next, 0),
        };
        let desc = Description {
            topic: f.topic,
            id,
            seq_origin: s.seq,
            stream_epoch: s.stream_epoch,
            incarnation: s.daemon_incarnation,
            config_rev: s.config_rev,
            config_applied_at: s.config_applied_at,
            grid_id: s.grid_id,
            n: f.n,
            arrays: f.arrays.clone(),
            meta,
        };
        let topic = f.topic.to_bytes();
        let tail = rmp_serde::to_vec(&(&desc.arrays, &desc.meta)).map_err(|e| e.to_string())?;
        let mut b = Vec::with_capacity(DESC_HEADER + topic.len() + tail.len());
        b.push(DESC);
        b.push(u8::from(desc.grid_id.is_some()));
        b.extend_from_slice(&PROTO_VERSION.to_le_bytes());
        b.extend_from_slice(&number.to_le_bytes());
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&desc.seq_origin.to_le_bytes());
        b.extend_from_slice(&desc.stream_epoch.0.to_le_bytes());
        b.extend_from_slice(&desc.incarnation.0.to_le_bytes());
        b.extend_from_slice(&desc.config_rev.0.to_le_bytes());
        b.extend_from_slice(&desc.config_applied_at.0.to_le_bytes());
        b.extend_from_slice(&desc.grid_id.map_or(0, |g| g.0).to_le_bytes());
        b.push(topic.len() as u8);
        b.extend_from_slice(&topic);
        b.extend_from_slice(&desc.n.to_le_bytes());
        b.extend_from_slice(&tail);
        self.topics.insert(
            f.topic,
            Sent {
                number,
                desc,
                static_bytes: sb,
            },
        );
        Ok(Some(b))
    }

    /// `f` as a live frame against `base`, or as a keyframe without one; `None` if no delta
    /// can be made of the pair. [`Self::describe`] comes first.
    pub fn live(
        &self,
        f: &CodedFrame,
        base: Option<&CodedFrame>,
    ) -> Result<Option<Vec<u8>>, String> {
        let t = self.topics.get(&f.topic).ok_or("not described")?;
        let s = &f.stamp;
        let mut raw = Vec::with_capacity(f.codes.len());
        let mut at = 0;
        if let Some(b) = base
            && !chains(f, b)
        {
            return Ok(None);
        }
        for d in &f.arrays {
            let k = array_size(d.elem, d.len as usize);
            let codes = f.codes.get(at..at + k).ok_or("codes and arrays disagree")?;
            match base {
                None => packing::put_intra(&mut raw, d.elem, codes),
                Some(b) => {
                    if !packing::put_delta(
                        &mut raw,
                        d.elem,
                        d.unit == Unit::Deg,
                        codes,
                        &b.codes[at..at + k],
                    ) {
                        return Ok(None);
                    }
                }
            }
            at += k;
        }
        let (block, ext) = per_frame_of(&f.meta)?;
        let ext_len = u16::try_from(ext.len()).map_err(|_| "extension too long")?;
        if s.audio_sample.0 >> 48 != 0 {
            return Err("sample index over 48 bits".into());
        }
        let protection = s.protection.0;
        let mut b = Vec::with_capacity(LIVE_HEADER + 64 + raw.len() / 2);
        b.push(LIVE);
        b.push(
            (u8::from(protection != 0) * F_PROTECTION)
                | (u8::from(!block.is_empty()) * F_PER_FRAME)
                | (u8::from(ext_len != 0) * F_EXT),
        );
        b.extend_from_slice(&t.number.to_le_bytes());
        b.extend_from_slice(&t.desc.id.to_le_bytes());
        b.extend_from_slice(&((s.seq - t.desc.seq_origin) as u32).to_le_bytes());
        b.extend_from_slice(&(base.map_or(0, |b| s.seq - b.stamp.seq) as u16).to_le_bytes());
        u48(&mut b, s.audio_sample.0);
        b.extend_from_slice(&s.capture_wall_ns.0.to_le_bytes());
        b.extend_from_slice(&f.crc().to_le_bytes());
        if protection != 0 {
            b.extend_from_slice(&protection.to_le_bytes());
        }
        b.extend_from_slice(&block);
        if ext_len != 0 {
            b.extend_from_slice(&ext_len.to_le_bytes());
            b.extend_from_slice(&ext);
        }
        if !f.arrays.is_empty() {
            b.extend_from_slice(&packing::deflate(&raw));
        }
        Ok(Some(b))
    }
}

/// A live frame's fixed header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Live {
    pub topic: u16,
    pub desc: u16,
    pub seq: u32,
    /// 0: a keyframe.
    pub base: u16,
    pub audio_sample: u64,
    pub capture_wall_ns: u64,
    pub crc: u32,
    flags: u8,
}

fn read_live(b: &[u8]) -> Result<(Live, &[u8]), Bad> {
    if b.len() > MAX_MESSAGE {
        return Err(Bad::Length);
    }
    let mut r = Rd(b);
    if r.u8()? != LIVE {
        return Err(Bad::Undefined);
    }
    let flags = r.u8()?;
    if flags & !F_ALL != 0 {
        return Err(Bad::Undefined);
    }
    let h = Live {
        topic: r.u16()?,
        desc: r.u16()?,
        seq: r.u32()?,
        base: r.u16()?,
        audio_sample: r.u48()?,
        capture_wall_ns: r.u64()?,
        crc: r.u32()?,
        flags,
    };
    Ok((h, r.0))
}

/// What the receiver knows of each topic number.
#[derive(Debug, Default)]
pub struct Decoder {
    topics: HashMap<u16, Vec<Arc<Description>>>,
    audio: HashMap<u16, (u16, u16, u32, StreamIncarnation)>,
}

fn read_desc(b: &[u8]) -> Result<(u16, Description), Bad> {
    if b.len() > MAX_MESSAGE {
        return Err(Bad::Length);
    }
    let mut r = Rd(b);
    if r.u8()? != DESC {
        return Err(Bad::Undefined);
    }
    let has_grid = match r.u8()? {
        0 => false,
        1 => true,
        _ => return Err(Bad::Undefined),
    };
    let v = r.u16()?;
    if v != PROTO_VERSION {
        return Err(Bad::Version(v));
    }
    let number = r.u16()?;
    let id = r.u16()?;
    let seq_origin = r.u64()?;
    let stream_epoch = StreamEpoch(r.u32()?);
    let incarnation = DaemonIncarnation(r.u64()?);
    let config_rev = Rev(r.u64()?);
    let config_applied_at = SampleIndex(r.u64()?);
    let grid = r.u64()?;
    let len = usize::from(r.u8()?);
    let topic = Topic::parse(r.take(len)?).map_err(|e| Bad::Static(e.to_string()))?;
    let n = r.u32()?;
    if n > MAX_N {
        return Err(Bad::Field("n"));
    }
    let (arrays, meta): (Vec<ArrayDesc>, FrameMeta) =
        rmp_serde::from_slice(r.0).map_err(|e| Bad::Static(e.to_string()))?;
    // `rmp_serde` stops at the end of the value: what follows it is refused here.
    let again = rmp_serde::to_vec(&(&arrays, &meta)).map_err(|e| Bad::Static(e.to_string()))?;
    if again.len() != r.0.len() {
        return Err(Bad::Length);
    }
    if arrays.len() > MAX_ARRAYS {
        return Err(Bad::Field("arrays"));
    }
    for a in &arrays {
        if a.len > MAX_N {
            return Err(Bad::Field("array length"));
        }
    }
    Ok((
        number,
        Description {
            topic,
            id,
            seq_origin,
            stream_epoch,
            incarnation,
            config_rev,
            config_applied_at,
            grid_id: has_grid.then_some(GridId(grid)),
            n,
            arrays,
            meta,
        },
    ))
}

impl Decoder {
    pub fn learn(&mut self, b: &[u8]) -> Result<Topic, Bad> {
        let (number, d) = read_desc(b)?;
        let topic = d.topic;
        // Today's decoder checks what a description states (the kind against the topic, the
        // arrays against the kind's schema and counts), on a frame of zeros.
        let zeros = CodedFrame {
            topic,
            stamp: FrameStamp {
                seq: d.seq_origin,
                audio_sample: SampleIndex(0),
                stream_epoch: d.stream_epoch,
                daemon_incarnation: d.incarnation,
                config_rev: d.config_rev,
                config_applied_at: d.config_applied_at,
                capture_wall_ns: WallNs(0),
                grid_id: d.grid_id,
                protection: ProtectionFlags::NONE,
            },
            n: d.n,
            arrays: d.arrays.clone(),
            meta: d.meta.clone(),
            codes: vec![
                0;
                d.arrays
                    .iter()
                    .map(|a| array_size(a.elem, a.len as usize))
                    .sum()
            ],
        };
        let parts = encode_key(&zeros).map_err(|e| Bad::Static(e.to_string()))?;
        decode_wire(&[&parts[0], &parts[1]])
            .map_err(|e| Bad::Static(e.to_string()))?
            .apply(None)
            .and_then(|f| f.to_frame())
            .map_err(|e| Bad::Static(e.to_string()))?;
        let v = self.topics.entry(number).or_default();
        if v.first().is_some_and(|x| x.topic != topic) {
            return Err(Bad::Field("topic number of another topic"));
        }
        if v.len() == KEEP_DESCS {
            v.remove(0);
        }
        v.push(Arc::new(d));
        Ok(topic)
    }

    /// The header of a live frame, its topic, its `seq` and its base's. Fails with
    /// [`Bad::NoDescription`] until the description it names is here.
    pub fn peek(&self, b: &[u8]) -> Result<(Topic, u64, Option<u64>), Bad> {
        let (h, _) = read_live(b)?;
        let d = self.desc(&h)?;
        let seq = seq_of(d, &h)?;
        let base = match h.base {
            0 => None,
            k => Some(seq.checked_sub(u64::from(k)).ok_or(Bad::Field("base"))?),
        };
        Ok((d.topic, seq, base))
    }

    fn desc(&self, h: &Live) -> Result<&Arc<Description>, Bad> {
        self.topics
            .get(&h.topic)
            .and_then(|v| v.iter().rev().find(|d| d.id == h.desc))
            .ok_or(Bad::NoDescription)
    }

    /// The frame `b` makes of `base` (none for a keyframe): the same value today's decoder
    /// gives. Refused unless `base` is exactly the frame it names, of the same epoch,
    /// incarnation, grid and arrays, and the codes it makes match the CRC.
    pub fn frame(&self, b: &[u8], base: Option<&CodedFrame>) -> Result<CodedFrame, Bad> {
        let (h, rest) = read_live(b)?;
        let d = self.desc(&h)?;
        let seq = seq_of(d, &h)?;
        let mut r = Rd(rest);
        let protection = if h.flags & F_PROTECTION != 0 {
            r.u32()?
        } else {
            0
        };
        let protection = protection_flags(protection)?;
        let mut meta = d.meta.clone();
        if h.flags & F_PER_FRAME != 0 {
            read_per_frame(&mut meta, &mut r)?;
        }
        if h.flags & F_EXT != 0 {
            let n = usize::from(r.u16()?);
            read_ext(&mut meta, r.take(n)?)?;
        } else if whole_meta(&meta) {
            return Err(Bad::Field("a kind whose metadata moves, without it"));
        }
        let expected: usize = d
            .arrays
            .iter()
            .map(|a| array_size(a.elem, a.len as usize))
            .sum();
        let raw = if d.arrays.is_empty() {
            r.end()?;
            Vec::new()
        } else {
            packing::inflate(r.0, expected).ok_or(Bad::Payload)?
        };
        let mut codes = Vec::with_capacity(expected);
        let base = match (h.base, base) {
            (0, _) => None,
            (k, Some(b))
                if b.topic == d.topic
                    && Some(b.stamp.seq) == seq.checked_sub(u64::from(k))
                    && b.stamp.stream_epoch == d.stream_epoch
                    && b.stamp.daemon_incarnation == d.incarnation
                    && b.stamp.grid_id == d.grid_id
                    && b.n == d.n
                    && b.arrays == d.arrays
                    && b.codes.len() == expected =>
            {
                Some(b)
            }
            _ => return Err(Bad::WrongBase),
        };
        let mut at = 0;
        for a in &d.arrays {
            let k = array_size(a.elem, a.len as usize);
            match base {
                None => packing::get_intra(&mut codes, a.elem, &raw[at..at + k]),
                Some(b) => packing::get_delta(
                    &mut codes,
                    a.elem,
                    a.unit == Unit::Deg,
                    &raw[at..at + k],
                    &b.codes[at..at + k],
                ),
            }
            at += k;
        }
        if crc32fast::hash(&codes) != h.crc {
            return Err(Bad::Crc);
        }
        Ok(CodedFrame {
            topic: d.topic,
            stamp: FrameStamp {
                seq,
                audio_sample: SampleIndex(h.audio_sample),
                stream_epoch: d.stream_epoch,
                daemon_incarnation: d.incarnation,
                config_rev: d.config_rev,
                config_applied_at: d.config_applied_at,
                capture_wall_ns: WallNs(h.capture_wall_ns),
                grid_id: d.grid_id,
                protection,
            },
            n: d.n,
            arrays: d.arrays.clone(),
            meta,
            codes,
        })
    }

    pub fn learn_audio(&mut self, b: &[u8]) -> Result<(), Bad> {
        if b.len() != AUDIO_DESC_BYTES {
            return Err(Bad::Length);
        }
        let mut r = Rd(b);
        if r.u8()? != AUDIO_DESC {
            return Err(Bad::Undefined);
        }
        let number = r.u16()?;
        let id = r.u16()?;
        let channel = r.u16()?;
        let rate = r.u32()?;
        let daemon = DaemonIncarnation(r.u64()?);
        let epoch = StreamEpoch(r.u32()?);
        self.audio.insert(
            number,
            (id, channel, rate, StreamIncarnation { daemon, epoch }),
        );
        r.end()
    }

    /// An audio block: its channel, today's header and the samples' bytes.
    pub fn audio<'a>(&self, b: &'a [u8]) -> Result<(u16, AudioHeader, &'a [u8]), Bad> {
        let mut r = Rd(b);
        if r.u8()? != AUDIO {
            return Err(Bad::Undefined);
        }
        let bits = r.u8()?;
        let flags = audio_flags(bits & !(A_CAPTURE | A_SYSTEM))?;
        let number = r.u16()?;
        let id = r.u16()?;
        let frames = u32::from(r.u16()?);
        let start = r.u48()?;
        let (capture, system) = (r.u64()?, r.u64()?);
        if r.0.len() != frames as usize * 4 {
            return Err(Bad::Length);
        }
        let &(have, channel, rate, incarnation) =
            self.audio.get(&number).ok_or(Bad::NoDescription)?;
        if have != id {
            return Err(Bad::NoDescription);
        }
        Ok((
            channel,
            AudioHeader {
                v: PROTO_VERSION,
                start_sample: start,
                frames,
                flags,
                capture_ns: (bits & A_CAPTURE != 0).then_some(capture),
                capture_system_ns: (bits & A_SYSTEM != 0).then_some(system),
                sample_rate_hz: rate,
                incarnation,
            },
            r.0,
        ))
    }
}

fn seq_of(d: &Description, h: &Live) -> Result<u64, Bad> {
    d.seq_origin
        .checked_add(u64::from(h.seq))
        .ok_or(Bad::Field("seq"))
}

fn protection_flags(bits: u32) -> Result<ProtectionFlags, Bad> {
    let p = ProtectionFlags(bits);
    if p.is_known() {
        Ok(p)
    } else {
        Err(Bad::Undefined)
    }
}

fn audio_flags(bits: u8) -> Result<AudioFlags, Bad> {
    let mut f = AudioFlags::NONE;
    for x in [AudioFlags::XRUN, AudioFlags::GAP, AudioFlags::STAMPS_MOVED] {
        if bits & x.bits() != 0 {
            f = f.with(x);
        }
    }
    // As today: a move of the stamps is a kind of gap, never alone.
    if f.bits() != bits || (f.contains(AudioFlags::STAMPS_MOVED) && !f.contains(AudioFlags::GAP)) {
        return Err(Bad::Undefined);
    }
    Ok(f)
}

pub fn encode_audio_desc(number: u16, id: u16, channel: u16, h: &AudioHeader) -> Vec<u8> {
    let mut b = Vec::with_capacity(AUDIO_DESC_BYTES);
    b.push(AUDIO_DESC);
    b.extend_from_slice(&number.to_le_bytes());
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&channel.to_le_bytes());
    b.extend_from_slice(&h.sample_rate_hz.to_le_bytes());
    b.extend_from_slice(&h.incarnation.daemon.0.to_le_bytes());
    b.extend_from_slice(&h.incarnation.epoch.0.to_le_bytes());
    b
}

pub fn encode_audio(number: u16, id: u16, h: &AudioHeader, samples: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(AUDIO_HEADER + samples.len());
    b.push(AUDIO);
    b.push(
        h.flags.bits()
            | (u8::from(h.capture_ns.is_some()) * A_CAPTURE)
            | (u8::from(h.capture_system_ns.is_some()) * A_SYSTEM),
    );
    b.extend_from_slice(&number.to_le_bytes());
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&(h.frames as u16).to_le_bytes());
    u48(&mut b, h.start_sample);
    b.extend_from_slice(&h.capture_ns.unwrap_or(0).to_le_bytes());
    b.extend_from_slice(&h.capture_system_ns.unwrap_or(0).to_le_bytes());
    b.extend_from_slice(samples);
    b
}
