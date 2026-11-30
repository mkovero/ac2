//! Min / max (M): per column, the lowest and the highest level a live curve has been drawn
//! at since the band went on, shaded faintly behind the curve in its own colour (over a
//! filled curve, stronger and edged: [`over_fill`]). Where a
//! peak hold keeps only the top, the band shows how far the curve has wandered both ways:
//! a modulation, a fan, a seat-to-seat walk with the mic.
//!
//! Display state like [`crate::spectrum::PeakHold`], kept by the UI between frames: it only
//! remembers what was shown. A transfer function's band is of its magnitude only. Wrapped
//! phase has no lowest or highest value (−179° and +179° are 2° apart), an unwrapped phase
//! is unwrapped from a reference that moves with the delay, and coherence is a confidence,
//! not a level the operator tunes against.

use ac2_proto::frame::ValidityMask;

use crate::axis::Mapping;
use crate::primitives::{Band, BandPoint, Color, Polyline, Rect, Stroke};
use crate::theme::Theme;

/// The band's shade over a filled curve, times the theme's fill alpha: the fill is the same
/// colour at that alpha, so a band shaded like it reads as more fill under the curve and as
/// a faint fill above it.
const OVER_FILL_SHADE: f32 = 2.5;
/// The width of the band's edges over a filled curve, times the trace width: a shade fades
/// into an area of its own colour, a thin line where the band ends does not.
const OVER_FILL_EDGE: f32 = 0.5;
/// The edges' opacity: under the curve's own line, which stays the strongest stroke.
const OVER_FILL_EDGE_ALPHA: f32 = 0.7;

/// The extremes of one curve, column-aligned; NaN where no column has been shown yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MinMax {
    lo: Vec<f32>,
    hi: Vec<f32>,
}

impl MinMax {
    /// Folds in a frame's `level`. A column count change (a new grid: the resolution
    /// changed, so a column no longer means the same frequency span) starts over; an
    /// invalid or non-finite column adds nothing.
    pub fn update(&mut self, level: &[f32], validity: Option<&[ValidityMask]>) {
        let n = level.len();
        if self.lo.len() != n {
            self.lo = vec![f32::NAN; n];
            self.hi = vec![f32::NAN; n];
        }
        for (i, &l) in level.iter().enumerate() {
            let ok = validity.is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE));
            if !ok || !l.is_finite() {
                continue;
            }
            let (lo, hi) = (&mut self.lo[i], &mut self.hi[i]);
            *lo = if lo.is_finite() { lo.min(l) } else { l };
            *hi = if hi.is_finite() { hi.max(l) } else { l };
        }
    }

    /// Lowest level per column.
    pub fn lo(&self) -> &[f32] {
        &self.lo
    }

    /// Highest level per column.
    pub fn hi(&self) -> &[f32] {
        &self.hi
    }

    /// The band's edges per column in dB plus `offset_db` (the curve's display offset), NaN
    /// where nothing has been shown; `None` when it was kept on another grid than the
    /// curve's `n` columns (its keeper starts over with the next frame). The edges are read
    /// in place, not copied: the scene is built again every display frame, and a narrowband
    /// curve has tens of thousands of columns. What is drawn of them ([`band`]) is new each
    /// frame, at most a point per pixel.
    pub fn edges(&self, n: usize, offset_db: f64) -> Option<Edges<'_>> {
        (self.lo.len() == n).then_some(Edges {
            lo: &self.lo,
            hi: &self.hi,
            offset_db,
        })
    }
}

/// A band's edges as drawn, read from its [`MinMax`] without a copy.
#[derive(Clone, Copy, Debug)]
pub struct Edges<'a> {
    lo: &'a [f32],
    hi: &'a [f32],
    offset_db: f64,
}

impl<'a> Edges<'a> {
    /// The columns kept.
    pub fn len(&self) -> usize {
        self.lo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lo.is_empty()
    }

    /// Column `i`'s `(lo, hi)`, dB with the offset; NaN where nothing has been shown.
    pub fn get(&self, i: usize) -> (f64, f64) {
        (
            f64::from(self.lo[i]) + self.offset_db,
            f64::from(self.hi[i]) + self.offset_db,
        )
    }

    /// The columns `r` alone.
    pub fn slice(&self, r: std::ops::Range<usize>) -> Edges<'a> {
        Edges {
            lo: &self.lo[r.clone()],
            hi: &self.hi[r],
            offset_db: self.offset_db,
        }
    }
}

/// The shaded band of `edges` at column pixels `xs`, in `color` (faded by the caller),
/// clipped to `plot`. A narrowband curve has many columns to a pixel: each pixel spans
/// the lowest low and the highest high among its columns, so a single-bin excursion stays
/// in the picture as [`crate::spectrum::max_per_pixel`] keeps a tone. `None`: nothing
/// shown yet.
pub(crate) fn band(
    xs: &[f32],
    edges: Edges<'_>,
    ym: &Mapping,
    color: Color,
    plot: Rect,
) -> Option<Band> {
    let n = xs.len().min(edges.len());
    // One point per pixel at most: a plot is a few thousand pixels wide however many
    // columns the curve has. A new vector each frame: the points move into the scene's
    // Band, which the renderer owns, so none is kept to fill again.
    let mut points: Vec<BandPoint> = Vec::with_capacity(n.min(4096));
    let mut i = 0;
    while i < n {
        let px = xs[i].floor();
        let mut acc: Option<(f32, f32)> = None;
        let mut j = i;
        while j < n && (j == i || xs[j].floor() == px) {
            let (lo, hi) = edges.get(j);
            if lo.is_finite() && hi.is_finite() {
                // Pixel y grows downwards: the low edge is the largest y, the high the least.
                let (y0, y1) = (ym.to_px(lo), ym.to_px(hi));
                acc = Some(acc.map_or((y0, y1), |(a, b)| (a.max(y0), b.min(y1))));
            }
            j += 1;
        }
        match acc {
            Some((y0, y1)) => points.push(BandPoint { x: xs[i], y0, y1 }),
            // A gap: the band breaks here, as the curve does.
            None => points.push(BandPoint {
                x: xs[i],
                y0: f32::NAN,
                y1: f32::NAN,
            }),
        }
        i = j;
    }
    let shown = points.iter().any(|p| p.y0.is_finite());
    shown.then_some(Band {
        points,
        color,
        clip: Some(plot),
    })
}

/// The band of a curve drawn as bars: flat across each band `(e0, e1)` (Hz) of `freq_edges`,
/// as the bar it surrounds.
pub(crate) fn stepped(
    freq_edges: &[(f64, f64)],
    edges: Edges<'_>,
    (xm, ym): (&Mapping, &Mapping),
    color: Color,
    plot: Rect,
) -> Option<Band> {
    let n = freq_edges.len().min(edges.len());
    let mut points = Vec::with_capacity(2 * n);
    for (i, &(f0, f1)) in freq_edges[..n].iter().enumerate() {
        let (lo, hi) = edges.get(i);
        let (y0, y1) = if lo.is_finite() && hi.is_finite() {
            (ym.to_px(lo), ym.to_px(hi))
        } else {
            (f32::NAN, f32::NAN)
        };
        let lo_hz = f0.max(xm.range.lo * 1e-3);
        points.push(BandPoint {
            x: xm.to_px(lo_hz),
            y0,
            y1,
        });
        points.push(BandPoint {
            x: xm.to_px(f1),
            y0,
            y1,
        });
    }
    let shown = points.iter().any(|p| p.y0.is_finite());
    shown.then_some(Band {
        points,
        color,
        clip: Some(plot),
    })
}

/// `band` made to read over a filled curve of `color` (the curve's colour with its fades):
/// a stronger shade, and the lines of its low and high edges (broken where the band is), to
/// be drawn under the curve's line.
pub(crate) fn over_fill(band: &mut Band, color: Color, theme: &Theme, plot: Rect) -> [Polyline; 2] {
    band.color = color.with_alpha((theme.fill_alpha * OVER_FILL_SHADE).min(1.0));
    let stroke = Stroke::solid(
        color.with_alpha(OVER_FILL_EDGE_ALPHA),
        theme.trace_width * OVER_FILL_EDGE,
    );
    let edge = |y: fn(&BandPoint) -> f32| {
        let points = band
            .points
            .iter()
            .map(|p| {
                if p.x.is_finite() && y(p).is_finite() {
                    [p.x, y(p)]
                } else {
                    [f32::NAN, f32::NAN]
                }
            })
            .collect();
        Polyline::clipped(points, stroke, plot)
    };
    [edge(|p| p.y0), edge(|p| p.y1)]
}

#[cfg(test)]
mod tests;
