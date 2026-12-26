//! The receiving side: chains, checks against the source, and what was seen when.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use ac2_proto::flow::{DataUp, frame_charge};
use ac2_proto::frame::{AudioHeader, FrameMeta, decode_audio};
use ac2_proto::{CodedFrame, Topic, WireFrame, decode_wire};
use serde_json::json;

use crate::content::{self, Content, now_ns};
use crate::flat::{self, Bad, Decoder};
use crate::recording::Recorded;
use crate::tx::Format;

/// What a frame should be, by topic and `seq`, and when it was due.
#[derive(Debug)]
pub struct Source {
    pub by: HashMap<(Topic, u64), (u64, Arc<CodedFrame>)>,
    pub content: Content,
}

impl Source {
    pub fn new(rec: &[Recorded], content: Content) -> Self {
        Self {
            by: rec
                .iter()
                .filter(|r| content.wants(&r.frame.topic))
                .map(|r| {
                    (
                        (r.frame.topic, r.frame.stamp.seq),
                        (r.at.as_nanos() as u64, Arc::clone(&r.frame)),
                    )
                })
                .collect(),
            content,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Seen {
    /// Per topic: (due, decoded), ns, of every frame newer than the one shown before it.
    pub frames: BTreeMap<String, Vec<(u64, u64)>>,
    /// Per channel and block: when it was here.
    pub audio: BTreeMap<u16, Vec<Option<u64>>>,
    pub first_ns: Option<u64>,
    pub connected_ns: Option<u64>,
    pub applied: u64,
    pub late: u64,
    pub broken: u64,
    pub malformed: u64,
    pub wrong: u64,
    pub waited: u64,
    pub duplicate_audio: u64,
    pub bytes: u64,
}

pub type SharedSeen = Arc<Mutex<Seen>>;

fn same_meta(a: &FrameMeta, b: &FrameMeta) -> bool {
    // NaN fields compare by their bytes.
    a == b || matches!((rmp_serde::to_vec(a), rmp_serde::to_vec(b)), (Ok(x), Ok(y)) if x == y)
}

fn same(a: &CodedFrame, b: &CodedFrame) -> bool {
    a.topic == b.topic
        && a.stamp == b.stamp
        && a.n == b.n
        && a.arrays == b.arrays
        && a.codes == b.codes
        && same_meta(&a.meta, &b.meta)
}

#[derive(Debug, Default)]
struct Held {
    frames: VecDeque<Arc<CodedFrame>>,
    newest: Option<u64>,
}

/// Most frames kept per topic as possible bases: a topic's frames of over 4 s.
const KEEP: usize = 256;
/// Longest a frame waits for its description or base before a keyframe is asked for, ns.
const WAIT_NS: u64 = 250_000_000;

pub struct Rx {
    format: Format,
    /// Messages arrive in the order sent (one TCP stream): a base not held is a broken
    /// chain. Else the frame waits for it a while.
    ordered: bool,
    source: Arc<Source>,
    seen: SharedSeen,
    dec: Decoder,
    held: HashMap<Topic, Held>,
    waiting: VecDeque<(u64, Vec<u8>, Option<Topic>)>,
    /// Keyframes to ask for.
    pub asks: Vec<Topic>,
    /// (topic number, low 32 bits of seq, when) of the newest applied, for acknowledgements.
    pub acks: BTreeMap<u16, (u32, u64)>,
}

enum Fail {
    Wait(Option<Topic>),
    Broken(Topic),
    Malformed,
}

impl Rx {
    pub fn new(format: Format, ordered: bool, source: Arc<Source>, seen: SharedSeen) -> Self {
        Self {
            format,
            ordered,
            source,
            seen,
            dec: Decoder::default(),
            held: HashMap::new(),
            waiting: VecDeque::new(),
            asks: Vec::new(),
            acks: BTreeMap::new(),
        }
    }

    /// Today's frame over QUIC: the topic's length, the topic, the body.
    fn split(m: &[u8]) -> Option<[&[u8]; 2]> {
        let n = usize::from(*m.first()?);
        Some([m.get(1..1 + n)?, m.get(1 + n..)?])
    }

    fn base(&self, t: Topic, seq: u64) -> Option<Arc<CodedFrame>> {
        self.held
            .get(&t)?
            .frames
            .iter()
            .rev()
            .find(|f| f.stamp.seq == seq)
            .cloned()
    }

    fn today(&mut self, parts: &[&[u8]]) -> Result<(CodedFrame, Option<u64>), Fail> {
        match decode_wire(parts).map_err(|_| Fail::Malformed)? {
            WireFrame::Key(k) => Ok((k, None)),
            WireFrame::Delta(d) => {
                let miss = if self.ordered {
                    Fail::Broken(d.topic)
                } else {
                    Fail::Wait(Some(d.topic))
                };
                let b = self.base(d.topic, d.base).ok_or(miss)?;
                Ok((d.apply(&b).map_err(|_| Fail::Malformed)?, Some(d.base)))
            }
        }
    }

    fn flat(&mut self, m: &[u8]) -> Result<Option<(CodedFrame, Option<u64>)>, Fail> {
        if m.first() == Some(&flat::DESC) {
            self.dec.learn(m).map_err(|_| Fail::Malformed)?;
            return Ok(None);
        }
        let (topic, _, base) = self.dec.peek(m).map_err(|e| match e {
            Bad::NoDescription if !self.ordered => Fail::Wait(None),
            _ => Fail::Malformed,
        })?;
        let b = match base {
            None => None,
            Some(s) => Some(self.base(topic, s).ok_or(if self.ordered {
                Fail::Broken(topic)
            } else {
                Fail::Wait(Some(topic))
            })?),
        };
        let f = self
            .dec
            .frame(m, b.as_deref())
            .map_err(|_| Fail::Malformed)?;
        let number = u16::from_le_bytes([m[2], m[3]]);
        let e = self.acks.entry(number).or_default();
        if f.stamp.seq as u32 >= e.0 {
            *e = (f.stamp.seq as u32, now_ns());
        }
        Ok(Some((f, base)))
    }

    pub fn parts(&mut self, parts: &[&[u8]]) {
        let n = parts.iter().map(|p| p.len() as u64).sum::<u64>();
        self.lock(|s| s.bytes += n);
        let r = match self.format {
            Format::Today => self.today(parts).map(Some),
            Format::Flat => self.flat(parts.first().copied().unwrap_or_default()),
        };
        self.done(r, None);
    }

    pub fn message(&mut self, m: Vec<u8>) {
        self.lock(|s| s.bytes += m.len() as u64);
        self.one(m, now_ns());
        // A description or a base may have come for what waits.
        let mut again = !self.waiting.is_empty();
        while again {
            let n = self.waiting.len();
            for _ in 0..n {
                if let Some((t, m, topic)) = self.waiting.pop_front() {
                    if now_ns() > t + WAIT_NS {
                        self.lock(|s| s.broken += 1);
                        self.asks.extend(topic);
                    } else {
                        self.one(m, t);
                    }
                }
            }
            again = self.waiting.len() < n && !self.waiting.is_empty();
        }
    }

    fn one(&mut self, m: Vec<u8>, since: u64) {
        let r = match self.format {
            Format::Today => match Self::split(&m) {
                Some(p) => self.today(&p).map(Some),
                None => Err(Fail::Malformed),
            },
            Format::Flat => self.flat(&m),
        };
        self.done(r, Some((m, since)));
    }

    fn lock(&self, f: impl FnOnce(&mut Seen)) {
        f(&mut self.seen.lock().expect("not poisoned"));
    }

    fn done(
        &mut self,
        r: Result<Option<(CodedFrame, Option<u64>)>, Fail>,
        m: Option<(Vec<u8>, u64)>,
    ) {
        match r {
            Ok(None) => {}
            Ok(Some((f, base))) => self.applied(f, base),
            Err(Fail::Broken(t)) => {
                self.lock(|s| s.broken += 1);
                self.asks.push(t);
            }
            Err(Fail::Wait(t)) => {
                self.lock(|s| s.waited += 1);
                if let Some((m, since)) = m {
                    self.waiting.push_back((since, m, t));
                }
            }
            Err(Fail::Malformed) => self.lock(|s| s.malformed += 1),
        }
    }

    fn applied(&mut self, f: CodedFrame, base: Option<u64>) {
        let now = now_ns();
        let (topic, seq) = (f.topic, f.stamp.seq);
        let source = self.source.by.get(&(topic, seq));
        let right = source.is_some_and(|(_, s)| same(s, &f));
        let h = self.held.entry(topic).or_default();
        let new = h.newest.is_none_or(|n| seq > n);
        if self.ordered {
            h.frames.clear();
        } else if let Some(b) = base {
            // The sender's base only moves forward: nothing older is named again.
            h.frames.retain(|x| x.stamp.seq >= b);
        }
        if h.frames.len() == KEEP {
            // Never the first: it is the base the sender names until it hears of a newer one.
            h.frames.remove(1);
        }
        h.frames.push_back(Arc::new(f));
        if new {
            h.newest = Some(seq);
        }
        let due = source.map(|s| s.0);
        self.lock(|s| {
            s.applied += 1;
            s.first_ns.get_or_insert(now);
            if !right {
                s.wrong += 1;
            }
            match (new, due) {
                (true, Some(d)) => s
                    .frames
                    .entry(topic.to_string())
                    .or_default()
                    .push((d, now)),
                _ => s.late += 1,
            }
        });
    }
}

/// Raw audio's receiving side.
pub struct AudioRx {
    pub format: Format,
    seen: SharedSeen,
    dec: Decoder,
}

impl AudioRx {
    pub fn new(format: Format, seen: SharedSeen) -> Self {
        Self {
            format,
            seen,
            dec: Decoder::default(),
        }
    }

    pub fn learn(&mut self, m: &[u8]) {
        if self.dec.learn_audio(m).is_err() {
            self.seen.lock().expect("not poisoned").malformed += 1;
        }
    }

    /// `false`: its description is not here yet.
    pub fn parts(&mut self, parts: &[&[u8]]) -> bool {
        let r: Result<(u16, AudioHeader, bool), Bad> = match self.format {
            Format::Today => decode_audio(parts)
                .map(|a| {
                    let right = content::block_of(&a.header).is_some_and(|k| {
                        content::samples(a.channel, k)
                            .chunks_exact(4)
                            .zip(&a.samples)
                            .all(|(x, y)| x == y.to_le_bytes())
                    });
                    (a.channel, a.header, right)
                })
                .map_err(|e| Bad::Static(e.to_string())),
            Format::Flat => {
                let m = parts.first().copied().unwrap_or_default();
                if m.first() == Some(&flat::AUDIO_DESC) {
                    self.learn(m);
                    return true;
                }
                self.dec.audio(m).map(|(ch, h, samples)| {
                    let v: Vec<f32> = samples
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    let right = content::block_of(&h).is_some_and(|k| {
                        content::samples(ch, k)
                            .chunks_exact(4)
                            .zip(&v)
                            .all(|(x, y)| x == y.to_le_bytes())
                    });
                    (ch, h, right)
                })
            }
        };
        let now = now_ns();
        let mut s = self.seen.lock().expect("not poisoned");
        match r {
            Ok((ch, h, right)) => {
                let k = content::block_of(&h);
                if !right || k.is_none_or(|k| h != content::audio_header(k)) {
                    s.wrong += 1;
                }
                if let Some(k) = k.filter(|k| *k < 1 << 24) {
                    s.first_ns.get_or_insert(now);
                    s.bytes += parts.iter().map(|p| p.len() as u64).sum::<u64>();
                    let v = s.audio.entry(ch).or_default();
                    if v.len() <= k as usize {
                        v.resize(k as usize + 1, None);
                    }
                    if v[k as usize].replace(now).is_some() {
                        s.duplicate_audio += 1;
                    }
                }
                true
            }
            Err(Bad::NoDescription) => false,
            Err(_) => {
                s.malformed += 1;
                true
            }
        }
    }
}

/// Credit owed to the daemon, as `ac2-client` counts it.
#[derive(Debug, Default)]
pub struct Owed(pub u32);

impl Owed {
    pub fn read(&mut self, bytes: usize) {
        self.0 = self.0.saturating_add(frame_charge(bytes));
    }
    pub fn take(&mut self) -> Option<DataUp> {
        let bytes = std::mem::take(&mut self.0);
        (bytes > 0).then_some(DataUp::Credit { bytes, events: 0 })
    }
}

fn pct(v: &mut [f64], q: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[((v.len() - 1) as f64 * q).round() as usize])
}

fn dist(mut v: Vec<f64>) -> serde_json::Value {
    let n = v.len();
    json!({"n": n, "p50": pct(&mut v, 0.5), "p95": pct(&mut v, 0.95), "p99": pct(&mut v, 0.99),
           "p999": pct(&mut v, 0.999), "max": pct(&mut v, 1.0)})
}

/// When the content was due: its start on this machine's clock, or unknown (two hosts).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub t0: u64,
    pub known: bool,
    /// The measured span, from the content's start.
    pub from: u64,
    pub to: u64,
    pub outage: Option<(u64, u64)>,
}

/// The run's figures. Without a common clock ages are over the least age seen.
pub fn report(seen: &Seen, source: &Source, t: Timing) -> serde_json::Value {
    let t0 = if t.known {
        t.t0 as i128
    } else {
        let f = seen
            .frames
            .values()
            .flatten()
            .map(|(d, a)| i128::from(*a) - i128::from(*d));
        let a = seen.audio.values().flat_map(|v| {
            v.iter().enumerate().filter_map(|(k, a)| {
                a.map(|a| i128::from(a) - content::block_due(k as u64).as_nanos() as i128)
            })
        });
        f.chain(a).min().unwrap_or(0)
    };
    let ms = |ns: i128| ns as f64 / 1e6;
    let inside = |d: u64| d >= t.from && d < t.to;
    let (mut curves, mut meters) = (Vec::new(), Vec::new());
    let mut topics = serde_json::Map::new();
    let (mut gap_curve, mut gap_meter) = (0f64, 0f64);
    let (mut stale_sum, mut stale_max, mut n_topics) = (0f64, 0f64, 0u32);
    let mut back = Vec::new();
    let names: std::collections::BTreeSet<String> =
        source.by.keys().map(|k| k.0.to_string()).collect();
    let (mut due_n, mut shown_n) = (0u64, 0u64);
    for name in &names {
        let v = seen.frames.get(name).cloned().unwrap_or_default();
        let curve = ["/tf", "/spec", "/rta", "/ir"]
            .iter()
            .any(|e| name.ends_with(e));
        let slow = name.ends_with("leq");
        let limit = if slow { 3_000.0 } else { 1_000.0 };
        let mut ages = Vec::new();
        // The frame shown and when it came, from the start of the span to its end.
        let mut last = (t.from as i128, t.from as i128);
        let (mut gap, mut stale) = (0f64, 0f64);
        for (d, a) in &v {
            let a = i128::from(*a) - t0;
            if inside(*d) {
                ages.push(ms(a - i128::from(*d)));
            }
            let a = a.min(t.to as i128);
            if a > t.from as i128 {
                gap = gap.max(ms(a - last.1.max(t.from as i128)));
                stale += (ms(a - last.0) - limit).clamp(0.0, ms(a - last.1).max(0.0));
            }
            last = (i128::from(*d), a);
        }
        gap = gap.max(ms(t.to as i128 - last.1));
        stale += (ms(t.to as i128 - last.0) - limit).clamp(0.0, ms(t.to as i128 - last.1).max(0.0));
        let share = stale / ms(i128::from(t.to - t.from));
        let due = source
            .by
            .iter()
            .filter(|(k, x)| k.0.to_string() == *name && inside(x.0))
            .count() as u64;
        due_n += due;
        shown_n += ages.len() as u64;
        if !slow {
            if curve {
                gap_curve = gap_curve.max(gap);
            } else {
                gap_meter = gap_meter.max(gap);
            }
            if let Some((_, end)) = t.outage
                && let Some((_, a)) = v.iter().find(|(d, _)| *d >= end)
            {
                back.push(ms(i128::from(*a) - t0 - i128::from(end)));
            }
        }
        stale_sum += share;
        stale_max = stale_max.max(share);
        n_topics += 1;
        topics.insert(
            name.clone(),
            json!({"due": due, "shown": ages.len(), "gap_ms": gap, "stale": share,
                   "age_ms": dist(ages.clone())}),
        );
        if curve {
            curves.extend(ages);
        } else {
            meters.extend(ages);
        }
    }
    let mut late = Vec::new();
    let (mut blocks, mut lost) = (0u64, 0u64);
    let mut audio_back = Vec::new();
    for ch in 0..source.content.channels() {
        let empty = Vec::new();
        let v = seen.audio.get(&ch).unwrap_or(&empty);
        let mut k = 0;
        while (content::block_due(k).as_nanos() as u64) < t.to {
            let d = content::block_due(k).as_nanos() as u64;
            if d >= t.from {
                blocks += 1;
                match v.get(k as usize).copied().flatten() {
                    Some(a) => late.push(ms(i128::from(a) - t0 - i128::from(d))),
                    None => lost += 1,
                }
            }
            k += 1;
        }
        if let Some((_, end)) = t.outage {
            let first = v.iter().enumerate().find_map(|(k, a)| {
                let d = content::block_due(k as u64).as_nanos() as u64;
                a.filter(|_| d >= end)
                    .map(|a| ms(i128::from(a) - t0 - i128::from(end)))
            });
            audio_back.extend(first);
        }
    }
    // The delay after which 99.9 % of all blocks sent are there; none if more are lost.
    let playout = {
        let mut v = late.clone();
        v.sort_by(f64::total_cmp);
        let need = (blocks as f64 * 0.999).ceil() as usize;
        (need > 0 && need <= v.len()).then(|| v[need - 1])
    };
    json!({
        "clock": if t.known { "common" } else { "relative" },
        "applied": seen.applied, "late": seen.late, "broken": seen.broken,
        "malformed": seen.malformed, "wrong": seen.wrong, "waited": seen.waited,
        "duplicate_audio": seen.duplicate_audio, "message_bytes": seen.bytes,
        "frames_due": due_n, "frames_shown": shown_n,
        "curves": dist(curves), "meters": dist(meters),
        "gap_curves_ms": gap_curve, "gap_meters_ms": gap_meter,
        "stale_mean": stale_sum / f64::from(n_topics.max(1)), "stale_max": stale_max,
        "back_ms": dist(back), "audio_back_ms": dist(audio_back),
        "audio": dist(late), "audio_blocks": blocks, "audio_lost": lost,
        "playout_999_ms": playout,
        "topics": topics,
    })
}
