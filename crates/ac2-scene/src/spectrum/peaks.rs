//! A curve's marked peaks and dips, as shown. The daemon finds them ([`CurvePeaks`]); what is
//! found here is only what depends on the view: the arrivals of an impulse response among
//! the samples shown ([`find_extremes_linear`]) and where a cursor key jumps to
//! ([`crate::cursor_jump`]).

use ac2_proto::model::{CurvePeaks, PeakAt};

/// Places in a list of peaks, and in one of dips: as many as the daemon marks.
pub const TRACKED: usize = CurvePeaks::MARKED;

/// How far a maximum must stand above the higher of the lowest points between it and the
/// next higher point on either side (its topographic prominence), dB. The ripple of an
/// averaged noise floor is a few dB from column to column; 6 dB (twice the power) is clear
/// of that, so a mark sits on something that stands out of the curve, not on noise.
pub const PROMINENCE_DB: f64 = 6.0;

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

/// The marked peaks and dips of a level curve, each with the level the curve has at its
/// column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    max: Vec<Peak>,
    min: Vec<Peak>,
}

impl Marks {
    /// Those the daemon found on the curve of `level`.
    pub fn of(peaks: &CurvePeaks, level: &[f32]) -> Self {
        let on = |p: &[PeakAt]| on_curve(p, |i| level.get(i).map(|l| f64::from(*l)));
        Self {
            max: on(&peaks.max),
            min: on(&peaks.min),
        }
    }

    pub fn tracked(&self) -> Tracked<'_> {
        Tracked {
            max: &self.max,
            min: &self.min,
        }
    }
}

/// `at` with the level the curve reads at each one's column, leaving out those where it
/// shows none.
pub(crate) fn on_curve(at: &[PeakAt], level: impl Fn(usize) -> Option<f64>) -> Vec<Peak> {
    at.iter()
        .filter_map(|p| {
            let column = p.column as usize;
            Some(Peak {
                freq_hz: p.freq.0,
                column,
                level: level(column).filter(|l| !l.is_nan())?,
            })
        })
        .collect()
}

/// A curve's marked peaks (highest first) and dips (deepest first).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tracked<'a> {
    pub max: &'a [Peak],
    pub min: &'a [Peak],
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
    let n = xs.len().min(values.len());
    let shown = shown.start.min(n)..shown.end.min(n);
    let v: Vec<f64> = values[..n].iter().map(|x| dir.height(*x)).collect();
    // Standing out and the vertex are read on the shown columns alone: a peak only of a
    // curve off view is not one the view shows, and a vertex never lands off it.
    let (in_xs, in_v) = (&xs[shown.clone()], &v[shown.clone()]);
    let mut found: Vec<Peak> = Vec::new();
    for i in shown.clone() {
        let b = v[i];
        if !b.is_finite() {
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
        found.push(Peak {
            freq_hz: vertex(in_xs, in_v, k),
            column: i,
            level: dir.height(b),
        });
    }
    found.sort_by(|a, b| dir.height(b.level).total_cmp(&dir.height(a.level)));
    let mut kept: Vec<Peak> = Vec::new();
    for p in found {
        if !kept.iter().any(|k| (k.freq_hz - p.freq_hz).abs() < spacing) {
            kept.push(p);
        }
    }
    kept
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
fn vertex(xs: &[f64], v: &[f64], i: usize) -> f64 {
    let f = xs[i];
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
        f + p * (xs[i + 1] - f)
    } else {
        f + p * (f - xs[i - 1])
    }
}

/// How closely the gaps between dips must agree to be read as a comb, as a fraction of
/// their mean. A delayed copy summed with the direct sound cancels wherever the delay is an
/// odd number of half periods: notches exactly every `1/τ` Hz. Dip frequencies come within
/// a percent or so of the notch on a 1/48-octave grid, so a real comb agrees far better
/// than 10 %.
pub const COMB_TOLERANCE: f64 = 0.1;

#[cfg(test)]
mod tests;
