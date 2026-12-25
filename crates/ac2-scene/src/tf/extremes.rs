//! Peak tracking on the transfer magnitude: the highest peaks and deepest dips of one
//! curve, marked where they are as every tracking plot marks them and listed on the peak list's plate. Dips explain a
//! comb (a delayed copy summed in) at a glance; when four or more are evenly spaced the
//! list names the spacing and the delay it implies.

use super::*;
use crate::spectrum::PeakRow;
use crate::spectrum::peaks::{self, Extreme, Peak, find_extremes};

/// The tracked curve's peaks and dips as listed and marked.
#[derive(Clone, Debug, PartialEq)]
pub struct TfExtremes {
    pub key: TraceKey,
    pub name: String,
    /// Highest first.
    pub max: Vec<PeakRow>,
    /// Deepest first.
    pub min: Vec<PeakRow>,
    pub comb: Option<Comb>,
}

/// Evenly spaced dips ([`peaks::comb_spacing`]): their spacing and the delay between the
/// two arrivals that makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Comb {
    pub spacing_hz: f64,
    pub delay_s: f64,
    /// `comb Δf 1.00 kHz · 1.00 ms · 0.34 m @ 20 °C` ([`crate::readout::comb_text`]).
    pub text: String,
}

/// The curve peak tracking, the cursor's mark and jumps follow: the selected one when
/// shown, else the first of the pane's own (not compared), else the first. One curve, so
/// the marks and the list stay one statement.
pub(super) fn tracked(traces: &[TfTrace<'_>]) -> Option<usize> {
    traces
        .iter()
        .position(|t| t.selected)
        .or_else(|| traces.iter().position(|t| !t.compared))
        .or_else(|| (!traces.is_empty()).then_some(0))
}

/// Finds, tracks and marks the extremes of the tracked curve's magnitude as drawn (`drawn`,
/// the curves the cursor and the mark read: smoothed as served, offset, coherence-blanked
/// columns left out) in the magnitude view `plot`.
#[allow(clippy::too_many_arguments)]
pub(super) fn extremes(
    c: &mut Canvas,
    traces: &[TfTrace<'_>],
    drawn: &[DisplayTrace],
    cache: &DisplayCache,
    plot: Rect,
    xm: &crate::axis::Mapping,
    ym: &crate::axis::Mapping,
    marks: bool,
    temp_c: f64,
    theme: &Theme,
) -> Option<TfExtremes> {
    let d = drawn.get(tracked(traces)?)?;
    // The displayed magnitude is NaN wherever the curve is not drawn (invalid or
    // coherence-blanked columns), so no mark lands on what is not shown; where the line
    // joins bins across empty columns, each bin's neighbours are the bins beside it.
    let (freqs, mag) = d.own_estimates(&d.magnitude_db);
    let (max, min, comb) = find(&freqs, &mag, temp_c);
    let (max, min) = cache.track_extremes(d.key, &max, &min);
    let color = d
        .color
        .with_alpha(if d.is_stale() { theme.stale_alpha } else { 1.0 });
    let at = Marking {
        freqs: &freqs,
        plot,
        xm,
        ym,
        marks,
        color,
    };
    Some(TfExtremes {
        key: d.key,
        name: d.name.clone(),
        max: rows(c, &max, Extreme::Max, &at, theme),
        min: rows(c, &min, Extreme::Min, &at, theme),
        comb,
    })
}

/// Every peak and dip of a magnitude (`freqs`, `mag` column-aligned, NaN where it is not
/// drawn), and the comb its dips make, if any: what a peak tracking plot of a response marks.
pub(crate) fn find(
    freqs: &[f64],
    mag: &[f64],
    temp_c: f64,
) -> (Vec<Peak>, Vec<Peak>, Option<Comb>) {
    let max = find_extremes(freqs, mag, Extreme::Max, true);
    let min = find_extremes(freqs, mag, Extreme::Min, true);
    let comb = peaks::comb_spacing(&min).map(|spacing_hz| Comb {
        spacing_hz,
        delay_s: 1.0 / spacing_hz,
        text: crate::readout::comb_text(spacing_hz, temp_c),
    });
    (max, min, comb)
}

/// Where a response's marks are drawn: its plot and axes, whether marks are drawn at all
/// (not at traces only) and in which colour.
pub(crate) struct Marking<'a> {
    /// The columns searched, Hz: a mark stands on its column's point of the curve, not at
    /// the frequency fitted between two.
    pub freqs: &'a [f64],
    pub plot: Rect,
    pub xm: &'a crate::axis::Mapping,
    pub ym: &'a crate::axis::Mapping,
    pub marks: bool,
    pub color: Color,
}

/// The list's rows of `found` (ranked as listed), each marked at its point on the curve.
pub(crate) fn rows(
    c: &mut Canvas,
    found: &[Peak],
    dir: Extreme,
    at: &Marking<'_>,
    theme: &Theme,
) -> Vec<PeakRow> {
    found
        .iter()
        .enumerate()
        .map(|(k, p)| {
            // At traces only the peaks are still listed, not marked.
            let mark = crate::peak_marks::mark_rect(
                at.freqs.get(p.column).map_or(f32::NAN, |f| at.xm.to_px(*f)),
                at.ym.to_px(p.level),
                crate::peak_marks::half(dir),
                at.plot,
                at.marks,
            );
            if let Some(m) = mark {
                crate::peak_marks::mark(c, m, k + 1, dir, at.color, at.plot, theme);
            }
            PeakRow {
                freq_hz: p.freq_hz,
                level: p.level,
                text: format!(
                    "{}  {}  {}",
                    k + 1,
                    format::freq_readout(p.freq_hz),
                    format::ratio_readout(p.level)
                ),
                mark,
            }
        })
        .collect()
}

/// The list as drawn: the curve's name when others are shown beside it, then `max` and
/// `min` with their rows, then the comb's line.
pub(crate) fn list_text(e: &TfExtremes, named: bool) -> String {
    let no_comb = crate::readout::comb_text(f64::NAN, 0.0);
    crate::peak_marks::list_text(
        named.then_some(e.name.as_str()),
        &e.max,
        Some(&e.min),
        // The comb's line keeps its place while no comb is read.
        Some(
            e.comb
                .as_ref()
                .map_or(no_comb.as_str(), |c| c.text.as_str()),
        ),
    )
}
