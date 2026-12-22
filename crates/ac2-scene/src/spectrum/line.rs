//! The curve as it is drawn, for everything that reads a level off it: the cursor, the
//! harmonics' marks and the tracked peaks read the line where they stand, so a value beside
//! the curve is the curve's (display-truth rule 2).
//!
//! A narrowband line is thinned to the highest column per pixel and drawn straight between
//! those points; a column holding a tone of the generator's sine is drawn at the tone's own
//! frequency rather than at the column's centre, so the line's peak is at the tone, at the
//! level the daemon drew it from the reading (`ac2d` `spectrum_tones.rs`).

use super::units::{noted, offset_level_text};
use super::{SpectrumTrace, max_per_pixel};
use crate::axis::Mapping;
use crate::canvas::{self, visible_columns};
use crate::format;
use crate::grid::column_at;
use ac2_proto::frame::HarmonicReading;
use ac2_proto::model::SpectrumStyle;

/// A curve's drawn points, logical pixels (NaN: a break).
pub(crate) struct DrawnLine {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
    /// Bars: a band reads its own level across its width.
    bars: bool,
}

impl DrawnLine {
    /// The line's height at `x`, pixels: straight between the points either side, NaN
    /// off the line or across a break.
    fn y_at(&self, x: f32) -> f32 {
        let i = self.xs.partition_point(|p| *p <= x);
        match (i.checked_sub(1), self.xs.get(i)) {
            (Some(a), _) if self.xs[a] == x => self.ys[a],
            (Some(a), Some(&xb)) => {
                let (ya, yb) = (self.ys[a], self.ys[i]);
                let t = (x - self.xs[a]) / (xb - self.xs[a]);
                ya + (yb - ya) * t
            }
            _ => f32::NAN,
        }
    }
}

impl SpectrumTrace<'_> {
    /// How the curve is drawn: bars only for band levels. A narrowband bin is a tone level,
    /// and thousands of bins share a pixel at the top of a log axis: as bars a single-bin
    /// tone would become a sub-pixel sliver, so a tone trace asked for bars is a line.
    pub(crate) fn drawn_style(&self) -> SpectrumStyle {
        match self.style {
            SpectrumStyle::Bars if self.quantity.is_narrow() => SpectrumStyle::Line,
            s => s,
        }
    }

    /// The columns holding a tone of the sine this curve reads, each with the tone's
    /// frequency: the fundamental and every resolved harmonic, on a tone-level curve
    /// (a density has no place for a tone's level).
    pub(crate) fn tone_columns(&self) -> Vec<(usize, f64)> {
        if !self.quantity.is_tone() {
            return Vec::new();
        }
        let Some(h) = self.harmonics else {
            return self
                .captured_tones
                .iter()
                .filter(|t| t.level.is_some())
                .filter_map(|t| Some((column_at(self.freqs, self.edges, t.freq.0)?, t.freq.0)))
                .collect();
        };
        let HarmonicReading::Read { harmonics, .. } = &h.reading else {
            return Vec::new();
        };
        std::iter::once(1)
            .chain(harmonics.iter().filter(|k| k.resolved).map(|k| k.order))
            .filter_map(|order| {
                let hz = h.f0.0 * f64::from(order);
                Some((column_at(self.freqs, self.edges, hz)?, hz))
            })
            .collect()
    }

    /// Level `v`, read off the curve at `hz`, with what it is ([`level_noted`]). On a tone
    /// kept out of the smoothing that is the tone's own level: `−20.0 dBFS (tone,
    /// unsmoothed)`; anywhere else (`tones unsmoothed, floor 1/6 oct smoothed`) says
    /// both, as a lobe's skirt beside a tone is unsmoothed too.
    pub(crate) fn noted_at(&self, v: f64, hz: f64) -> String {
        let s = offset_level_text(v, self.offset_db, self.scale, self.quantity);
        if self.quantity.tones_out()
            && s != format::NO_VALUE
            && let Some(i) = column_at(self.freqs, self.edges, hz)
            && self.tone_columns().iter().any(|(c, _)| *c == i)
        {
            return format!("{s} (tone, unsmoothed)");
        }
        noted(s, self.quantity)
    }

    /// The x of each of `cols` as drawn, pixels: its centre, a tone's column at the tone.
    pub(crate) fn column_xs(&self, cols: std::ops::Range<usize>, xm: &Mapping) -> Vec<f32> {
        let mut xs = canvas::column_px(&self.freqs[cols.clone()], xm).to_vec();
        for (i, hz) in self.tone_columns() {
            if cols.contains(&i) {
                xs[i - cols.start] = xm.to_px(hz);
            }
        }
        xs
    }

    /// The curve as drawn on `xm` × `ym` (glide included): the thinned line, or a bar's
    /// top across each band.
    pub(crate) fn drawn_line(&self, xm: &Mapping, ym: &Mapping) -> DrawnLine {
        let n = self.freqs.len().min(self.level.len());
        let cols = visible_columns(&self.freqs[..n], xm.range.lo, xm.range.hi);
        if self.drawn_style() == SpectrumStyle::Bars {
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            for i in cols {
                let Some(&(e0, e1)) = self.edges.get(i) else {
                    continue;
                };
                let y = ym.to_px(self.drawn_value(i));
                xs.extend([xm.to_px(e0.max(xm.range.lo * 1e-3)), xm.to_px(e1)]);
                ys.extend([y, y]);
            }
            return DrawnLine { xs, ys, bars: true };
        }
        let xs = self.column_xs(cols.clone(), xm);
        let ys: Vec<f32> = cols.map(|i| ym.to_px(self.drawn_value(i))).collect();
        let (xs, ys) = max_per_pixel(&xs, &ys);
        DrawnLine {
            xs,
            ys,
            bars: false,
        }
    }

    /// The level the curve is drawn at at `hz` (display offset included), NaN where none
    /// is drawn.
    pub(crate) fn drawn_at(&self, line: &DrawnLine, hz: f64, xm: &Mapping, ym: &Mapping) -> f64 {
        let x = xm.to_px(hz);
        let y = if line.bars {
            // Each band is a flat top between its edges: the band holding x.
            line.xs
                .chunks(2)
                .zip(line.ys.chunks(2))
                .find(|(e, _)| e[0] <= x && x < e[1])
                .map_or(f32::NAN, |(_, y)| y[0])
        } else {
            line.y_at(x)
        };
        if y.is_finite() {
            ym.from_px(y)
        } else {
            f64::NAN
        }
    }
}
