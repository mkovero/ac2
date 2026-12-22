//! Peak tracking: the few highest peaks and deepest dips of a curve, kept steady from frame
//! to frame. Display logic on the values the curve already shows (local extremes of the
//! drawn columns), not analysis: nothing here is measured that the curve does not show.
//! A dip is a peak of the curve turned upside down, so both follow the same rules.

use ac2_proto::frame::ValidityMask;
use ac2_proto::model::Unresolved;

/// How many peaks a tracked curve marks. Five rows fit the list overlay under the cursor
/// readout on a small pane, and cover a tone with its first few harmonics or the main
/// resonances of a room — past that the list is a table nobody reads live.
pub const TRACKED: usize = 5;

/// How far a maximum must stand above the higher of the lowest points between it and the
/// next higher point on either side (its topographic prominence), dB. The ripple of an
/// averaged noise floor is a few dB from column to column; 6 dB (twice the power) is clear
/// of that, so a mark sits on something that stands out of the curve, not on noise.
pub const PROMINENCE_DB: f64 = 6.0;

/// Peaks closer than this, in octaves, are one peak: the stronger is kept. A tone's window
/// skirt or a resonance's shoulder makes side maxima right beside it, and on a ten-octave
/// axis 1/6 octave is the width of a marker box or more, so two marks never overlap.
pub const SPACING_OCT: f64 = 1.0 / 6.0;

/// A marked peak's head start when the marks are chosen again, dB. A steady source's
/// averaged levels wander a dB or two between frames; a rival must beat a marked peak by
/// more than that to take its place, so marks do not hop between two similar peaks.
pub const HOLD_DB: f64 = 3.0;

/// How much louder a mark must be than the one listed above it to move up the list, dB:
/// two peaks of about the same level keep their rows instead of swapping every frame.
pub const ORDER_DB: f64 = 1.0;

/// Which way an extreme points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Extreme {
    /// A peak: higher than the curve around it.
    #[default]
    Max,
    /// A dip: lower than the curve around it.
    Min,
}

impl Extreme {
    /// `level` as a height: how far it stands out in this direction.
    fn height(self, level: f64) -> f64 {
        match self {
            Self::Max => level,
            Self::Min => -level,
        }
    }
}

/// One peak (or dip): where it is, its column and the curve's level there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub freq_hz: f64,
    /// The column it is, of the curve searched. The frequency is fitted between columns and
    /// may round into the next one: what is said of the peak is read here.
    pub column: usize,
    /// The column's own level, what the curve and the cursor read there.
    pub level: f64,
}

/// A curve's columns, as the peak finder reads them.
#[derive(Clone, Copy, Debug)]
pub struct PeakInput<'a> {
    /// Column centre frequencies, ascending.
    pub freqs: &'a [f64],
    pub level: &'a [f32],
    pub validity: Option<&'a [ValidityMask]>,
    /// Where columns are finer than the analysis resolves (a multi-resolution spectrum).
    pub unresolved: Option<&'a Unresolved>,
    /// Narrowband bins (`true`) or fractional-octave bands (`false`).
    pub narrow: bool,
}

impl PeakInput<'_> {
    /// Column `i`'s level, or NaN where it may not hold a peak: a gap, or a column flagged
    /// invalid.
    fn value(&self, i: usize) -> f64 {
        let ok = self
            .validity
            .is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE));
        match self.level.get(i) {
            Some(l) if ok && l.is_finite() => f64::from(*l),
            _ => f64::NAN,
        }
    }

    /// Whether column `i` is as fine as the analysis resolves. Inside an unresolved range
    /// several columns share one resolution cell and the levels between the window's bins
    /// are interpolated from them, so a maximum there is still a bin's level (real), but
    /// the curve's shape around it is not: its frequency is the column's, not a vertex
    /// fitted to that shape.
    fn resolved(&self, i: usize) -> bool {
        self.unresolved.is_none_or(|u| {
            let f = self.freqs[i];
            !u.ranges.iter().any(|r| f >= r.lo_hz.0 && f <= r.hi_hz.0)
        })
    }
}

/// Every peak of the curve that stands out by [`PROMINENCE_DB`], merged to one per
/// [`SPACING_OCT`], loudest first.
pub fn find_peaks(input: &PeakInput<'_>) -> Vec<Peak> {
    find_levels(input, Extreme::Max)
}

/// Every dip of the curve that stands [`PROMINENCE_DB`] below the rises on both sides of
/// it, merged to one per [`SPACING_OCT`], deepest first: [`find_peaks`] of the curve
/// turned upside down.
pub fn find_dips(input: &PeakInput<'_>) -> Vec<Peak> {
    find_levels(input, Extreme::Min)
}

/// The extremes of a level curve pointing `dir`.
fn find_levels(input: &PeakInput<'_>, dir: Extreme) -> Vec<Peak> {
    let n = input.freqs.len().min(input.level.len());
    let v: Vec<f64> = (0..n).map(|i| input.value(i)).collect();
    let resolved: Vec<bool> = (0..n).map(|i| input.resolved(i)).collect();
    // The vertex is fitted only where the column and both neighbours are resolved: the
    // parabola stands for the window's main lobe, which interpolated columns do not trace.
    let fit =
        |i: usize| input.narrow && (i.saturating_sub(1)..=(i + 1).min(n - 1)).all(|j| resolved[j]);
    extremes(
        &input.freqs[..n],
        &v,
        0..n,
        dir,
        fit,
        Spacing::Octaves,
        PROMINENCE_DB,
    )
}

/// Every extreme of `values` (dB, column-aligned with `freqs`; NaN where no extreme may
/// be) pointing `dir` that stands out by [`PROMINENCE_DB`], merged to one per
/// [`SPACING_OCT`], the most outstanding (highest peak, deepest dip) first. `narrow`: the
/// columns are points on a curve, not bands, and the frequency is interpolated.
pub fn find_extremes(freqs: &[f64], values: &[f64], dir: Extreme, narrow: bool) -> Vec<Peak> {
    extremes(
        freqs,
        values,
        0..freqs.len().min(values.len()),
        dir,
        |_| narrow,
        Spacing::Octaves,
        PROMINENCE_DB,
    )
}

/// Every extreme among the `shown` columns of `values` (column-aligned with ascending `xs`
/// on a linear axis, an impulse response's time; NaN where no extreme may be) pointing `dir`
/// that stands out by `prominence_db` among the shown columns, merged to one per `spacing`
/// (in `xs`'s unit), the most outstanding first, its position interpolated as a narrowband
/// curve's within the shown columns. A linear axis has no octaves to space marks by and its
/// origin is no edge: the spacing is the caller's, and every column may hold one.
///
/// The column just outside each edge of `shown`, where `values` has one, is the curve going
/// on off view: a shown column at the edge is an extreme only if it beats that neighbour as
/// it beats the one inside, so a curve still rising into the edge has none there and a true
/// maximum on the edge column is found. Nothing outside `shown` is ever reported. Where the
/// curve itself ends there is no neighbour to beat.
pub fn find_extremes_linear(
    xs: &[f64],
    values: &[f64],
    shown: std::ops::Range<usize>,
    dir: Extreme,
    spacing: f64,
    prominence_db: f64,
) -> Vec<Peak> {
    let axis = Spacing::Linear(spacing);
    extremes(xs, values, shown, dir, |_| true, axis, prominence_db)
}

/// How close two extremes are to be one.
#[derive(Clone, Copy, Debug)]
enum Spacing {
    /// [`SPACING_OCT`] on a frequency axis, whose 0 Hz column holds none.
    Octaves,
    /// So far apart on a linear axis.
    Linear(f64),
}

impl Spacing {
    fn near(self, a: f64, b: f64) -> bool {
        match self {
            Self::Octaves => near(a, b),
            Self::Linear(d) => (a - b).abs() < d,
        }
    }
}

/// [`find_extremes`] among the `shown` columns, the frequency interpolated at the columns
/// where `fit` holds, read at the column elsewhere. The columns beyond `shown` are only the
/// neighbours of its edge columns ([`find_extremes_linear`]).
fn extremes(
    freqs: &[f64],
    values: &[f64],
    shown: std::ops::Range<usize>,
    dir: Extreme,
    fit: impl Fn(usize) -> bool,
    spacing: Spacing,
    prominence_db: f64,
) -> Vec<Peak> {
    let n = freqs.len().min(values.len());
    let shown = shown.start.min(n)..shown.end.min(n);
    let v: Vec<f64> = values[..n].iter().map(|x| dir.height(*x)).collect();
    // Standing out and the vertex are read on the shown columns alone: a peak only of a
    // curve off view is not one the view shows, and a vertex never lands off it.
    let (in_freqs, in_v) = (&freqs[shown.clone()], &v[shown.clone()]);
    let mut found: Vec<(usize, Peak)> = Vec::new();
    for i in shown.clone() {
        let b = v[i];
        // A narrowband spectrum's 0 Hz column is the signal's offset and its window lobe,
        // with no place on a log axis: it holds no peak, though it is still the curve its
        // neighbour stands beside (so the lobe's flank is no peak either).
        let off_axis = matches!(spacing, Spacing::Octaves) && freqs[i] <= 0.0;
        if !b.is_finite() || off_axis {
            continue;
        }
        let left = if i > 0 { v[i - 1] } else { f64::NAN };
        let right = v.get(i + 1).copied().unwrap_or(f64::NAN);
        // Strictly above the left, not below the right: a flat top counts once, at its
        // first column.
        if !(left.is_nan() || b > left) || right > b {
            continue;
        }
        let k = i - shown.start;
        if !stands_out(in_v, k, prominence_db) {
            continue;
        }
        let freq_hz = if fit(i) {
            interpolated_freq(in_freqs, in_v, k)
        } else {
            // A band's level is the power in the whole band: no point in it is the peak's
            // frequency more than another, so it reads the band's centre; an unresolved
            // column reads its own, the nearest the grid comes.
            freqs[i]
        };
        found.push((
            i,
            Peak {
                freq_hz,
                column: i,
                level: dir.height(b),
            },
        ));
    }
    found.sort_by(|a, b| dir.height(b.1.level).total_cmp(&dir.height(a.1.level)));
    let mut kept: Vec<Peak> = Vec::new();
    for (_, p) in found {
        if !kept.iter().any(|k| spacing.near(k.freq_hz, p.freq_hz)) {
            kept.push(p);
        }
    }
    kept
}

/// Within [`SPACING_OCT`] of each other.
fn near(a: f64, b: f64) -> bool {
    (a / b).log2().abs() < SPACING_OCT
}

/// How one side of a point reads ([`stands_out`]).
#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// No column before a gap, a higher point or the curve's end: it says nothing.
    Empty,
    /// It falls `prominence` below the point before anything ends it.
    Falls,
    /// It ends first.
    Short,
}

#[cfg(test)]
thread_local! {
    /// Columns read by [`stands_out`] on this thread, for the tests that bound it.
    pub(crate) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `v[i]` stands out by `prominence` dB: its height above the higher of the lowest
/// points on each side before a higher point is at least that. A gap (NaN) ends a side as
/// the curve's end does: across a gap nothing is known. A side with no column in it (the
/// peak at the curve's end or beside a gap) says nothing either way, so the other side
/// alone decides; with neither, there is no curve around the point to stand out of, and
/// its height is 0.
///
/// Only the threshold is asked, so a side is read until it falls that far and no further:
/// the lowest point beyond changes nothing. Behind an arrival the level falls within a few
/// samples, into silence (−∞) at once, so a long quiet tail is never walked once per peak.
pub(crate) fn stands_out(v: &[f64], i: usize, prominence: f64) -> bool {
    let peak = v[i];
    let floor = peak - prominence;
    let side = |it: &mut dyn Iterator<Item = usize>| {
        let mut seen = false;
        for j in it {
            #[cfg(test)]
            VISITS.with(|c| c.set(c.get() + 1));
            let x = v[j];
            if x.is_nan() || x > peak {
                break;
            }
            if x <= floor {
                return Side::Falls;
            }
            seen = true;
        }
        if seen { Side::Short } else { Side::Empty }
    };
    let l = side(&mut (0..i).rev());
    let r = side(&mut (i + 1..v.len()));
    match (l, r) {
        (Side::Empty, Side::Empty) => prominence <= 0.0,
        (Side::Empty, s) | (s, Side::Empty) => s == Side::Falls,
        (l, r) => l == Side::Falls && r == Side::Falls,
    }
}

/// The frequency of the vertex of the parabola through the dB levels of the column and its
/// two neighbours. A tone between two bins spreads into both; on a log (dB) scale the
/// window's main lobe is close to a parabola, so the vertex lands nearer the tone than the
/// bin centre does (within a fraction of a bin instead of up to half). Without both
/// neighbours the bin centre is all there is.
fn interpolated_freq(freqs: &[f64], v: &[f64], i: usize) -> f64 {
    let f = freqs[i];
    let (Some(&a), Some(&c)) = (i.checked_sub(1).and_then(|j| v.get(j)), v.get(i + 1)) else {
        return f;
    };
    let b = v[i];
    let den = a - 2.0 * b + c;
    if !(a.is_finite() && c.is_finite()) || den >= 0.0 {
        return f;
    }
    let p = (0.5 * (a - c) / den).clamp(-0.5, 0.5);
    if p >= 0.0 {
        f + p * (freqs[i + 1] - f)
    } else {
        f + p * (f - freqs[i - 1])
    }
}

/// How closely the gaps between dips must agree to be read as a comb, as a fraction of
/// their mean. A delayed copy summed with the direct sound cancels wherever the delay is an
/// odd number of half periods: notches exactly every `1/τ` Hz. Dip frequencies come within
/// a percent or so of the notch on a 1/48-octave grid, so a real comb agrees far better
/// than 10 %.
pub const COMB_TOLERANCE: f64 = 0.1;

/// How many neighbouring dips in a row must be evenly spaced to be read as a comb. Two
/// gaps agreeing within 10 % happens by chance among unrelated dips often enough; three in
/// a row seldom does.
pub const COMB_MIN_DIPS: usize = 4;

/// The spacing of the longest run of at least [`COMB_MIN_DIPS`] neighbouring `dips` (all
/// the dips found, not only the marked ones: the deepest few of a comb are seldom
/// neighbours) evenly spaced on a linear frequency axis, as a comb's notches are; `None`
/// when there is no such run — an uneven set says nothing about one delay. Of two runs as
/// long, the lower: the comb is clearest where its notches are furthest apart in octaves.
pub fn comb_spacing(dips: &[Peak]) -> Option<f64> {
    let mut f: Vec<f64> = dips.iter().map(|p| p.freq_hz).collect();
    f.sort_by(f64::total_cmp);
    let mut best: Option<(usize, f64)> = None;
    for a in 0..f.len() {
        for b in a + COMB_MIN_DIPS - 1..f.len() {
            let run = &f[a..=b];
            let mean = (run[run.len() - 1] - run[0]) / (run.len() - 1) as f64;
            let even = mean > 0.0
                && run
                    .windows(2)
                    .all(|w| (w[1] - w[0] - mean).abs() <= COMB_TOLERANCE * mean);
            if even && best.is_none_or(|(n, _)| run.len() > n) {
                best = Some((run.len(), mean));
            }
        }
    }
    best.map(|(_, spacing)| spacing)
}

/// The marked peaks of one curve, kept by the UI between frames like a peak hold: display
/// state, it only remembers what was marked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeakTracker {
    dir: Extreme,
    peaks: Vec<Peak>,
}

impl PeakTracker {
    /// A tracker of peaks ([`Extreme::Max`]) or dips ([`Extreme::Min`]).
    pub fn new(dir: Extreme) -> Self {
        Self {
            dir,
            peaks: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.peaks.clear();
    }

    /// The marks, in list order: the most outstanding first, two within [`ORDER_DB`] in
    /// the order they had.
    pub fn peaks(&self) -> &[Peak] {
        &self.peaks
    }

    /// Chooses the marks again from a frame's `found` extremes ([`find_extremes`], in the
    /// tracker's direction); choosing again from the same ones changes nothing. One within
    /// [`SPACING_OCT`] of a mark is that mark, moved: it gets [`HOLD_DB`] of head start and
    /// keeps its row unless it falls behind by more than [`ORDER_DB`].
    pub fn update(&mut self, found: &[Peak]) {
        let dir = self.dir;
        let was = |p: &Peak| self.peaks.iter().position(|q| near(q.freq_hz, p.freq_hz));
        let mut scored: Vec<(f64, Option<usize>, Peak)> = found
            .iter()
            .map(|p| {
                let w = was(p);
                (
                    dir.height(p.level) + if w.is_some() { HOLD_DB } else { 0.0 },
                    w,
                    *p,
                )
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.truncate(TRACKED);
        // Rows as they were, new marks after them loudest first; then a mark moves up past
        // one it beats by more than ORDER_DB. Each swap leaves one fewer such pair, so the
        // passes end.
        scored.sort_by(|a, b| {
            let ka = a.1.unwrap_or(usize::MAX);
            let kb = b.1.unwrap_or(usize::MAX);
            ka.cmp(&kb)
                .then(dir.height(b.2.level).total_cmp(&dir.height(a.2.level)))
        });
        let mut next: Vec<Peak> = scored.into_iter().map(|s| s.2).collect();
        loop {
            let mut swapped = false;
            for k in 1..next.len() {
                if dir.height(next[k].level) > dir.height(next[k - 1].level) + ORDER_DB {
                    next.swap(k, k - 1);
                    swapped = true;
                }
            }
            if !swapped {
                break;
            }
        }
        self.peaks = next;
    }
}

/// The marked peaks and dips of one curve ([`PeakTracker`] each way), kept between frames
/// while the curve's peak mode tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtremeTracker {
    max: PeakTracker,
    min: PeakTracker,
}

impl Default for ExtremeTracker {
    fn default() -> Self {
        Self {
            max: PeakTracker::new(Extreme::Max),
            min: PeakTracker::new(Extreme::Min),
        }
    }
}

impl ExtremeTracker {
    pub fn reset(&mut self) {
        self.max.reset();
        self.min.reset();
    }

    /// Chooses the marks again from a frame's peaks (`max`) and dips (`min`).
    pub fn update(&mut self, max: &[Peak], min: &[Peak]) {
        self.max.update(max);
        self.min.update(min);
    }

    /// The marks, each group in list order.
    pub fn tracked(&self) -> Tracked<'_> {
        Tracked {
            max: self.max.peaks(),
            min: self.min.peaks(),
        }
    }
}

/// A curve's marked peaks (highest first) and dips (deepest first).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tracked<'a> {
    pub max: &'a [Peak],
    pub min: &'a [Peak],
}

#[cfg(test)]
mod tests;
