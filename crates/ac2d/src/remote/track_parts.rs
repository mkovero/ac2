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
//! plus `n/rate`, the remote sample's own place on its audio index: the placed capture, over
//! the rate, is the four and that. Each part runs on a line (a rate offset); the servo's line
//! is their sum, so a stamp's innovation is the sum of each part's distance from its own
//! line, fitted over the seconds before the stamps in question. What the parts leave is the servo's own error and anything outside the four
//! (the placement's arithmetic, a bunched second).

use std::fmt::Write as _;

use ac2_core::clock_map::StampLine;
use ac2_proto::frame::AudioHeader;
use ac2_resampler::servo::Innovation;

use super::journal::{Side, StepStamps, is_step, most_on_a_side};
use super::step_watch::LINE_STAMPS;
use super::{STEP_OF, STEP_STAMPS, Second};
use crate::capture_clock::{AGE_BOUND_S, PairTally, part_bound_s, refused_text};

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
pub(crate) const TREND: usize = 16;
pub(crate) const TREND_MIN: usize = 4;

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
    our_map: (i128, f64),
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
            our_map: Self::line_offset(&f.line, f.reference.1),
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
        let our_map = (whole - self.our_map.0) as f64 + (frac - self.our_map.1);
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

/// A remote frame as [`Second::add`] takes it: its index, length and placed capture.
#[derive(Debug, Clone, Copy)]
struct Placed {
    start: u64,
    frames: u32,
    local: f64,
}

/// Adds a frame to `second` as [`Second::add`] does, its parts `f` to `open` beside it;
/// the second it closed, with its parts' means when every frame brought them.
fn add(
    base: &mut Option<Base>,
    open: &mut Option<Sums>,
    second: &mut Option<Second>,
    rate: u32,
    p: Placed,
    f: Option<&FrameParts>,
) -> Option<(Second, Option<Means>)> {
    let before = second.map(|s| (s.j, s.n));
    let closed = Second::add(second, rate, p.start, p.frames, p.local);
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
    /// The seconds fitted on, and how many seconds before the newest fed the newest of them
    /// lies at most: where the lines end.
    n: usize,
    ends: usize,
    mx: f64,
    my: [f64; 4],
    slope: [f64; 4],
}

impl Trends {
    fn of<'a>(seconds: impl Iterator<Item = &'a Means> + Clone, ends: usize) -> Option<Self> {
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
            n,
            ends,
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

/// A second fed to the servo: its parts when every frame brought them, and whether its
/// stamp was beyond the gate.
#[derive(Debug, Clone, Copy, Default)]
struct Fed {
    m: Option<Means>,
    beyond: bool,
}

/// The seconds fed to the servo, newest last: fixed storage, nothing allocated per second.
#[derive(Debug, Default)]
pub(super) struct Parts {
    base: Option<Base>,
    open: Option<Sums>,
    ring: [Fed; RING],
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
        let p = Placed {
            start,
            frames,
            local,
        };
        add(&mut self.base, &mut self.open, second, rate, p, f)
    }

    /// A second's stamp fed to the servo, with its parts; `beyond`: the stamp was beyond
    /// the gate.
    pub(super) fn fed(&mut self, m: Option<Means>, beyond: bool) {
        self.ring[self.head] = Fed { m, beyond };
        self.head = (self.head + 1) % RING;
        self.len = (self.len + 1).min(RING);
    }

    /// The servo started over: the seconds before belong to another stretch of the clocks.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The `k`-th second fed back from the newest; `None` past those held.
    fn back(&self, k: usize) -> Option<&Fed> {
        (k < self.len).then(|| &self.ring[(self.head + RING - 1 - k) % RING])
    }

    fn means(&self, k: usize) -> Option<&Means> {
        self.back(k).and_then(|f| f.m.as_ref())
    }

    /// The first second back from the newest that the run of stamps beyond the gate ending
    /// in the step's does not reach: a stamp beyond within [`STEP_OF`] − 1 seconds before
    /// the run's oldest could have counted towards the step under the rule, so it belongs
    /// to the run (the step's own stamps taken as starting at their oldest). A line fitted
    /// over the run's start would take part of what moved for the clocks' trend. The rule's
    /// line reaches no further back than [`LINE_STAMPS`] stamps, so neither does the run:
    /// outliers every few seconds would otherwise chain it back over every second held.
    pub(super) fn before_run(&self) -> usize {
        let n = STEP_OF as usize;
        let reach = LINE_STAMPS as usize;
        let mut from = n;
        let mut k = n;
        while k + 1 < from + n && k < reach && self.back(k).is_some() {
            if self.back(k).is_some_and(|f| f.beyond) {
                from = k + 1;
            }
            k += 1;
        }
        from
    }

    /// The step's stamps split: the last [`STEP_OF`] seconds fed are its stamps (fewer kept
    /// are the newest), each part's line fitted over up to [`TREND`] seconds before them and
    /// before the run of stamps beyond the gate they end, leaving out any other second
    /// whose stamp was beyond (the servo left it out too).
    pub(super) fn split(&self, stamps: &StepStamps) -> Split {
        let n = STEP_OF as usize;
        let second = |j: usize| self.means(n - 1 - j);
        let from = self.before_run();
        let fitted = (from..from + TREND)
            .filter_map(|k| self.back(k))
            .filter(|f| !f.beyond)
            .filter_map(|f| f.m.as_ref());
        let trends = Trends::of(fitted.clone(), from);
        let bound = part_bound_s() * 1e9;
        let mut split = Split {
            beyond: 0,
            total_s: 0.0,
            parts: Err(match trends {
                Some(_) => "a stamp's second without its parts",
                None if fitted.clone().count() < TREND_MIN => {
                    "under 4 seconds of parts before the run of stamps beyond the gate to fit their lines on"
                }
                None => "the seconds before the run all at one time, no line through them",
            }),
            newest_pair: second(n - 1).and_then(|m| m.pairs.newest),
            our_pairs: None,
            our_refused: None,
            pairs_over_s: 0,
            our_age_s: (0..n)
                .filter_map(second)
                .chain(fitted)
                .fold(None, |a, m| older(a, m.age_s)),
            their_seconds: (0, 0),
            maps_out: MapsOut::NotTold,
            lines: self.base.zip(trends),
        };
        // The pairs over the step's seconds: from the record of the second before them, else
        // of the oldest of them told; none told before a pair was kept (no age), when the
        // counts stand for no map.
        let first = (1..=n).rev().find_map(|k| self.means(k).map(|m| (k, m)));
        let last = self.means(0).filter(|m| m.pairs.age_s.is_some());
        if let (Some(b), Some((k, a))) = (last, first) {
            split.our_pairs = Some(b.pairs.beyond.saturating_sub(a.pairs.beyond));
            split.our_refused = (b.pairs.refused)
                .zip(a.pairs.refused)
                .map(|(b, a)| b.saturating_sub(a));
            split.pairs_over_s = k as u32;
        }
        let mut sum = [0.0; 4];
        let mut parts_whole = trends.is_some();
        // The step rule's window again, each stamp against the same line put back, with both
        // maps' parts taken out.
        let mut out_sides = Some([Side::Inside; STEP_OF as usize]);
        for (j, k) in stamps.kept.iter().enumerate() {
            let res = trends.zip(second(j)).map(|(t, m)| t.residual(m));
            if k.is_some()
                && let Some(r) = res
            {
                split.their_seconds.1 += 1;
                split.their_seconds.0 += u32::from(r[THEIR_MAP].abs() > bound);
            }
            // Only a stamp beyond the gate as it came counts, as under the rule.
            let counted = k.filter(|k| k.beyond).and(stamps.against[j]);
            out_sides = match (out_sides, counted, res) {
                (Some(mut w), Some(i), Some(r)) => {
                    let later = -i.ahead_s * 1e9 - r[THEIR_MAP] - r[OUR_MAP];
                    w[j] = Side::of(later, i.gate_s * 1e9);
                    Some(w)
                }
                // No stamp in the slot, one not beyond the gate as it came, or one the line
                // does not predict: inside, as the rule counts it.
                (Some(w), None, _) => Some(w),
                _ => None,
            };
            if !k.is_some_and(|k| k.beyond) {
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
            if let (true, Some(t)) = (parts_whole, trends) {
                split.parts = Ok((sum.map(|s| s / n * 1e-9), t.n));
            }
        } else if trends.is_some() {
            split.parts = Err("no stamp beyond the gate against the line put back");
        }
        let map_part = split.their_seconds.0 > 0
            || split.our_pairs.is_some_and(|p| p > 0)
            || split.parts.is_ok_and(|(p, _)| {
                [p[THEIR_MAP], p[OUR_MAP]]
                    .iter()
                    .any(|m| m.abs() > part_bound_s())
            });
        split.maps_out = match out_sides {
            None => MapsOut::NotTold,
            Some(_) if split.our_age_s.is_some_and(|a| a > AGE_BOUND_S) => MapsOut::OurMapOnSlope,
            Some(w) if is_step(&w) => MapsOut::Step,
            Some(w) if most_on_a_side(&w) >= STEP_STAMPS => {
                MapsOut::StillBeyond(most_on_a_side(&w))
            }
            Some(_) if map_part => MapsOut::NoStep,
            Some(_) => MapsOut::NoMapPart,
        };
        split
    }
}

/// What the step's stamps say with both maps' parts taken out, each judged against its own
/// gate by the step rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapsOut {
    /// Still a step: the capture stamps, or the servo.
    Step,
    /// No step, and a map's part was itself past [`part_bound_s`]: the maps made it.
    NoStep,
    /// A stamp's parts not told.
    NotTold,
    /// Our map went on its slope past [`AGE_BOUND_S`] in the seconds told: its part is the
    /// slope's guess, which the stamps cannot be judged against.
    OurMapOnSlope,
    /// Not a step at the newest stamp, but this many of the window still beyond on one side:
    /// the rule would most likely trip on the next, so the maps did not make it either way.
    StillBeyond(u32),
    /// No step, but neither map's part past [`part_bound_s`]: within the noise the parts
    /// are told to, the maps' taking out may have moved the stamps only by that noise.
    NoMapPart,
}

/// A step's stamps split into the four parts, as the journal gives them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Split {
    /// The stamps beyond the gate the means are over.
    pub(crate) beyond: u32,
    /// Their mean against the servo's line from before them, as how much later the capture
    /// lies, s.
    pub(crate) total_s: f64,
    /// Each part's mean, in [`NAMES`]' order, the same sign, s, and the seconds their lines
    /// were fitted on; else why not told.
    pub(crate) parts: Result<([f64; 4], usize), &'static str>,
    /// This rig's newest map pair when the step was told: off the line of the pairs before
    /// it, and how far it moved the map, s, each as the pair moved this rig's map.
    pub(crate) newest_pair: Option<(f64, f64)>,
    /// This rig's map pairs that moved its map beyond [`part_bound_s`] over the last
    /// `pairs_over_s` seconds; `None`: no record of them.
    pub(crate) our_pairs: Option<u64>,
    /// This rig's map reads refused over the same seconds; `None` where its stamp clock
    /// refuses none, or no record.
    pub(crate) our_refused: Option<u64>,
    pub(crate) pairs_over_s: u32,
    /// The longest this rig's map had gone on its slope as the frames of the step's seconds
    /// and of those its lines were fitted on were placed, s.
    pub(crate) our_age_s: Option<f64>,
    /// The step's seconds whose part of the remote rig's map was beyond [`part_bound_s`], of
    /// those whose parts are told.
    pub(crate) their_seconds: (u32, u32),
    pub(crate) maps_out: MapsOut,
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
    /// The journal's text. Every signed figure is as the step's stamps are: how much later
    /// it places the remote capture here, so this rig's map and stamps enter negated.
    pub(crate) fn text(&self) -> String {
        let bound = us(part_bound_s());
        let mut out = format!(
            "the {} stamps beyond the gate, by clock, each figure signed as the stamps (+: the capture placed later here), ",
            self.beyond
        );
        match self.parts {
            Ok((p, n)) => {
                _ = write!(out, "against lines fitted on {n} s before the run, ");
                parts_text(&mut out, self.total_s, p);
            }
            Err(why) => _ = write!(out, "not told ({why})"),
        }
        match self.newest_pair {
            Some((r, m)) => {
                _ = write!(
                    out,
                    "; our newest map pair {:+.1} µs off the line of those before it, moving the capture {:+.2} µs",
                    -r * 1e6,
                    -m * 1e6
                )
            }
            None => out.push_str("; our newest map pair not told"),
        }
        match self.our_pairs {
            Some(p) => {
                _ = write!(
                    out,
                    "; in the last {} s {p} of our map pairs moved our map past ±{bound:.0} µs, our {}",
                    self.pairs_over_s,
                    refused_text(self.our_refused)
                )
            }
            None => out.push_str("; our map pairs not told"),
        }
        // Another rig's refused reads reach no header: its own journal tells them.
        _ = write!(
            out,
            "; {} of {} of the step's seconds moved their map past ±{bound:.0} µs, their refused pairs not told",
            self.their_seconds.0, self.their_seconds.1
        );
        match self.our_age_s {
            Some(a) => {
                _ = write!(
                    out,
                    "; our map on its slope {a:.2} s at most (bound {AGE_BOUND_S:.0} s) in these seconds and those fitted on"
                )
            }
            None => out.push_str("; our map's age not told"),
        }
        out.push_str("; both maps' parts taken out: ");
        match self.maps_out {
            MapsOut::Step => out.push_str("still a step"),
            MapsOut::NoStep => out.push_str("no step"),
            MapsOut::NotTold => out.push_str("can't tell (a stamp's parts not told)"),
            MapsOut::OurMapOnSlope => out.push_str("our map on its slope: can't tell"),
            MapsOut::StillBeyond(c) => {
                _ = write!(
                    out,
                    "no step at this stamp, {c} of {STEP_OF} still beyond: can't tell"
                )
            }
            MapsOut::NoMapPart => {
                _ = write!(
                    out,
                    "can't tell (no step, but neither map's part past ±{bound:.0} µs)"
                )
            }
        }
        out
    }
}

/// A hold's mean stamp and parts, s: the total, then each.
pub(crate) type HoldMeans = (f64, [f64; 4]);

/// The parts of the hold's first seconds, against the lines fitted before the step. Past
/// its end a line's error grows with the distance squared over its span, so the seconds
/// told reach no further past the lines' end, the run of stamps beyond the gate included,
/// than the seconds the lines were fitted on.
#[derive(Debug, Clone, Copy)]
pub(super) struct HoldSplit {
    base: Base,
    trends: Trends,
    open: Option<Sums>,
    sum: [f64; 4],
    later: f64,
    n: u32,
    /// The hold's seconds seen, and the most told.
    seen: u32,
    reach: u32,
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
            seen: 0,
            reach: trends.n.saturating_sub(trends.ends) as u32,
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
        let p = Placed {
            start,
            frames,
            local,
        };
        add(&mut base, &mut self.open, second, rate, p, f)
    }

    /// A full second of the hold, judged `i` against the coasting line.
    pub(super) fn second(&mut self, m: Option<Means>, i: &Innovation) {
        self.seen += 1;
        let Some(m) = m.filter(|_| self.seen <= self.reach) else {
            return;
        };
        let r = self.trends.residual(&m);
        self.sum.iter_mut().zip(r).for_each(|(s, r)| *s += r * 1e-9);
        self.later += -i.ahead_s;
        self.n += 1;
    }

    /// The mean parts over the hold's seconds told.
    pub(crate) fn means(&self) -> Option<HoldMeans> {
        (self.n > 0).then(|| {
            let n = f64::from(self.n);
            (self.later / n, self.sum.map(|s| s / n))
        })
    }

    pub(super) fn text(&self) -> String {
        let n = self.trends.n;
        if self.reach == 0 {
            return format!(
                "over the seconds set aside, by clock, not told (lines too short: fitted on {n} s, they reach no further than the step)"
            );
        }
        let mut out = format!(
            "over the first {} s set aside (no further past the lines' end than the {n} s they were fitted on), by clock, ",
            self.reach
        );
        match self.means() {
            Some((t, p)) => parts_text(&mut out, t, p),
            None => out.push_str("not told (no full second of those brought its parts)"),
        }
        out
    }
}

#[cfg(test)]
#[path = "track_parts_tests.rs"]
mod tests;
