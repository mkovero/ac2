//! What made a step's stamps: each stamp's innovation split into the four clock relations
//! that place a remote capture on this rig's timeline, for the journal.
//!
//! The capture of remote sample `n` is placed at this rig's index
//! `i_ref + rate·(S_A(c_A) − S_B(h_ref))`: `c_A` the remote rig's capture stamp, `S_A` its
//! stamp line onto system time, `(i_ref, h_ref)` this rig's newest stamped block and `S_B`
//! its stamp line. Over the rate that is, in seconds and as how much later the capture lies
//! (the journal's sign),
//!
//! ```text
//!   (c_A − n/rate)            their capture stamps against their audio index
//! + (S_A(c_A) − c_A)          their system map
//! − (S_B(h_ref) − h_ref)      our system map
//! − (h_ref − i_ref/rate)      our capture stamps against our audio index
//! ```
//!
//! plus `i_ref/rate − n/rate`, the index relation the servo tracks. Each part runs on a line
//! (a rate offset); the servo's line is their sum, so a stamp's innovation is the sum of each
//! part's distance from its own line, fitted over the seconds before the stamps in
//! question. What the parts leave is the servo's own error and anything outside the four
//! (the placement's arithmetic, a bunched second).

use std::fmt::Write as _;

use ac2_core::clock_map::StampLine;
use ac2_proto::frame::AudioHeader;
use ac2_resampler::servo::Innovation;

use super::journal::StepStamps;
use super::{STEP_OF, STEP_STAMPS, Second};
use crate::capture_clock::{PairTally, part_bound_s, refused_text};

/// The parts, in this order.
const NAMES: [&str; 4] = [
    "their system map",
    "their capture stamps",
    "our system map",
    "our capture stamps",
];
const THEIR_MAP: usize = 0;
const OUR_MAP: usize = 2;
/// Seconds kept: the trend's and a step's.
const RING: usize = TREND + STEP_OF as usize;
/// Seconds a part's line is fitted over, and the fewest it is fitted on.
const TREND: usize = 16;
const TREND_MIN: usize = 4;

/// One remote frame's clocks, as the joiner holds them when it places the frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameParts {
    start: u64,
    capture_ns: u64,
    system_ns: u64,
    /// This rig's newest stamped block (index, stamp) and its stamp line.
    reference: (u64, u64),
    line: StampLine,
    pairs: PairTally,
}

impl FrameParts {
    /// The remote frame `h` placed through this rig's `reference` and `line`; `None` when
    /// either rig's stamps are missing.
    pub(crate) fn of(
        h: &AudioHeader,
        reference: Option<(u64, u64)>,
        line: Option<StampLine>,
        pairs: PairTally,
    ) -> Option<Self> {
        Some(Self {
            start: h.start_sample,
            capture_ns: h.capture_ns?,
            system_ns: h.capture_system_ns?,
            reference: reference?,
            line: line?,
            pairs,
        })
    }
}

/// The first frame's raw values, which every later one is taken against: only differences
/// go through `f64` (system time near 2⁶⁰ ns would round to 256 ns there).
#[derive(Debug, Clone, Copy)]
pub(super) struct Base {
    start: u64,
    capture_ns: u64,
    their_map: i128,
    reference: (u64, u64),
    our_map: i128,
}

fn diff(a: u64, b: u64) -> f64 {
    (i128::from(a) - i128::from(b)) as f64
}

impl Base {
    fn of(f: &FrameParts) -> Self {
        Self {
            start: f.start,
            capture_ns: f.capture_ns,
            their_map: i128::from(f.system_ns) - i128::from(f.capture_ns),
            reference: f.reference,
            our_map: Self::line_offset(&f.line, f.reference.1).0,
        }
    }

    /// `S(stamp) − stamp` of `line`, ns: a whole part and a fraction.
    fn line_offset(line: &StampLine, stamp: u64) -> (i128, f64) {
        let whole = i128::from(line.system_ns) - i128::from(line.epoch_stamp_ns);
        (whole, diff(stamp, line.epoch_stamp_ns) * line.ppm * 1e-6)
    }

    /// The frame's time (s, on the remote index) and its four parts, each as how much later
    /// it places the capture, ns, against this base.
    fn values(&self, f: &FrameParts, rate: u32) -> (f64, [f64; 4]) {
        let ns_per = 1e9 / f64::from(rate);
        let x = diff(f.start, self.start) / f64::from(rate);
        let their_cap = diff(f.capture_ns, self.capture_ns) - diff(f.start, self.start) * ns_per;
        let their_map =
            (i128::from(f.system_ns) - i128::from(f.capture_ns) - self.their_map) as f64;
        let (whole, frac) = Self::line_offset(&f.line, f.reference.1);
        let our_map = (whole - self.our_map) as f64 + frac;
        let our_cap =
            diff(f.reference.1, self.reference.1) - diff(f.reference.0, self.reference.0) * ns_per;
        (x, [their_map, their_cap, -our_map, -our_cap])
    }
}

/// A second's frames' parts, summed.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Sums {
    x: f64,
    v: [f64; 4],
    n: u32,
    pairs: PairTally,
    /// The oldest our map was, going on its slope, as any of the frames was placed, s.
    age_s: Option<f64>,
}

/// A second's parts: the mean over its frames.
#[derive(Debug, Clone, Copy)]
pub(super) struct Means {
    x: f64,
    v: [f64; 4],
    pairs: PairTally,
    age_s: Option<f64>,
}

impl Sums {
    fn add(&mut self, x: f64, v: [f64; 4], pairs: PairTally) {
        self.x += x;
        for (s, v) in self.v.iter_mut().zip(v) {
            *s += v;
        }
        self.n += 1;
        self.pairs = pairs;
        self.age_s = older(self.age_s, pairs.age_s);
    }

    /// The means, when every frame of `s` brought its parts.
    fn means(&self, s: &Second) -> Option<Means> {
        (self.n == s.n && self.n > 0).then(|| {
            let n = f64::from(self.n);
            Means {
                x: self.x / n,
                v: self.v.map(|v| v / n),
                pairs: self.pairs,
                age_s: self.age_s,
            }
        })
    }
}

fn older(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Adds a frame to `second` as [`Second::add`] does, its parts `f` to `open` beside it;
/// the second it closed, with its parts' means when every frame brought them.
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    base: &mut Option<Base>,
    open: &mut Option<Sums>,
    second: &mut Option<Second>,
    rate: u32,
    start: u64,
    frames: u32,
    local: f64,
    f: Option<&FrameParts>,
) -> Option<(Second, Option<Means>)> {
    let before = second.map(|s| (s.j, s.n));
    let closed = Second::add(second, rate, start, frames, local);
    let after = second.map(|s| (s.j, s.n));
    if before == after {
        // Dropped, bunched behind a closed second.
        return None;
    }
    // In: a second of one frame is a new one.
    let ended = if after.is_some_and(|a| a.1 == 1) {
        open.replace(Sums::default())
    } else {
        None
    };
    let sums = open.get_or_insert_with(Sums::default);
    if let Some(f) = f {
        let b = *base.get_or_insert_with(|| Base::of(f));
        let (x, v) = b.values(f, rate);
        sums.add(x, v, f.pairs);
    }
    closed.map(|c| (c, ended.and_then(|e| e.means(&c))))
}

/// Each part's line over seconds before the ones judged.
#[derive(Debug, Clone, Copy)]
pub(super) struct Trends {
    mx: f64,
    my: [f64; 4],
    slope: [f64; 4],
}

impl Trends {
    fn of<'a>(seconds: impl Iterator<Item = &'a Means> + Clone) -> Option<Self> {
        let n = seconds.clone().count();
        if n < TREND_MIN {
            return None;
        }
        let nf = n as f64;
        let mx = seconds.clone().map(|m| m.x).sum::<f64>() / nf;
        let mut my = [0.0; 4];
        for m in seconds.clone() {
            for (a, v) in my.iter_mut().zip(m.v) {
                *a += v / nf;
            }
        }
        let (mut sxx, mut sxy) = (0.0, [0.0; 4]);
        for m in seconds {
            let dx = m.x - mx;
            sxx += dx * dx;
            for k in 0..4 {
                sxy[k] += dx * (m.v[k] - my[k]);
            }
        }
        (sxx > 0.0).then(|| Self {
            mx,
            my,
            slope: sxy.map(|s| s / sxx),
        })
    }

    /// The second's parts against their lines, ns.
    fn residual(&self, m: &Means) -> [f64; 4] {
        std::array::from_fn(|k| m.v[k] - (self.my[k] + self.slope[k] * (m.x - self.mx)))
    }
}

/// The seconds fed to the servo, newest last, each with its parts when every frame brought
/// them: fixed storage, nothing allocated per second.
#[derive(Debug, Default)]
pub(super) struct Parts {
    base: Option<Base>,
    open: Option<Sums>,
    ring: [Option<Means>; RING],
    /// The next slot written, and the seconds held.
    head: usize,
    len: usize,
}

impl Parts {
    /// [`add`] on this rig's open second.
    pub(super) fn add(
        &mut self,
        second: &mut Option<Second>,
        rate: u32,
        start: u64,
        frames: u32,
        local: f64,
        f: Option<&FrameParts>,
    ) -> Option<(Second, Option<Means>)> {
        add(
            &mut self.base,
            &mut self.open,
            second,
            rate,
            start,
            frames,
            local,
            f,
        )
    }

    /// A second's stamp fed to the servo, with its parts.
    pub(super) fn fed(&mut self, m: Option<Means>) {
        self.ring[self.head] = m;
        self.head = (self.head + 1) % RING;
        self.len = (self.len + 1).min(RING);
    }

    /// The servo started over: the seconds before belong to another stretch of the clocks.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The `k`-th second fed back from the newest; `None` past those held.
    fn back(&self, k: usize) -> Option<Option<&Means>> {
        (k < self.len).then(|| self.ring[(self.head + RING - 1 - k) % RING].as_ref())
    }

    /// The step's stamps split: the last [`STEP_OF`] seconds fed are its stamps (fewer kept
    /// are the newest), each part's line fitted over the seconds before them.
    pub(super) fn split(&self, stamps: &StepStamps) -> Split {
        let n = STEP_OF as usize;
        let second = |j: usize| self.back(n - 1 - j).flatten();
        let trends = Trends::of((n..n + TREND).filter_map(|k| self.back(k).flatten()));
        let bound = part_bound_s() * 1e9;
        let mut split = Split {
            beyond: 0,
            total_s: 0.0,
            parts: None,
            newest_pair: second(n - 1).and_then(|m| m.pairs.newest),
            our_pairs: 0,
            our_refused: None,
            our_age_s: (0..n)
                .filter_map(second)
                .fold(None, |a, m| older(a, m.age_s)),
            their_seconds: (0, 0),
            maps_out_step: None,
            lines: self.base.zip(trends),
        };
        let first = self.back(n).flatten().or_else(|| second(0));
        if let (Some(a), Some(b)) = (first, second(n - 1)) {
            split.our_pairs = b.pairs.beyond.saturating_sub(a.pairs.beyond);
            split.our_refused = b.pairs.refused.zip(a.pairs.refused).map(|(b, a)| b - a);
        }
        let mut sum = [0.0; 4];
        let mut parts_whole = trends.is_some();
        let mut beyond_out = Some(0u32);
        for (j, k) in stamps.kept.iter().enumerate() {
            let Some(k) = k else { continue };
            let res = trends.zip(second(j)).map(|(t, m)| t.residual(m));
            if let Some(r) = res {
                split.their_seconds.1 += 1;
                split.their_seconds.0 += u32::from(r[THEIR_MAP].abs() > bound);
            }
            beyond_out = match (beyond_out, k.judged, res) {
                (Some(c), Some(i), Some(r)) => {
                    let later = -i.ahead_s * 1e9 - r[THEIR_MAP] - r[OUR_MAP];
                    Some(c + u32::from(later.abs() > i.gate_s * 1e9))
                }
                (Some(c), None, _) => Some(c),
                _ => None,
            };
            if !k.beyond {
                continue;
            }
            let Some(against) = stamps.against[j] else {
                continue;
            };
            split.beyond += 1;
            split.total_s += -against.ahead_s;
            match res {
                Some(r) => sum.iter_mut().zip(r).for_each(|(s, r)| *s += r),
                None => parts_whole = false,
            }
        }
        if split.beyond > 0 {
            let n = f64::from(split.beyond);
            split.total_s /= n;
            split.parts = parts_whole.then(|| sum.map(|s| s / n * 1e-9));
        }
        split.maps_out_step = beyond_out.map(|c| c >= STEP_STAMPS);
        split
    }
}

/// A step's stamps split into the four parts, as the journal gives them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Split {
    /// The stamps beyond the gate the means are over.
    pub(crate) beyond: u32,
    /// Their mean against the servo's line from before them, as how much later the capture
    /// lies, s.
    pub(crate) total_s: f64,
    /// Each part's mean, in [`NAMES`]' order, the same sign, s; `None`: too few seconds
    /// before the stamps to fit the parts' lines on, or a stamp without its parts.
    pub(crate) parts: Option<[f64; 4]>,
    /// This rig's newest map pair when the step was told: off the line of the pairs before
    /// it, and how far it moved the map, s.
    pub(crate) newest_pair: Option<(f64, f64)>,
    /// This rig's map pairs that moved its map beyond [`part_bound_s`] in the step's seconds.
    pub(crate) our_pairs: u64,
    /// This rig's map reads refused in the step's seconds; `None` where its stamp clock
    /// refuses none.
    pub(crate) our_refused: Option<u64>,
    /// The longest this rig's map had gone on its slope as the step's frames were placed, s.
    pub(crate) our_age_s: Option<f64>,
    /// The step's seconds whose part of the remote rig's map was beyond [`part_bound_s`], of
    /// those whose parts are told.
    pub(crate) their_seconds: (u32, u32),
    /// Whether the stamps, both maps' parts taken out, would still have made a step (judged
    /// as they were, each against its own gate); `None` when a stamp's parts are not told.
    pub(crate) maps_out_step: Option<bool>,
    lines: Option<(Base, Trends)>,
}

fn us(s: f64) -> f64 {
    (s * 1e6).round() + 0.0
}

/// The parts of a mean `total` (s), the largest named.
fn parts_text(out: &mut String, total: f64, parts: [f64; 4]) {
    let unexplained = total - parts.iter().sum::<f64>();
    _ = write!(out, "of {:+.0} µs: ", us(total));
    for (name, p) in NAMES.iter().zip(parts) {
        _ = write!(out, "{name} {:+.0}, ", us(p));
    }
    let (most, _) = NAMES
        .iter()
        .zip(parts)
        .chain([(&"unexplained", unexplained)])
        .fold(
            ("", -1.0),
            |m, (n, p)| if p.abs() > m.1 { (n, p.abs()) } else { m },
        );
    _ = write!(
        out,
        "unexplained {:+.0} µs, the most {most}",
        us(unexplained)
    );
}

impl Split {
    /// The journal's text, the same sign as the step's stamps.
    pub(crate) fn text(&self) -> String {
        let bound = us(part_bound_s());
        let mut out = format!("the {} stamps beyond the gate, by clock, ", self.beyond);
        match self.parts {
            Some(p) => parts_text(&mut out, self.total_s, p),
            None => {
                _ = write!(
                    out,
                    "not told (under {TREND_MIN} seconds of parts before them to fit their lines on)"
                )
            }
        }
        match self.newest_pair {
            Some((r, m)) => {
                _ = write!(
                    out,
                    "; our newest map pair {:+.1} µs off the line of those before it, moving our map {:+.2} µs",
                    r * 1e6,
                    m * 1e6
                )
            }
            None => out.push_str("; our newest map pair not told"),
        }
        _ = write!(
            out,
            "; in these seconds {} of our map pairs and {} of {} of their seconds moved a map past ±{bound:.0} µs",
            self.our_pairs, self.their_seconds.0, self.their_seconds.1
        );
        match self.our_age_s {
            Some(a) => _ = write!(out, "; our map on its slope {a:.2} s at most"),
            None => out.push_str("; our map's age not told"),
        }
        // Another rig's refused reads reach no header: its own journal tells them.
        _ = write!(
            out,
            ", our {}, their refused pairs not told",
            refused_text(self.our_refused)
        );
        out.push_str(match self.maps_out_step {
            Some(true) => "; both maps' parts taken out: still a step",
            Some(false) => "; both maps' parts taken out: no step",
            None => "; both maps' parts taken out: can't tell",
        });
        out
    }
}

/// The parts of the seconds set aside through a step's hold, against the lines fitted
/// before the step.
#[derive(Debug, Clone, Copy)]
pub(super) struct HoldSplit {
    base: Base,
    trends: Trends,
    open: Option<Sums>,
    sum: [f64; 4],
    later: f64,
    n: u32,
}

impl HoldSplit {
    pub(super) fn of(s: &Split) -> Option<Self> {
        let (base, trends) = s.lines?;
        Some(Self {
            base,
            trends,
            open: None,
            sum: [0.0; 4],
            later: 0.0,
            n: 0,
        })
    }

    /// [`add`] on the hold's open second.
    pub(super) fn add(
        &mut self,
        second: &mut Option<Second>,
        rate: u32,
        start: u64,
        frames: u32,
        local: f64,
        f: Option<&FrameParts>,
    ) -> Option<(Second, Option<Means>)> {
        let mut base = Some(self.base);
        add(
            &mut base,
            &mut self.open,
            second,
            rate,
            start,
            frames,
            local,
            f,
        )
    }

    /// A full second of the hold, judged `i` against the coasting line.
    pub(super) fn second(&mut self, m: Option<Means>, i: &Innovation) {
        let Some(m) = m else { return };
        let r = self.trends.residual(&m);
        self.sum.iter_mut().zip(r).for_each(|(s, r)| *s += r * 1e-9);
        self.later += -i.ahead_s;
        self.n += 1;
    }

    /// The mean parts over the hold's seconds, s: the total, then each.
    pub(crate) fn means(&self) -> Option<(f64, [f64; 4])> {
        (self.n > 0).then(|| {
            let n = f64::from(self.n);
            (self.later / n, self.sum.map(|s| s / n))
        })
    }

    pub(super) fn text(&self) -> String {
        let mut out = String::from("over the seconds set aside, by clock, ");
        match self.means() {
            Some((t, p)) => parts_text(&mut out, t, p),
            None => out.push_str("not told (no full second brought its parts)"),
        }
        out
    }
}
