//! A trace after display math, and the math itself: offset, polarity, validity gaps,
//! coherence blanking and opacity, the phase rotation, unwrapped phase and the fitted group
//! delay. One trace in, one drawn trace out; nothing here keeps state between scenes.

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
    /// Group delay of the rotated phase over [`group_delay_span`], seconds.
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

/// Unsmoothed phase gets its group delay over 1/12 octave (±1/24): about five columns of a
/// 48-per-octave grid, 2× less noise than the neighbour difference, while a resonance a
/// twelfth of an octave wide still shows.
pub const GROUP_DELAY_SPAN_B: u32 = 12;

/// The span group delay is fitted over, as `b` of 1/b octave (centred on the column): the
/// trace's phase smoothing when that is wider than [`GROUP_DELAY_SPAN_B`], since a slope
/// finer than the smoothing would only show its averaging. Magnitude-only smoothing leaves
/// the phase as measured.
pub fn group_delay_span(smoothing: Option<Smoothing>) -> u32 {
    match smoothing {
        Some(s) if s.mode == SmoothingMode::MagnitudePhase => {
            s.fraction.b().min(GROUP_DELAY_SPAN_B)
        }
        _ => GROUP_DELAY_SPAN_B,
    }
}

/// `−dφ/df / 360` of `unwrapped` (degrees) at each column: the slope of a weighted
/// least-squares line over the columns within ±1/(2b) octave, and at least the two
/// neighbours on a grid too coarse for that. NaN with fewer than three columns to fit.
fn fitted_group_delay(freqs: &[f64], unwrapped: &[f64], coherence: &[f64], b: u32) -> Vec<f64> {
    // γ² of 1 would weigh infinitely; 1 − 10⁻⁶ already outweighs any noisy column.
    let weight = |g: f64| {
        if g.is_finite() {
            let g = g.clamp(0.0, 1.0 - 1e-6);
            g / (1.0 - g)
        } else {
            1.0
        }
    };
    let half_oct = 0.5 / f64::from(b) * (1.0 + 1e-9);
    let n = freqs.len();
    let mut out = vec![f64::NAN; n];
    for i in 0..n {
        let fi = freqs[i];
        if !unwrapped[i].is_finite() || fi.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        let near = |j: usize| j.abs_diff(i) <= 1 || (freqs[j] / fi).log2().abs() <= half_oct;
        let lo = (0..i).rev().take_while(|&j| near(j)).last().unwrap_or(i);
        let hi = (i + 1..n).take_while(|&j| near(j)).last().unwrap_or(i);
        let (mut sw, mut sx, mut sy, mut sxx, mut sxy, mut used) = (0.0, 0.0, 0.0, 0.0, 0.0, 0);
        for j in lo..=hi {
            let w = weight(coherence[j]);
            if !unwrapped[j].is_finite() || w <= 0.0 {
                continue;
            }
            let (x, y) = (freqs[j] - fi, unwrapped[j] - unwrapped[i]);
            sw += w;
            sx += w * x;
            sy += w * y;
            sxx += w * x * x;
            sxy += w * x * y;
            used += 1;
        }
        let den = sw * sxx - sx * sx;
        if used >= 3 && den > 0.0 {
            out[i] = -(sw * sxy - sx * sy) / den / 360.0;
        }
    }
    out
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

    // Measured phase (+ polarity), unwrapped over valid columns. Blanking does not cut the
    // unwrap: blanked columns still carry phase continuity.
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
    let mut unwrapped = vec![f64::NAN; n];
    let mut prev: Option<f64> = None;
    for i in 0..n {
        if !raw[i].is_finite() {
            continue;
        }
        let u = match prev {
            None => wrap_deg(raw[i]),
            Some(p) => p + wrap_deg(raw[i] - p),
        };
        unwrapped[i] = u;
        prev = Some(u);
    }
    let rot = |i: usize| -360.0 * t.freqs[i] * shift_s;

    // Group delay of the measured phase, then shifted by Δ: −dφ/df / 360 of the rotation
    // term is exactly Δ, so it is added rather than fitted. Where the line joins its
    // estimates the slope is fitted over the estimates alone, so its nearest neighbours
    // are the next bins, not the empty columns between them.
    let joined = joined_columns(t, n);
    let own: Vec<usize> = (0..n)
        .filter(|&i| joined.get(i) != Some(&Some(Joined::Thinned)))
        .collect();
    let pick = |v: &[f64]| own.iter().map(|&i| v[i]).collect::<Vec<f64>>();
    let fitted = fitted_group_delay(
        &pick(&t.freqs[..n]),
        &pick(&unwrapped),
        &pick(&coherence),
        group_delay_span(t.smoothing),
    );
    let mut group_delay_s = vec![f64::NAN; n];
    for (&i, g) in own.iter().zip(fitted) {
        group_delay_s[i] = g;
    }
    group_delay_s.iter_mut().for_each(|g| *g += shift_s);

    let phase_unwrapped_deg: Vec<f64> = (0..n)
        .map(|i| {
            if shown(i) {
                unwrapped[i] + rot(i)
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
    for (i, g) in group_delay_s.iter_mut().enumerate() {
        if !shown(i) {
            *g = f64::NAN;
        }
    }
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
        joined,
    }
}
