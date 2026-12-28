//! A trace after display math, and the math itself: offset, polarity, validity gaps,
//! coherence blanking and opacity, the phase rotation (the group delay's shift with it) and
//! unwrapped phase. One trace in, one drawn trace out; nothing here keeps state between scenes.

use super::*;

/// A trace after display math; column-aligned with `freqs`. NaN = not drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayTrace {
    pub key: TraceKey,
    pub name: String,
    pub color: Color,
    pub relation: PhaseRelation,
    /// `Δ_k` applied to phase, seconds.
    pub shift_s: f64,
    pub offset_db: f64,
    pub inverted: bool,
    pub freqs: Vec<f64>,
    /// The peak hold as drawn (offset applied, NaN where no column has been shown yet);
    /// `None` unless the curve holds ([`TfTrace::hold`]).
    pub hold_db: Option<Vec<f64>>,
    /// Magnitude + offset, dB.
    pub magnitude_db: Vec<f64>,
    /// Rotated phase, wrapped to (−180, 180].
    pub phase_wrapped_deg: Vec<f64>,
    /// Rotated phase, unwrapped along frequency.
    pub phase_unwrapped_deg: Vec<f64>,
    /// Group delay of the rotated phase, seconds; all NaN until the frame brings it.
    pub group_delay_s: Vec<f64>,
    /// γ² (not blanked by the coherence threshold).
    pub coherence: Vec<f64>,
    /// Per-column opacity from coherence.
    pub alpha: Vec<f32>,
    pub freshness: Option<Freshness>,
    pub smoothing: Option<Smoothing>,
    /// See [`TfTrace::note`].
    pub note: Option<String>,
    /// An EQ set's filter curve: drawn dashed, so it does not read as a measured curve.
    pub dashed: bool,
    /// Per column, where the curve joins its estimates over thinned columns
    /// ([`crate::unresolved::Source::Joined`]): `None` outside those ranges. Empty when the
    /// curve has none.
    pub joined: Vec<Option<Joined>>,
    /// See [`TfTrace::stale`].
    pub stale: Vec<crate::stale::Part>,
}

/// A column inside a range where a curve joins its estimates
/// ([`crate::unresolved::Source::Joined`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    /// A column with a bin of its own: drawn as a point as well, so the straight line to
    /// the next one is not read as detail between them.
    Estimate,
    /// A column with no bin of its own and no other reason to be empty: the line runs past
    /// it. A column also invalid for another reason (out of band, no reference) still
    /// breaks the line.
    Thinned,
}

impl DisplayTrace {
    pub fn is_stale(&self) -> bool {
        self.freshness.is_some_and(|f| f.is_stale())
    }

    /// The frequencies of the columns drawn: those with a level.
    pub fn valued(&self) -> impl Iterator<Item = f64> + Clone + '_ {
        let columns = self.freqs.iter().zip(&self.magnitude_db);
        columns.filter(|(_, v)| v.is_finite()).map(|(f, _)| *f)
    }

    /// The opacity of columns `cols`: that of coherence when `by_coherence`, and at most
    /// `stale_alpha` where the column is stale. Not the product of both: a stale column of
    /// low coherence would vanish. `None`: every column is opaque.
    pub fn opacity(
        &self,
        cols: std::ops::Range<usize>,
        by_coherence: bool,
        stale_alpha: f32,
    ) -> Option<Vec<f32>> {
        (by_coherence || !self.stale.is_empty()).then(|| {
            cols.map(|i| {
                let a = if by_coherence { self.alpha[i] } else { 1.0 };
                let old = crate::stale::at(&self.stale, self.freqs[i]).is_some();
                if old { a.min(stale_alpha) } else { a }
            })
            .collect()
        })
    }

    /// Whether column `i` is one the line passes over ([`Joined::Thinned`]).
    pub fn thinned(&self, i: usize) -> bool {
        self.joined.get(i) == Some(&Some(Joined::Thinned))
    }

    /// The column nearest `hz` (as [`crate::grid::nearest_column`]) among those the line
    /// does not pass over: inside a joined range the nearest estimate, so a readout never
    /// reads a column that has no value while the line runs through it.
    pub fn nearest_estimate(&self, hz: f64) -> Option<usize> {
        if hz.is_nan() || hz <= 0.0 {
            return None;
        }
        self.freqs
            .iter()
            .enumerate()
            .filter(|(i, f)| **f > 0.0 && !self.thinned(*i))
            .min_by(|(_, a), (_, b)| {
                (a.ln() - hz.ln())
                    .abs()
                    .total_cmp(&(b.ln() - hz.ln()).abs())
            })
            .map(|(i, _)| i)
    }

    /// Where column `col` sits in [`Self::own_estimates`]: the columns before it that the
    /// line does not pass over.
    pub fn own_index(&self, col: usize) -> usize {
        (0..col).filter(|i| !self.thinned(*i)).count()
    }

    /// `values` (column-aligned) without the columns the line passes over, with their
    /// frequencies: (freqs, values). A search over neighbouring columns then sees the
    /// nearest estimates as neighbours, as the drawn line does.
    pub fn own_estimates(&self, values: &[f64]) -> (Vec<f64>, Vec<f64>) {
        self.freqs
            .iter()
            .zip(values)
            .enumerate()
            .filter(|(i, _)| !self.thinned(*i))
            .map(|(_, (f, v))| (*f, *v))
            .unzip()
    }
}

/// Where a live curve joins its estimates ([`DisplayTrace::joined`]): the columns of its
/// joined ranges. Only [`ValidityMask::THINNED`] alone is passed over; any other bit is a
/// reason the curve has no value there, which the line must keep showing.
fn joined_columns(t: &TfTrace<'_>, n: usize) -> Vec<Option<Joined>> {
    let (Some(crate::unresolved::Source::Joined(ranges)), Some(validity)) =
        (t.unresolved, t.validity)
    else {
        return Vec::new();
    };
    if ranges.is_empty() {
        return Vec::new();
    }
    (0..n)
        .map(|i| {
            let f = t.freqs[i];
            let inside = ranges.iter().any(|r| f >= r.lo_hz.0 && f <= r.hi_hz.0);
            let v = validity.get(i).copied().unwrap_or(ValidityMask::NONE);
            if !inside {
                None
            } else if v == ValidityMask::THINNED {
                Some(Joined::Thinned)
            } else if v.0 & ValidityMask::THINNED.0 == 0 {
                Some(Joined::Estimate)
            } else {
                None
            }
        })
        .collect()
}

fn get(v: Option<&[f32]>, i: usize) -> f64 {
    v.and_then(|v| v.get(i)).map_or(f64::NAN, |x| f64::from(*x))
}

/// Applies the display math of the module docs to one trace.
pub fn display_trace(
    t: &TfTrace<'_>,
    reference: Option<&PhaseReference>,
    style: &CoherenceStyle,
) -> DisplayTrace {
    let n = t.freqs.len().min(t.mag_db.len());
    let (shift_s, relation) = phase_shift(t, reference);
    let inverted = t.polarity == Polarity::Inverted;
    let flip = if inverted { 180.0 } else { 0.0 };
    let valid: Vec<bool> = (0..n)
        .map(|i| {
            t.validity
                .is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE))
                && t.freqs[i].is_finite()
                && t.mag_db[i].is_finite()
        })
        .collect();

    let coherence: Vec<f64> = (0..n)
        .map(|i| {
            if valid[i] {
                get(t.coherence, i)
            } else {
                f64::NAN
            }
        })
        .collect();
    let blanked: Vec<bool> = (0..n)
        .map(|i| {
            t.blank_below
                .is_some_and(|th| coherence[i].is_finite() && coherence[i] < f64::from(th))
        })
        .collect();
    let shown = |i: usize| valid[i] && !blanked[i];

    let magnitude_db = (0..n)
        .map(|i| {
            if shown(i) {
                f64::from(t.mag_db[i]) + t.offset_db
            } else {
                f64::NAN
            }
        })
        .collect();

    // Measured phase (+ polarity).
    let raw: Vec<f64> = (0..n)
        .map(|i| {
            let p = get(t.phase_deg, i);
            if valid[i] && p.is_finite() {
                p + flip
            } else {
                f64::NAN
            }
        })
        .collect();
    // The turns are the measured phase's own. The polarity flip and the delays' rotation are
    // straight lines on top of it, so the unwrapped curve is lifted as a whole to start
    // within one turn.
    let turned = |i: usize| {
        let k = t.phase_turns.and_then(|k| k.get(i));
        k.map_or(f64::NAN, |k| raw[i] + 360.0 * f64::from(*k))
    };
    let lift = (0..n)
        .find(|i| raw[*i].is_finite())
        .map_or(0.0, |i| wrap_deg(raw[i]) - turned(i));
    let rot = |i: usize| -360.0 * t.freqs[i] * shift_s;

    // −dφ/df / 360 of the rotation term is exactly Δ, so it is added to the group delay the
    // columns came with.
    let group_delay_s = (0..n)
        .map(|i| {
            if shown(i) {
                get(t.group_delay_s, i) + shift_s
            } else {
                f64::NAN
            }
        })
        .collect();

    let phase_unwrapped_deg: Vec<f64> = (0..n)
        .map(|i| {
            if shown(i) {
                turned(i) + lift + rot(i)
            } else {
                f64::NAN
            }
        })
        .collect();
    let phase_wrapped_deg = (0..n)
        .map(|i| {
            if shown(i) && raw[i].is_finite() {
                wrap_deg(raw[i] + rot(i))
            } else {
                f64::NAN
            }
        })
        .collect();
    let alpha = coherence
        .iter()
        .map(|&g| coherence_alpha(g, t.blank_below, style))
        .collect();

    DisplayTrace {
        key: t.key,
        name: t.name.clone(),
        color: t.color,
        relation,
        shift_s,
        offset_db: t.offset_db,
        inverted,
        freqs: t.freqs[..n].to_vec(),
        magnitude_db,
        // A hold kept on another grid (the measurement's resolution changed under it) is
        // not this curve's: it is dropped by its keeper with the next frame.
        hold_db: t.hold.filter(|h| h.len() == n).map(|h| {
            h.iter()
                .map(|v| f64::from(*v) + t.offset_db)
                .collect::<Vec<f64>>()
        }),
        phase_wrapped_deg,
        phase_unwrapped_deg,
        group_delay_s,
        coherence,
        alpha,
        freshness: t.freshness,
        smoothing: t.smoothing,
        note: t.note.clone(),
        dashed: t
            .stored
            .is_some_and(|d| matches!(d.meta.source, TraceSource::Eq { .. })),
        joined: joined_columns(t, n),
        stale: t.stale.clone(),
    }
}
