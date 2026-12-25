//! Programme meters of the inputs a stream captures: the ballistic readings of
//! `rig.levels`, the true peak, the max holds and the over counts per input, and the
//! correlation and goniometer points per declared pair. They run beside the peak/RMS
//! meters, on the thread that already holds the blocks (the fan-out for a stream, the
//! preview's own thread), so they cost no copy of the audio.
//!
//! Every ballistic runs all the time: a change of `rig.levels.ballistic` reads a settled
//! detector at once instead of a meter charging from zero. What the operator chose, and
//! what a reset asks for, reach the meters through a [`SharedPolicy`] the control thread
//! refreshes and the meters read once per frame; the blocks themselves see only cached
//! values, so no lock or allocation sits on the per-block path in steady state. The
//! loudness sources ([`super::loudness`]) ride along on the same blocks and resets.
//!
//! A stream's meters run in parts, each on its own thread ([`crate::stream_meters`]): a
//! part meters a range of the inputs and the pairs and loudness sources whose first input
//! is in it, reading the other side of such a pair from the same block. The parts'
//! readings put together ([`Readings::merge`]) are those of one meter over every input.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use super::loudness::Loudness;
use ac2_core::ppm::{QuasiPeak, QuasiPeakSpec, TruePeak, Vu, dbtp};
use ac2_core::protection::peak_dbfs;
use ac2_core::stereo::{Correlator, GonioPicker, Side};
use ac2_proto::cal;
use ac2_proto::frame::{
    GONIO_POINTS, GonioFrame, GonioPair, LoudnessSourceMeta, MeterPair, PairLevels, QuietSide,
    SourceLoudness,
};
use ac2_proto::model::{
    Ballistic, Detector, DeviceId, InputSetup, LevelsSettings, LineCalEntry, MeterFace, Pair,
};

use crate::fanout::Block;

const _: () = assert!(ac2_core::stereo::GONIO_POINTS == GONIO_POINTS);

/// Resets kept for consumers that have not seen them yet; a reset is an operator's key
/// press, so a bound this generous is never reached between two frames.
const RESET_LOG: usize = 64;

/// A tone must fall this far below the over threshold before the next over counts: a
/// sustained clip is one over, not one per block.
const OVER_RELEASE_DB: f64 = 1.0;

/// What the control thread tells the meters: the rig's settings, what decides whether an
/// input may show a VU, the stream's pairs, and the resets asked for.
#[derive(Debug, Default, Clone)]
pub(crate) struct LevelsPolicy {
    pub(crate) settings: LevelsSettings,
    pub(crate) inputs: Vec<InputSetup>,
    pub(crate) line_calibrations: Vec<LineCalEntry>,
    /// What each captured input's levels read in, by device channel: the stream's
    /// calibrations as its own meters show them, for another rig to show them alike.
    pub(crate) faces: Vec<(u16, MeterFace)>,
    /// The stream's declared pairs; the preview keeps its own declaration.
    pub(crate) pairs: Vec<Pair>,
    /// `(seq, channels, wall ns)` of each reset; empty `channels` = every input. Stamped
    /// once here, so every part of a stream's meters dates the sources it resets alike.
    resets: Vec<(u64, Vec<u16>, u64)>,
    reset_seq: u64,
    /// Bumped when `inputs` or `pairs` change: the loudness sources follow both, and a
    /// count is cheaper to compare every frame than the declaration itself.
    declared: u64,
    /// When `declared` last moved (wall ns): the date of the loudness sources it starts.
    declared_at: u64,
    /// `reset_seq` when `declared` last moved: the resets after it date those sources too.
    declared_resets: u64,
    /// Bumped by every change: the stream meters copy the policy for their parts only
    /// when it moved.
    generation: u64,
}

impl LevelsPolicy {
    /// Asks every consumer to clear the max holds and over counts of `channels`.
    pub(crate) fn reset(&mut self, channels: Vec<u16>) {
        self.reset_seq += 1;
        self.resets
            .push((self.reset_seq, channels, crate::util::wall_ns()));
        if self.resets.len() > RESET_LOG {
            self.resets.remove(0);
        }
        self.generation += 1;
    }

    /// Takes the rig's settings, the line calibrations and what each input reads in.
    pub(crate) fn refresh(
        &mut self,
        settings: LevelsSettings,
        line_calibrations: &[LineCalEntry],
        faces: Vec<(u16, MeterFace)>,
    ) {
        if self.settings != settings {
            self.settings = settings;
            self.generation += 1;
        }
        if self.line_calibrations != line_calibrations {
            self.line_calibrations = line_calibrations.to_vec();
            self.generation += 1;
        }
        if self.faces != faces {
            self.faces = faces;
            self.generation += 1;
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Takes the stream's declaration; unchanged rows leave the loudness sources alone.
    pub(crate) fn declare(&mut self, inputs: &[InputSetup], pairs: &[Pair]) {
        if self.inputs != inputs {
            self.inputs = inputs.to_vec();
            self.declared += 1;
            self.declared_at = crate::util::wall_ns();
            self.declared_resets = self.reset_seq;
            self.generation += 1;
        }
        if self.pairs != pairs {
            self.pairs = pairs.to_vec();
            self.declared += 1;
            self.declared_at = crate::util::wall_ns();
            self.declared_resets = self.reset_seq;
            self.generation += 1;
        }
    }
}

pub(crate) type SharedPolicy = Arc<Mutex<LevelsPolicy>>;

/// One input's detectors and holds.
struct Input {
    true_peak: TruePeak,
    type1: QuasiPeak,
    type2: QuasiPeak,
    vu: Vu,
    /// Per detector ([`Ballistic::PEAK`] order): the reading of the interval (linear).
    interval: [f32; 4],
    /// Per detector: the highest reading since the last reset (linear).
    hold: [f32; 4],
    overs: u32,
    /// The true peak fell below the threshold's release since the last over.
    armed: bool,
    vu_offered: bool,
    /// What its levels read in on this rig's meters.
    face: MeterFace,
}

impl Input {
    fn new(sample_rate: f64) -> Self {
        Self {
            true_peak: TruePeak::new(),
            type1: QuasiPeak::new(sample_rate, &QuasiPeakSpec::TYPE1),
            type2: QuasiPeak::new(sample_rate, &QuasiPeakSpec::TYPE2),
            vu: Vu::new(sample_rate),
            interval: [0.0; 4],
            hold: [0.0; 4],
            overs: 0,
            armed: true,
            vu_offered: false,
            face: MeterFace::Dbfs,
        }
    }

    /// Meters a block; returns its true peak (linear).
    fn push(&mut self, x: &[f32], over: f32, release: f32) -> f32 {
        let tp = self.true_peak.process(x);
        let readings = [
            tp,
            self.type1.process(x),
            self.type2.process(x),
            self.vu.process(x),
        ];
        for (slot, r) in readings.into_iter().enumerate() {
            self.interval[slot] = self.interval[slot].max(r);
            self.hold[slot] = self.hold[slot].max(r);
        }
        if tp > over {
            if self.armed {
                self.overs = self.overs.saturating_add(1);
                self.armed = false;
            }
        } else if tp < release {
            self.armed = true;
        }
        tp
    }

    /// Clears the holds and the count. A tone still above the threshold at the reset is the
    /// same over, so the arming follows the release rule, not the reset.
    fn reset(&mut self) {
        self.hold = [0.0; 4];
        self.overs = 0;
    }
}

struct PairState {
    /// Its place among the declared pairs, which a frame keeps.
    order: usize,
    left: u16,
    right: u16,
    /// Metered positions of the two sides.
    li: usize,
    ri: usize,
    corr: Correlator,
    gonio: GonioPicker,
    /// The interval's samples, for the picker; bounded by its capacity.
    l: Vec<f32>,
    r: Vec<f32>,
}

/// A captured input metered by a part only as the far side of a pair it meters: its
/// samples and its true peak, for the pair's correlation and loudness. Its true-peak
/// detector starts from the samples before the block ([`Programme::tails`]), as the
/// input's own detector on its own part stands, so the pair's max true peak reads as one
/// meter's would.
struct Borrowed {
    at: usize,
    true_peak: TruePeak,
}

/// Which block channels a [`Programme`] meters, and as which device inputs.
pub(crate) struct Captured {
    /// Block channel index per metered input.
    pub(crate) idx: Vec<usize>,
    /// Device input per metered input.
    pub(crate) channels: Vec<u16>,
    pub(crate) device: DeviceId,
    pub(crate) sample_rate: u32,
}

/// Whose declaration of kinds and pairs a [`Programme`] meters by.
pub(crate) enum Declared {
    /// The stream's, followed through the policy.
    Stream,
    /// A preview's own, fixed for its life.
    Fixed {
        inputs: Vec<InputSetup>,
        pairs: Vec<Pair>,
    },
}

/// Programme meters of the block channels `idx` carrying device inputs `channels`, or of
/// the part `own` of them.
pub(crate) struct Programme {
    idx: Vec<usize>,
    channels: Vec<u16>,
    /// The positions in `idx` and `channels` whose inputs this meters; the pairs and
    /// loudness sources whose first input is among them.
    own: Range<usize>,
    device: DeviceId,
    sample_rate: f64,
    /// One per position in `own`.
    inputs: Vec<Input>,
    borrowed: Vec<Borrowed>,
    pairs: Vec<PairState>,
    /// Every declared pair with both inputs captured, as of the last [`Self::set_pairs`]:
    /// a change to any of them restarts every pair's detectors, on every part alike, as
    /// one meter over every input restarts them.
    captured_pairs: Vec<(u16, u16)>,
    /// The stream's pairs follow the policy; a preview's are declared once.
    follow_pairs: bool,
    policy: SharedPolicy,
    settings: LevelsSettings,
    /// Linear true peak of an over, and of its release.
    over: f32,
    release: f32,
    resets_seen: u64,
    declared_seen: u64,
    /// Each captured input's samples of the block being metered; only those metered here
    /// (own and borrowed) are filled.
    chans: Vec<Vec<f32>>,
    /// Each of those inputs' true peak of that block (linear).
    block_tp: Vec<f32>,
    /// Each captured input not its own: its last samples, which a true-peak detector
    /// carries from one block into the next, ready for a far side borrowed later.
    tails: Vec<[f32; CARRY]>,
    /// One past the last sample metered: a block not starting there follows a gap.
    end: Option<u64>,
    loudness: Loudness,
    seed: u64,
}

/// Samples a [`TruePeak`] carries from one block into the next.
const CARRY: usize = ac2_core::ppm::TRUE_PEAK_HISTORY - 1;

impl Programme {
    /// Meters of the inputs `c` captures, by `declared` kinds and pairs (the stream's are
    /// refreshed from the policy at every frame). `seed` decorrelates the goniometers'
    /// sampling positions. Every loudness source starts afresh.
    pub(crate) fn new(c: Captured, declared: Declared, policy: SharedPolicy, seed: u64) -> Self {
        let all = 0..c.channels.len();
        Self::part(c, declared, policy, seed, all, crate::util::wall_ns())
    }

    /// As [`Self::new`], metering only the inputs at positions `own` of those `c`
    /// captures, and the pairs and loudness sources whose first input is among them. Its
    /// loudness sources start at `opened` (wall ns), the same for every part.
    pub(crate) fn part(
        c: Captured,
        declared: Declared,
        policy: SharedPolicy,
        seed: u64,
        own: Range<usize>,
        opened: u64,
    ) -> Self {
        let follow_pairs = matches!(declared, Declared::Stream);
        let (settings, resets_seen, declared_seen, (inputs, pairs)) = {
            let p = policy.lock().unwrap_or_else(|e| e.into_inner());
            let decl = match declared {
                Declared::Stream => (p.inputs.clone(), p.pairs.clone()),
                Declared::Fixed { inputs, pairs } => (inputs, pairs),
            };
            (p.settings, p.reset_seq, p.declared, decl)
        };
        let fs = f64::from(c.sample_rate);
        let n = c.channels.len();
        let mut me = Self {
            inputs: own.clone().map(|_| Input::new(fs)).collect(),
            idx: c.idx,
            channels: c.channels,
            own,
            borrowed: Vec::new(),
            captured_pairs: Vec::new(),
            device: c.device,
            sample_rate: fs,
            pairs: Vec::new(),
            follow_pairs,
            policy,
            settings,
            over: 0.0,
            release: 0.0,
            resets_seen,
            declared_seen,
            chans: vec![Vec::new(); n],
            block_tp: vec![0.0; n],
            tails: vec![[0.0; CARRY]; n],
            end: None,
            loudness: Loudness::new(fs),
            seed,
        };
        me.set_thresholds();
        me.set_pairs(&pairs);
        me.loudness
            .declare(&inputs, &pairs, &me.channels, &me.own, opened);
        me
    }

    fn set_thresholds(&mut self) {
        let t = self.settings.over_threshold.0;
        self.over = 10f64.powf(t / 20.0) as f32;
        self.release = 10f64.powf((t - OVER_RELEASE_DB) / 20.0) as f32;
    }

    /// The positions of `p`'s two inputs when this meters it: both captured, the left
    /// one its own.
    fn sides(&self, p: &Pair) -> Option<(usize, usize)> {
        let side = |ch: u16| self.channels.iter().position(|&c| c == ch);
        let (li, ri) = (side(p.left)?, side(p.right)?);
        self.own.contains(&li).then_some((li, ri))
    }

    /// Keeps the pairs this meters ([`Self::sides`]), in `pairs` order, and borrows the
    /// far sides that are not its own (a far side borrowed before keeps its detector).
    fn set_pairs(&mut self, pairs: &[Pair]) {
        let window = f64::from(self.settings.correlation_window.seconds());
        // The picker wants the interval's samples; one second holds thirty intervals.
        let cap = self.sample_rate as usize;
        self.pairs.clear();
        self.captured_pairs = self.captured(pairs);
        for (order, p) in pairs.iter().enumerate() {
            let Some((li, ri)) = self.sides(p) else {
                continue;
            };
            self.seed = self
                .seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            self.pairs.push(PairState {
                order,
                left: p.left,
                right: p.right,
                li,
                ri,
                corr: Correlator::new(self.sample_rate, window),
                gonio: GonioPicker::new(self.sample_rate, self.seed),
                l: Vec::with_capacity(cap),
                r: Vec::with_capacity(cap),
            });
        }
        let mut before = std::mem::take(&mut self.borrowed);
        for p in &self.pairs {
            if self.own.contains(&p.ri) || self.borrowed.iter().any(|b| b.at == p.ri) {
                continue;
            }
            let true_peak = match before.iter().position(|b| b.at == p.ri) {
                Some(i) => before.swap_remove(i).true_peak,
                None => {
                    let mut t = TruePeak::new();
                    // Eleven samples fill the carry exactly; their reading is no block's.
                    t.process(&self.tails[p.ri]);
                    t
                }
            };
            self.borrowed.push(Borrowed {
                at: p.ri,
                true_peak,
            });
        }
    }

    /// The pairs of `pairs` with both inputs captured.
    fn captured(&self, pairs: &[Pair]) -> Vec<(u16, u16)> {
        let has = |ch: u16| self.channels.contains(&ch);
        pairs
            .iter()
            .filter(|p| has(p.left) && has(p.right))
            .map(|p| (p.left, p.right))
            .collect()
    }

    fn pairs_match(&self, pairs: &[Pair]) -> bool {
        let has = |ch: u16| self.channels.contains(&ch);
        let mut mine = self.captured_pairs.iter();
        pairs
            .iter()
            .filter(|p| has(p.left) && has(p.right))
            .all(|p| mine.next() == Some(&(p.left, p.right)))
            && mine.next().is_none()
    }

    pub(crate) fn push(&mut self, b: &Block) {
        // A gap, or a block the host flags as not following the last one: the K-weighting
        // state and the loudness windows must not run across it.
        if self
            .end
            .is_some_and(|e| e != b.start_sample || b.flags.breaks_continuity())
        {
            self.loudness.discontinuity();
        }
        self.end = Some(b.end_sample());
        let (over, release) = (self.over, self.release);
        for (input, m) in self.inputs.iter_mut().zip(self.own.clone()) {
            b.channel_into(self.idx[m], &mut self.chans[m]);
            self.block_tp[m] = input.push(&self.chans[m], over, release);
        }
        for f in &mut self.borrowed {
            b.channel_into(self.idx[f.at], &mut self.chans[f.at]);
            self.block_tp[f.at] = f.true_peak.process(&self.chans[f.at]);
        }
        let n = self.tails.len();
        for m in (0..self.own.start).chain(self.own.end..n) {
            keep_tail(&mut self.tails[m], b, self.idx[m]);
        }
        for p in &mut self.pairs {
            let (l, r) = (&self.chans[p.li], &self.chans[p.ri]);
            // The correlator sees every sample; only the picker's interval buffer is bounded.
            p.corr.process(l, r);
            let room = p.l.capacity() - p.l.len();
            let take = l.len().min(room);
            p.l.extend_from_slice(&l[..take]);
            p.r.extend_from_slice(&r[..take]);
        }
        self.loudness.push(&self.chans, &self.block_tp);
    }

    /// Reads the policy `p`: settings, VU offers, the stream's pairs and the resets since
    /// the last frame.
    fn sync(&mut self, p: &LevelsPolicy) {
        {
            let window_changed = p.settings.correlation_window != self.settings.correlation_window;
            self.settings = p.settings;
            if window_changed {
                let w = f64::from(self.settings.correlation_window.seconds());
                for s in &mut self.pairs {
                    s.corr.set_window(w);
                }
            }
            for (i, &ch) in self.channels[self.own.clone()].iter().enumerate() {
                self.inputs[i].vu_offered =
                    cal::offers_vu(&p.inputs, &p.line_calibrations, &self.device, ch);
                self.inputs[i].face = p
                    .faces
                    .iter()
                    .find(|(c, _)| *c == ch)
                    .map_or(MeterFace::Dbfs, |(_, f)| *f);
            }
            for (seq, channels, at) in &p.resets {
                if *seq <= self.resets_seen {
                    continue;
                }
                for (i, &ch) in self.channels[self.own.clone()].iter().enumerate() {
                    if channels.is_empty() || channels.contains(&ch) {
                        self.inputs[i].reset();
                    }
                }
                self.loudness.reset(channels, *at);
            }
            self.resets_seen = p.reset_seq;
        }
        if self.follow_pairs && p.declared != self.declared_seen {
            self.declared_seen = p.declared;
            self.loudness.declare(
                &p.inputs,
                &p.pairs,
                &self.channels,
                &self.own,
                p.declared_at,
            );
            // A reset asked after the declaration covers the sources it started: applied
            // again in order, it dates them as one meter running all along would.
            for (_, channels, at) in p.resets.iter().filter(|r| r.0 > p.declared_resets) {
                self.loudness.reset(channels, *at);
            }
        }
        self.set_thresholds();
        if self.follow_pairs && !self.pairs_match(&p.pairs) {
            self.set_pairs(&p.pairs);
        }
    }

    /// The interval's readings, then a new interval. `points`: the goniometer frame too
    /// (someone receives it).
    pub(crate) fn take(&mut self, points: bool) -> Readings {
        let policy = Arc::clone(&self.policy);
        {
            let p = policy.lock().unwrap_or_else(|e| e.into_inner());
            self.sync(&p);
        }
        self.readings(points)
    }

    /// As [`Self::take`], by the policy `p` as the stream meters gave it to every part of
    /// this frame alike.
    pub(crate) fn take_with(&mut self, p: &LevelsPolicy, points: bool) -> Readings {
        self.sync(p);
        self.readings(points)
    }

    fn readings(&mut self, points: bool) -> Readings {
        let chosen = self.settings.ballistic;
        let gate = self.settings.correlation_gate.0;
        let mut out = Readings {
            ballistic: chosen,
            ppm: Vec::with_capacity(self.inputs.len()),
            reads: Vec::with_capacity(self.inputs.len()),
            faces: Vec::with_capacity(self.inputs.len()),
            true_peak: Vec::with_capacity(self.inputs.len()),
            max: Vec::with_capacity(self.inputs.len()),
            overs: Vec::with_capacity(self.inputs.len()),
            pairs: Vec::with_capacity(self.pairs.len()),
            pair_levels: Vec::with_capacity(self.pairs.len()),
            pair_order: self.pairs.iter().map(|p| p.order).collect(),
            sources: self.loudness.sources(),
            source_order: self.loudness.orders(),
            loudness: self.loudness(),
            gonio: points.then(|| GonioFrame {
                pairs: Vec::with_capacity(self.pairs.len()),
            }),
        };
        for i in &mut self.inputs {
            // Under a loudness ballistic the bars read the sources' loudness; each input's
            // own column stays a peak reading, its true peak, so the frame says what it is.
            let d = Detector::reading(chosen, i.vu_offered);
            out.reads.push(d);
            out.faces.push(i.face);
            let k = slot(d.ballistic());
            out.ppm.push(peak_dbfs(f64::from(i.interval[k])) as f32);
            out.true_peak
                .push(dbtp(i.interval[slot(Ballistic::TruePeak)]));
            out.max.push(peak_dbfs(f64::from(i.hold[k])) as f32);
            out.overs.push(i.overs);
            i.interval = [0.0; 4];
        }
        for p in &mut self.pairs {
            let c = p.corr.reading(gate);
            out.pairs.push(MeterPair {
                left: p.left,
                right: p.right,
            });
            out.pair_levels.push(PairLevels {
                correlation: c.r,
                quiet: c.quiet.map(|s| match s {
                    Side::Left => QuietSide::Left,
                    Side::Right => QuietSide::Right,
                    Side::Both => QuietSide::Both,
                }),
            });
            if let Some(g) = &mut out.gonio {
                let mut pts = [[0i8; 2]; GONIO_POINTS];
                let gain_dbfs = p.gonio.pick(&p.l, &p.r, &mut pts);
                g.pairs.push(GonioPair {
                    left: p.left,
                    right: p.right,
                    gain_dbfs,
                    points: pts.to_vec(),
                });
            }
            p.l.clear();
            p.r.clear();
        }
        out
    }

    /// The loudness of every source (docs/design/programme-meter.md §6.1): pairs first in
    /// `pair_levels` order, then unpaired line and digital inputs ascending by channel.
    fn loudness(&mut self) -> Vec<SourceLoudness> {
        self.loudness.readings()
    }
}

/// Shifts block channel `ch`'s last samples of `b` into `tail`, as a [`TruePeak`] shifts
/// its carry.
fn keep_tail(tail: &mut [f32; CARRY], b: &Block, ch: usize) {
    let n = usize::from(b.channels).max(1);
    debug_assert!(ch < n, "block channel {ch} of {n}");
    let frames = b.data.len() / n;
    let take = frames.min(CARRY);
    tail.copy_within(take.., 0);
    for (k, t) in tail[CARRY - take..].iter_mut().enumerate() {
        *t = b.data[(frames - take + k) * n + ch];
    }
}

/// A loudness ballistic has no detector of its own: it reads the true-peak slot.
fn slot(b: Ballistic) -> usize {
    Ballistic::PEAK
        .iter()
        .position(|&x| x == b)
        .unwrap_or_default()
}

/// One interval's programme readings.
pub(crate) struct Readings {
    pub(crate) ballistic: Ballistic,
    pub(crate) ppm: Vec<f32>,
    /// Which detector each `ppm` holds.
    pub(crate) reads: Vec<Detector>,
    /// What each input's levels read in.
    pub(crate) faces: Vec<MeterFace>,
    pub(crate) true_peak: Vec<f32>,
    pub(crate) max: Vec<f32>,
    pub(crate) overs: Vec<u32>,
    /// The metered pairs, and their readings one per pair.
    pub(crate) pairs: Vec<MeterPair>,
    pub(crate) pair_levels: Vec<PairLevels>,
    /// Each pair's place among the declared pairs.
    pub(crate) pair_order: Vec<usize>,
    /// The loudness sources, and their readings one per source.
    pub(crate) sources: Vec<LoudnessSourceMeta>,
    pub(crate) loudness: Vec<SourceLoudness>,
    /// Each source's place among the stream's sources.
    pub(crate) source_order: Vec<usize>,
    pub(crate) gonio: Option<GonioFrame>,
}

#[path = "programme_merge.rs"]
mod merge;

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_audio::BlockFlags;
    use ac2_proto::model::CorrelationWindow;
    use ac2_proto::units::{Dbfs, Dbtp};

    fn policy(settings: LevelsSettings, pairs: Vec<Pair>) -> SharedPolicy {
        Arc::new(Mutex::new(LevelsPolicy {
            settings,
            pairs,
            ..LevelsPolicy::default()
        }))
    }

    /// Two channels: a 997 Hz sine at `amp` on both (mono) when `mono`, else the right
    /// silent.
    fn block(start: u64, frames: u32, amp: f32, mono: bool) -> Block {
        let fs = 48_000.0;
        let mut data = Vec::with_capacity(frames as usize * 2);
        for i in 0..frames {
            let t = (start + u64::from(i)) as f64 / fs;
            let v = amp * (2.0 * std::f64::consts::PI * 997.0 * t).sin() as f32;
            data.push(v);
            data.push(if mono { v } else { 0.0 });
        }
        Block::new(start, frames, 2, BlockFlags::NONE, 0, data)
    }

    fn programme(settings: LevelsSettings) -> (Programme, SharedPolicy) {
        let pairs = vec![Pair {
            left: 0,
            right: 1,
            name: None,
        }];
        let p = policy(settings, pairs.clone());
        let m = Programme::new(
            Captured {
                idx: vec![0, 1],
                channels: vec![0, 1],
                device: DeviceId("fake".into()),
                sample_rate: 48_000,
            },
            Declared::Stream,
            Arc::clone(&p),
            7,
        );
        (m, p)
    }

    /// A sustained tone above the threshold is one over, counted once; the max holds it.
    #[test]
    fn a_sustained_over_counts_once_and_a_reset_clears_it() {
        let settings = LevelsSettings {
            over_threshold: Dbtp(-30.0),
            ..LevelsSettings::default()
        };
        let (mut m, p) = programme(settings);
        let mut start = 0;
        for _ in 0..60 {
            m.push(&block(start, 512, 0.1, true));
            start += 512;
        }
        let r = m.take(true);
        assert_eq!(r.overs, [1, 1]);
        assert!((r.true_peak[0] + 20.0).abs() < 0.2, "{:?}", r.true_peak);
        assert!((r.max[0] + 20.0).abs() < 0.2, "{:?}", r.max);
        assert_eq!(r.ballistic, Ballistic::TruePeak);
        // Mono: full correlation, a vertical figure.
        assert_eq!(r.pair_levels.len(), 1);
        assert!(r.pair_levels[0].correlation.expect("mono correlates") > 0.99);
        let g = r.gonio.expect("points asked for");
        assert_eq!(g.pairs[0].points.len(), GONIO_POINTS);
        assert!(g.pairs[0].points.iter().all(|p| p[0] == 0));
        assert!(g.pairs[0].points.iter().any(|p| p[1].abs() > 100));
        // Silence: no new over, the holds stay. The first silent interval still reads the
        // interpolator's tail of the tone; the second is quiet.
        for _ in 0..30 {
            m.push(&block(start, 512, 0.0, true));
            start += 512;
        }
        m.take(false);
        for _ in 0..30 {
            m.push(&block(start, 512, 0.0, true));
            start += 512;
        }
        let r = m.take(false);
        assert_eq!(r.overs, [1, 1]);
        assert!((r.max[0] + 20.0).abs() < 0.2);
        assert_eq!(r.ppm[0], f32::NEG_INFINITY);
        p.lock().expect("policy").reset(vec![0]);
        let r = m.take(false);
        assert_eq!(r.overs, [0, 1]);
        assert_eq!(r.max[0], f32::NEG_INFINITY);
        // Back above: a second over, after the release.
        m.push(&block(start, 512, 0.1, true));
        let r = m.take(false);
        assert_eq!(r.overs, [1, 2]);
    }

    fn line(channel: u16) -> InputSetup {
        InputSetup {
            channel,
            kind: ac2_proto::model::InputKind::Line,
            pair: None,
        }
    }

    /// A source that stays in the set keeps its meter across a change of the declaration;
    /// one that changed starts afresh; a mic has none.
    #[test]
    fn a_redeclaration_keeps_the_sources_that_did_not_change() {
        use ac2_proto::frame::LoudnessSource::{Input as In, Pair as P};
        let (mut m, p) = programme(LevelsSettings::default());
        let source = |r: &Readings| r.sources.iter().map(|l| l.source).collect::<Vec<_>>();
        // Undeclared inputs are mics: no loudness.
        assert!(m.take(false).loudness.is_empty());
        p.lock().expect("policy").declare(&[line(0), line(1)], &[]);
        let mut start = 0;
        let run = |m: &mut Programme, start: &mut u64, blocks: u32| {
            for _ in 0..blocks {
                m.push(&block(*start, 480, 0.1, true));
                *start += 480;
            }
        };
        let r = m.take(false);
        assert_eq!(r.loudness.len(), 2, "declared, no block metered yet");
        assert_eq!(r.loudness[0].duration.0, 0.0);
        assert_eq!(r.loudness[0].max_true_peak.0, f64::NEG_INFINITY);
        run(&mut m, &mut start, 100);
        let r = m.take(false);
        assert_eq!(source(&r), [In { channel: 0 }, In { channel: 1 }]);
        assert!(
            (r.loudness[0].duration.0 - 1.0).abs() < 1e-9,
            "{:?}",
            r.loudness[0]
        );
        // Input 1 becomes a mic: input 0 keeps its second, input 1 has no source.
        let mut mic = line(1);
        mic.kind = ac2_proto::cal::default_kind();
        p.lock().expect("policy").declare(&[line(0), mic], &[]);
        run(&mut m, &mut start, 50);
        let r = m.take(false);
        assert_eq!(source(&r), [In { channel: 0 }]);
        assert!((r.loudness[0].duration.0 - 1.5).abs() < 1e-9);
        // Paired: a new source, input 0's own is dropped.
        let pair = Pair {
            left: 0,
            right: 1,
            name: None,
        };
        p.lock()
            .expect("policy")
            .declare(&[line(0), line(1)], &[pair]);
        assert_eq!(source(&m.take(false)), [P { left: 0, right: 1 }]);
        run(&mut m, &mut start, 50);
        let r = m.take(false);
        assert!((r.loudness[0].duration.0 - 0.5).abs() < 1e-9);
        // A gap in the sample index restarts the windows; integrated carries on.
        start += 48_000;
        run(&mut m, &mut start, 10);
        let r = m.take(false);
        let l = &r.loudness[0];
        assert_eq!(l.momentary.0, f64::NEG_INFINITY, "{l:?}");
        assert!(l.integrated.is_some(), "{l:?}");
        assert!((l.duration.0 - 0.6).abs() < 1e-9);
        assert!((l.max_true_peak.0 + 20.0).abs() < 0.2, "{l:?}");
        // Contiguous blocks the host flags as breaking continuity restart the windows too.
        for flag in [BlockFlags::XRUN, BlockFlags::DISCONTINUITY] {
            run(&mut m, &mut start, 50);
            let before = m.take(false).loudness[0];
            assert!(before.momentary.0.is_finite(), "{before:?}");
            let mut b = block(start, 480, 0.1, true);
            b.flags = flag;
            m.push(&b);
            start += 480;
            let l = m.take(false).loudness[0];
            assert_eq!(l.momentary.0, f64::NEG_INFINITY, "{flag:?}: {l:?}");
            assert_eq!(l.integrated, before.integrated, "{flag:?}");
        }
        // A contiguous unflagged run restarts nothing: short-term fills and stays.
        run(&mut m, &mut start, 310);
        let l = m.take(false).loudness[0];
        assert!((l.short_term.0 + 20.0).abs() < 0.1, "{l:?}");
        run(&mut m, &mut start, 1);
        let l = m.take(false).loudness[0];
        assert!((l.short_term.0 + 20.0).abs() < 0.1, "{l:?}");
        assert!((l.momentary.0 + 20.0).abs() < 0.1, "{l:?}");
    }

    /// A capture of device inputs 2, 3 and 5 (block channels 0, 1, 2): the pair 3+5 and the
    /// single line input 2 find their samples by metered position, not device number.
    #[test]
    fn a_sparse_capture_meters_each_source_on_its_own_inputs() {
        use ac2_proto::frame::LoudnessSource::{Input as In, Pair as P};
        let pair = Pair {
            left: 3,
            right: 5,
            name: None,
        };
        let p = policy(LevelsSettings::default(), Vec::new());
        p.lock()
            .expect("policy")
            .declare(&[line(2), line(3), line(5)], std::slice::from_ref(&pair));
        let mut m = Programme::new(
            Captured {
                idx: vec![0, 1, 2],
                channels: vec![2, 3, 5],
                device: DeviceId("fake".into()),
                sample_rate: 48_000,
            },
            Declared::Stream,
            Arc::clone(&p),
            7,
        );
        // Inputs 2 and 3 carry the tone, input 5 (the pair's right) is silent.
        let fs = 48_000.0;
        let mut start = 0u64;
        let mut run = |m: &mut Programme, blocks: u32| {
            for _ in 0..blocks {
                let mut data = Vec::with_capacity(480 * 3);
                for i in 0..480u64 {
                    let t = (start + i) as f64 / fs;
                    let v = 0.1 * (2.0 * std::f64::consts::PI * 997.0 * t).sin() as f32;
                    data.extend_from_slice(&[v, v, 0.0]);
                }
                m.push(&Block::new(start, 480, 3, BlockFlags::NONE, 0, data));
                start += 480;
            }
        };
        run(&mut m, 100);
        let r = m.take(false);
        assert_eq!(r.pair_levels.len(), 1);
        assert_eq!((r.pairs[0].left, r.pairs[0].right), (3, 5));
        assert_eq!(r.pair_levels[0].quiet, Some(QuietSide::Right));
        assert_eq!(r.pair_levels[0].correlation, None);
        assert!((r.true_peak[1] + 20.0).abs() < 0.2, "{:?}", r.true_peak);
        assert_eq!(r.true_peak[2], f32::NEG_INFINITY);
        let sources: Vec<_> = r.sources.iter().map(|l| l.source).collect();
        assert_eq!(sources, [P { left: 3, right: 5 }, In { channel: 2 }]);
        // One side of a pair carries a −20 dBFS sine: its mean square is the single
        // channel's, 3 dB under the same tone on both sides.
        let (pl, il) = (r.loudness[0], r.loudness[1]);
        let (pl_since, il_since) = (r.sources[0].since, r.sources[1].since);
        assert!((pl.max_true_peak.0 + 20.0).abs() < 0.2, "{pl:?}");
        assert!((pl.momentary.0 + 23.01).abs() < 0.1, "{pl:?}");
        assert!((il.momentary.0 + 23.01).abs() < 0.1, "{il:?}");
        assert!((il.max_true_peak.0 + 20.0).abs() < 0.2, "{il:?}");
        // A reset of input 5 restarts the pair, not input 2.
        std::thread::sleep(std::time::Duration::from_millis(2));
        p.lock().expect("policy").reset(vec![5]);
        m.take(false);
        run(&mut m, 10);
        let r = m.take(false);
        let (p2, i2) = (r.loudness[0], r.loudness[1]);
        assert!(r.sources[0].since.0 > pl_since.0, "{p2:?}");
        assert!(p2.duration.0 <= 0.1 + 1e-9, "{p2:?}");
        assert_eq!(p2.integrated, None, "{p2:?}");
        assert_eq!(r.sources[1].since, il_since);
        assert!((i2.duration.0 - 1.1).abs() < 1e-9, "{i2:?}");
        assert!(i2.integrated.is_some());
    }

    /// A silent right side reads quiet, never a correlation.
    #[test]
    fn a_quiet_side_is_named_and_the_window_follows_the_rig() {
        let (mut m, p) = programme(LevelsSettings::default());
        let mut start = 0;
        for _ in 0..30 {
            m.push(&block(start, 512, 0.1, false));
            start += 512;
        }
        let r = m.take(false);
        assert_eq!(r.pair_levels[0].quiet, Some(QuietSide::Right));
        assert_eq!(r.pair_levels[0].correlation, None);
        {
            let mut g = p.lock().expect("policy");
            g.settings.correlation_window = CorrelationWindow::Short;
            g.settings.ballistic = Ballistic::Vu;
            g.settings.correlation_gate = Dbfs(-200.0);
        }
        m.push(&block(start, 512, 0.1, false));
        let r = m.take(false);
        // VU chosen but not offered on an input without a line calibration: true peak.
        assert_eq!(r.ballistic, Ballistic::Vu);
        assert!((r.ppm[0] + 20.0).abs() < 0.2, "{:?}", r.ppm);
        // Silence is below any gate.
        assert_eq!(r.pair_levels[0].quiet, Some(QuietSide::Right));
        assert_eq!(m.settings.correlation_window, CorrelationWindow::Short);
    }

    #[test]
    fn two_silent_sides_are_named_both() {
        let (mut m, _) = programme(LevelsSettings::default());
        m.push(&block(0, 512, 0.0, true));
        let r = m.take(false);
        assert_eq!(r.pair_levels[0].quiet, Some(QuietSide::Both));
        assert_eq!(r.pair_levels[0].correlation, None);
    }

    /// Under either loudness ballistic each input's own column is its true peak and hold.
    #[test]
    fn a_loudness_ballistic_reads_each_inputs_true_peak() {
        for b in [Ballistic::Momentary, Ballistic::ShortTerm] {
            let settings = LevelsSettings {
                ballistic: b,
                ..LevelsSettings::default()
            };
            let (mut m, _p) = programme(settings);
            let mut start = 0;
            for _ in 0..30 {
                m.push(&block(start, 512, 0.1, false));
                start += 512;
            }
            let r = m.take(false);
            assert_eq!(r.ballistic, b);
            assert_eq!(r.ppm[0], r.true_peak[0], "{b:?}");
            assert!((r.ppm[0] + 20.0).abs() < 0.2, "{:?}", r.ppm);
            assert!((r.max[0] - r.ppm[0]).abs() < 0.01, "{:?}", r.max);
        }
    }
}
