//! The curve as it is drawn, for everything that reads a level off it: the cursor and its
//! mark, the harmonics' marks and the tracked peaks each read one drawn point, so a value
//! beside the curve is the curve's (display-truth rule 2).
//!
//! A narrowband line is thinned to the highest column per pixel and drawn straight between
//! those points; a column holding a tone of the generator's sine is drawn at the tone's own
//! frequency rather than at the column's centre, so the line's peak is at the tone, at the
//! level the daemon drew it from the reading (`ac2d` `spectrum_tones.rs`). The slope between
//! two points is no measured level: beside a tone it falls tens of dB within a pixel, so
//! nothing is read off it. The cursor's upright therefore stands on the point it reads and
//! not where the pointer is, so the line crosses it at the value read; at the edge of a zoomed
//! axis that is a point inside it. A bar is one level from edge to edge, so there the upright
//! stays where it was put.

use super::SpectrumTrace;
use super::units::{noted, offset_level_text};
use crate::axis::Mapping;
use crate::canvas::{self, visible_columns};
use crate::format;
use crate::grid::column_at;
use ac2_proto::frame::HarmonicReading;
use ac2_proto::model::SpectrumStyle;

/// Half the width of the cursor's line, pixels: a point this near it is under it.
const CURSOR_HALF: f32 = 0.5;

/// How far above a tone's own column one beside it on the same lobe may stand and the peak
/// still be the tone, dB: half the last digit a level is read to. A flat-top window's lobe
/// ripples by 0.0044 dB over its middle bins, and noise adds to one or the other of them.
const SAME_PEAK_DB: f64 = 0.05;

/// Two columns are on one lobe while nothing between them falls this far below, dB.
const LOBE_DB: f64 = 3.0;

/// Where a curve's columns stand on a frequency axis, and which of them its line is drawn
/// through ([`super::max_per_pixel`]).
pub(crate) struct DrawnColumns<'t, 'a> {
    t: &'t SpectrumTrace<'a>,
    cols: std::ops::Range<usize>,
    /// Pixel x of each of `cols` as drawn.
    xs: Vec<f32>,
    xm: Mapping,
    /// Bars: every column is drawn, over its own width.
    bars: bool,
}

impl DrawnColumns<'_, '_> {
    /// Whether the curve is drawn as bars, each one level over its column's width.
    pub(crate) fn is_bars(&self) -> bool {
        self.bars
    }

    /// The x column `i` is drawn at, pixels; `None` off the axis.
    pub(crate) fn x(&self, i: usize) -> Option<f32> {
        self.xs.get(i.checked_sub(self.cols.start)?).copied()
    }

    /// The column the line is drawn through in pixel `px`: the highest there, the first of
    /// equals. A 0 Hz column has no x on a log axis (NaN) and comes before every pixel.
    fn vertex(&self, px: f32) -> Option<usize> {
        let a = self.xs.partition_point(|x| x.is_nan() || x.floor() < px);
        let b = self.xs.partition_point(|x| x.is_nan() || x.floor() <= px);
        self.highest((a..b).map(|k| self.cols.start + k))
    }

    /// The highest drawn of `columns` that have a level, the first of equals.
    fn highest(&self, columns: impl Iterator<Item = usize>) -> Option<usize> {
        let v = |i: usize| self.t.drawn_value(i);
        columns
            .filter(|i| v(*i).is_finite())
            .reduce(|best, i| if v(i) > v(best) { i } else { best })
    }

    /// The drawn point standing for column `i`: its own, or where several columns share its
    /// pixel the one the line is drawn through.
    pub(crate) fn point_of(&self, i: usize) -> usize {
        if self.bars {
            return i;
        }
        self.x(i).and_then(|x| self.vertex(x.floor())).unwrap_or(i)
    }

    /// The frequency column `i`'s point is drawn at: its centre, or the tone it holds.
    fn hz(&self, i: usize) -> f64 {
        let tones = self.t.tone_columns();
        let tone = tones.iter().find(|(c, _)| *c == i);
        tone.map_or(self.t.freqs[i], |(_, hz)| *hz)
    }

    /// What a cursor put at `hz` reads ([`Self::at`]), with where its upright stands: on a
    /// line at the point read, on bars as put.
    pub(crate) fn read(&self, hz: f64) -> Option<(usize, f64)> {
        let i = self.at(hz)?;
        Some((i, if self.bars { hz } else { self.hz(i) }))
    }

    /// The point of the line nearest pixel `x` that lies on the axis.
    fn nearest_inside(&self, x: f32) -> Option<usize> {
        let (lo, hi) = (self.xm.px_lo, self.xm.px_hi);
        self.cols
            .clone()
            .zip(&self.xs)
            .filter(|(_, p)| (lo..=hi).contains(*p))
            .min_by(|(_, a), (_, b)| (*a - x).abs().total_cmp(&(*b - x).abs()))
            .map(|(i, _)| self.point_of(i))
    }

    /// The column a cursor at `hz` reads: the one whose band holds it (a bar, or a point of
    /// the line however far it stands from it), and where columns are about as narrow as
    /// the cursor's line, the highest point of the curve under that line. A pointer moves in
    /// whole pixels, so a tone's column narrower than one may have no pointer position in
    /// it at all: the point seen under the cursor is then the one read. Where that point is off
    /// the axis the cursor is on, the nearest inside it. `None` in the band of
    /// a column with no place on the axis: 0 Hz on a log one, whose band a short FFT carries
    /// up to where the axis begins (23.4 Hz for 1024 points at 48 kHz).
    pub(crate) fn at(&self, hz: f64) -> Option<usize> {
        let t = self.t;
        let own = self.point_of(column_at(t.freqs, t.edges, hz)?);
        let x = self.xm.to_px(hz);
        if self.bars || !x.is_finite() {
            return Some(own);
        }
        let own = Some(own).filter(|i| self.x(*i).is_none_or(f32::is_finite));
        let on = |px: f32| self.xm.edge_px(px).is_some();
        let own = own.map(|i| match self.x(i) {
            Some(px) if !on(px) && on(x) => self.nearest_inside(x).unwrap_or(i),
            _ => i,
        });
        let under = [(x - CURSOR_HALF).floor(), (x + CURSOR_HALF).floor()]
            .into_iter()
            .filter_map(|px| self.vertex(px))
            .filter(|i| self.x(*i).is_some_and(|p| (p - x).abs() <= CURSOR_HALF));
        self.highest(own.into_iter().chain(under)).or(own)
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
    /// (a density has no place for a tone's level). A column that measured higher than
    /// the tone in it shows that and is not the tone's: nothing read there is.
    pub(crate) fn tone_columns(&self) -> Vec<(usize, f64)> {
        if !self.quantity.is_tone() {
            return Vec::new();
        }
        let Some(h) = self.harmonics else {
            return self
                .captured_tones
                .iter()
                .filter(|t| t.level.is_some() && t.louder.is_none())
                .filter_map(|t| Some((column_at(self.freqs, self.edges, t.freq.0)?, t.freq.0)))
                .collect();
        };
        let HarmonicReading::Read { harmonics, .. } = &h.reading else {
            return Vec::new();
        };
        std::iter::once(1)
            .chain(harmonics.iter().filter(|k| k.resolved).map(|k| k.order))
            .filter(|order| h.louder.iter().all(|b| b.order != *order))
            .filter_map(|order| {
                let hz = h.f0.0 * f64::from(order);
                Some((column_at(self.freqs, self.edges, hz)?, hz))
            })
            .collect()
    }

    /// Which of `tones` ([`Self::tone_columns`]) the peak in `column` is: the one there, or
    /// the one beside it on the same lobe and at the same level, which that column is
    /// higher than only by the window's ripple.
    pub(crate) fn tone_at_peak(
        &self,
        tones: &[(usize, f64)],
        column: usize,
    ) -> Option<(usize, f64)> {
        let own = tones.iter().find(|(c, _)| *c == column);
        own.or_else(|| {
            tones.iter().find(|(c, _)| {
                let tone = self.value(*c);
                (0.0..=SAME_PEAK_DB).contains(&(self.value(column) - tone))
                    && (*c.min(&column)..=*c.max(&column)).all(|i| self.value(i) > tone - LOBE_DB)
            })
        })
        .copied()
    }

    /// The level column `i` is drawn at, with what it is ([`level_noted`]). On a tone kept
    /// out of the smoothing that is the tone's own level: `−20.0 dBFS (generator's tone,
    /// unsmoothed)`; anywhere else (`generator's tones unsmoothed, rest 1/6 oct smoothed`)
    /// says both, as a lobe's skirt beside a tone is unsmoothed too.
    pub(crate) fn drawn_noted(&self, i: usize) -> String {
        self.level_noted_in(self.drawn_value(i), i)
    }

    /// Level `v` of column `i`, as [`Self::drawn_noted`] says one.
    pub(crate) fn level_noted_in(&self, v: f64, i: usize) -> String {
        let s = offset_level_text(v, self.offset_db, self.scale, self.quantity);
        if self.quantity.tones_out()
            && s != format::NO_VALUE
            && self.tone_columns().iter().any(|(c, _)| *c == i)
        {
            return format!("{s} ({})", super::units::GENERATORS_TONE);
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

    /// The curve's columns as drawn on `xm`.
    pub(crate) fn drawn_columns(&self, xm: &Mapping) -> DrawnColumns<'_, '_> {
        let n = self.freqs.len().min(self.level.len());
        let cols = visible_columns(&self.freqs[..n], xm.range.lo, xm.range.hi);
        DrawnColumns {
            t: self,
            xs: self.column_xs(cols.clone(), xm),
            cols,
            xm: *xm,
            bars: self.drawn_style() == SpectrumStyle::Bars,
        }
    }
}
