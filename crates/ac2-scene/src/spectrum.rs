//! Spectrum and RTA view: bars or lines per band / bin, peak-hold overlay, unit on the axis.
//!
//! Units (decision 4b): a narrowband spectrum shows **tone level** (a sine reads its RMS
//! level regardless of FFT length), an RTA shows **band power**; the axis says which, so
//! the two are never read against each other by mistake. A smoothed narrowband spectrum is
//! a fractional-octave power average of tone levels — a sine reads lower by however many
//! bins the kernel spreads it over — so its axis says that too.

use ac2_proto::frame::{RtaFrame, SpecBands, SpecFrame, ValidityMask};
use ac2_proto::model::{
    BandFraction, CalStatus, FreqRange, LevelScale, SmoothingFraction, SpecLevel, Weighting, Window,
};
use ac2_proto::units::{Hz, WallNs};

use crate::axis::{self, Axis};
use crate::banner::{BannerRow, Status};
use crate::canvas::{self, Canvas, Margins, anchor, gapped, label, text_width, visible_columns};
use crate::format;
use crate::primitives::{
    Band, BandPoint, Color, Dash, FillRect, HAlign, Polyline, Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::tf::LegendEntry;
use crate::theme::Theme;
use crate::time::Freshness;
use crate::trace::TraceKey;
use crate::view::ViewState;
use ac2_proto::model::SpectrumStyle;

mod draw;
pub mod harmonics;
mod legend;
mod line;
mod mark;
pub mod peaks;
mod units;
pub use draw::spectrum_scene;
pub(crate) use draw::{list_text, tracked_peaks};
pub use legend::caption_forms;
use legend::unit_forms;
pub(crate) use legend::{SpectrumLegend, legend_entry, legend_of, legend_with};
pub use mark::jump;
pub use units::{
    BinWidth, cal_caption, density_unit_help, fraction_label, level_noted, level_text, level_unit,
    level_unit_forms, narrow_unit_help, quantity_note, rta_weighting, stored_caption,
    tone_unit_help, value_unit, weighting_label, window_label,
};
pub(crate) use units::{offset_level_text, rest_note, short_note};

/// What a level value means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quantity {
    /// Level of a sinusoid in the bin (narrowband spectrum).
    Tone,
    /// Tone levels power-averaged over a fractional-octave kernel (smoothed spectrum).
    SmoothedTone(SmoothingFraction),
    /// Power spectral density (narrowband spectrum, per hertz).
    Density,
    /// Tone levels with only the floor power-averaged: the generator's sine and its read
    /// harmonics are kept out of the kernel and stand at their own level.
    SmoothedFloor(SmoothingFraction),
    /// Densities averaged over a fractional-octave kernel (smoothed spectrum).
    SmoothedDensity(SmoothingFraction),
    /// Densities averaged over the kernel except in the lobes of the generator's sine and
    /// its read harmonics.
    SmoothedDensityFloor(SmoothingFraction),
    /// Power in the band (RTA).
    Band,
    /// One narrowband level less another, dB, smoothed or not: in neither scale, per no bin
    /// and per no hertz.
    Difference(Option<SmoothingFraction>),
    /// One band level less another, dB.
    BandDifference,
}

impl Quantity {
    /// A narrowband spectrum's quantity at `level` under `smoothing`; `tones_out`: the
    /// tones of the generator's sine were kept out of it (they are only while one is read:
    /// any other tone is averaged like the rest).
    pub fn narrow(level: SpecLevel, smoothing: Option<SmoothingFraction>, tones_out: bool) -> Self {
        match (level, smoothing, tones_out) {
            (SpecLevel::Tone, None, _) => Quantity::Tone,
            (SpecLevel::Tone, Some(f), false) => Quantity::SmoothedTone(f),
            (SpecLevel::Tone, Some(f), true) => Quantity::SmoothedFloor(f),
            (SpecLevel::Density, None, _) => Quantity::Density,
            (SpecLevel::Density, Some(f), false) => Quantity::SmoothedDensity(f),
            (SpecLevel::Density, Some(f), true) => Quantity::SmoothedDensityFloor(f),
        }
    }

    /// A live spectrum frame's quantity.
    pub fn of_frame(meta: &ac2_proto::frame::SpecMeta) -> Self {
        if is_difference(meta.math.as_deref()) {
            return Quantity::Difference(meta.smoothing);
        }
        // A sine too low for its FFT is smoothed with the floor: nothing is unsmoothed.
        let kept = meta.harmonics.as_deref().is_some_and(|h| h.lobe_kept);
        Self::narrow(meta.level, meta.smoothing, kept)
    }

    /// A live RTA frame's quantity.
    pub fn of_rta(meta: &ac2_proto::frame::RtaMeta) -> Self {
        if is_difference(meta.math.as_deref()) {
            Quantity::BandDifference
        } else {
            Quantity::Band
        }
    }

    /// The smoothing a narrowband level is drawn under; RTA bands are not a smoothing.
    pub fn smoothing(self) -> Option<SmoothingFraction> {
        match self {
            Quantity::SmoothedTone(f)
            | Quantity::SmoothedFloor(f)
            | Quantity::SmoothedDensity(f)
            | Quantity::SmoothedDensityFloor(f) => Some(f),
            Quantity::Difference(f) => f,
            Quantity::Tone | Quantity::Density | Quantity::Band | Quantity::BandDifference => None,
        }
    }

    /// Smoothed with the sine's tones kept out.
    pub fn tones_out(self) -> bool {
        matches!(
            self,
            Quantity::SmoothedFloor(_) | Quantity::SmoothedDensityFloor(_)
        )
    }

    /// A smoothed narrowband quantity with the sine's tones kept out of the smoothing or
    /// not; any other as it is.
    pub(crate) fn with_tones_out(self, out: bool) -> Self {
        if self.is_difference() {
            return self;
        }
        match (self.smoothing(), self.is_density()) {
            (Some(f), false) if out => Quantity::SmoothedFloor(f),
            (Some(f), false) => Quantity::SmoothedTone(f),
            (Some(f), true) if out => Quantity::SmoothedDensityFloor(f),
            (Some(f), true) => Quantity::SmoothedDensity(f),
            (None, _) => self,
        }
    }

    /// A level of tones (smoothed or not), on which a read tone has its own level.
    pub fn is_tone(self) -> bool {
        matches!(
            self,
            Quantity::Tone | Quantity::SmoothedTone(_) | Quantity::SmoothedFloor(_)
        )
    }

    /// Whether levels of `self` and `other` can share an axis or a colour field: the same
    /// quantity at the same smoothing, levels or level differences. The sine starting or stopping moves its tones into
    /// or out of the smoothing, not the levels to another unit.
    pub fn same_axis(self, other: Self) -> bool {
        self.is_tone() == other.is_tone()
            && self.is_density() == other.is_density()
            && self.is_difference() == other.is_difference()
            && self.is_narrow() == other.is_narrow()
            && self.smoothing() == other.smoothing()
    }

    /// A narrowband spectrum (tone level, density or their difference), not RTA bands.
    pub fn is_narrow(self) -> bool {
        !matches!(self, Quantity::Band | Quantity::BandDifference)
    }

    /// One level less another, not a level.
    pub fn is_difference(self) -> bool {
        matches!(self, Quantity::Difference(_) | Quantity::BandDifference)
    }

    /// A density, smoothed or not.
    pub fn is_density(self) -> bool {
        matches!(
            self,
            Quantity::Density | Quantity::SmoothedDensity(_) | Quantity::SmoothedDensityFloor(_)
        )
    }
}

fn is_difference(math: Option<&ac2_proto::frame::MathState>) -> bool {
    math.is_some_and(|m| m.quantity == ac2_proto::frame::MathQuantity::LevelDifference)
}

/// One spectrum or RTA trace.
#[derive(Clone, Debug)]
pub struct SpectrumTrace<'a> {
    pub key: TraceKey,
    pub name: String,
    pub color: Color,
    pub freqs: &'a [f64],
    /// Band edges per column ([`GridDef::edges`](ac2_proto::GridDef::edges)), for bars.
    pub edges: &'a [(f64, f64)],
    pub level: &'a [f32],
    /// The levels the curve is drawn at while it glides to `level` ([`crate::curve_ease`]);
    /// `None`: drawn at `level`. Peak hold reads `level`, the frame itself; the cursor, the
    /// marks and the peak rows read its drawn points.
    pub drawn: Option<&'a [f32]>,
    pub validity: Option<&'a [ValidityMask]>,
    /// Peak-hold values, column-aligned (`hold/<meas>/peak`).
    pub peak: Option<&'a [f32]>,
    /// The lowest and highest level per column while the pane's min / max is on
    /// ([`crate::min_max`]).
    pub min_max: Option<crate::min_max::MinMax<'a>>,
    /// Tracked peaks and dips ([`peaks::Marks`]); `Some` on the one curve of
    /// the pane whose peaks show: the pane's own while its peak mode tracks (P), ranked
    /// and listed.
    pub tracked: Option<peaks::Tracked<'a>>,
    pub scale: LevelScale,
    pub quantity: Quantity,
    /// FFT bin spacing of a narrowband trace's grid ([`crate::grid::bin_spacing`]): its
    /// levels are per bin, and the axis names the width.
    pub bin_hz: Option<f64>,
    /// `1/3 oct · A-weighted`, `Hann window`.
    pub caption: String,
    /// The weighting in an RTA's bands ([`rta_weighting`]), which the legend names where
    /// curves of different weightings are shown; `None` for a narrowband spectrum, and for a
    /// math trace without a result.
    pub weighting: Option<&'static str>,
    pub freshness: Option<Freshness>,
    /// The parts of it a stale result went into ([`crate::stale`]): a stored response it was
    /// filtered with, or its own at capture.
    pub stale: Vec<crate::stale::Part>,
    /// The rigs whose clocks did not hold through the recording of a stored response it was
    /// filtered with, or its own, as a tag ([`crate::cross_rig::clocks_lost_tag`]).
    pub clocks_lost: Option<String>,
    /// Display offset, dB, added to the level and the peak hold: traces spread apart to
    /// compare their shapes. The legend and the cursor name every offset trace, so a
    /// spread is never read as a level difference.
    pub offset_db: f64,
    /// The selected stored trace: marked in the legend and drawn with a thicker line.
    pub selected: bool,
    /// Drawn for compare only (not of the pane's group): the legend tags it
    /// [`crate::trace::COMPARED`].
    pub compared: bool,
    /// Span of the mic curve in the levels ([`crate::unresolved::mic_marks`]); `None`:
    /// no curve applied, or not known (a stored or math trace).
    pub mic_range: Option<FreqRange>,
    /// How it is drawn: its measurement's style (a stored trace: its owner's).
    pub style: SpectrumStyle,
    /// Stacking: 0 for the pane's own group, `n` for the `n`-th curve compared. A higher
    /// layer is drawn beneath a lower one, its bars and fill lighter
    /// ([`layer_alpha`]), so the first compared shows over the second and a fill beneath
    /// still shows through.
    pub layer: u8,
    /// A live multi-resolution spectrum's bands: where its windows change, and which
    /// columns resolve less than their grid.
    pub bands: Option<&'a SpecBands>,
    /// What a live spectrum reads of the generator's sine ([`harmonics`]); `Some` only
    /// while the generator fires one.
    pub harmonics: Option<&'a ac2_proto::frame::SpecHarmonics>,
    /// A stored spectrum's tones of the generator's sine, which its columns carry at their
    /// own level (a live one's are in `harmonics`); no marks or plate are drawn of them.
    pub captured_tones: &'a [ac2_proto::model::CapturedTone],
    /// Why a live spectrum reads no sine although sines fire; it takes the harmonics'
    /// place on their plate.
    pub no_tone: Option<ac2_proto::frame::NoTone>,
    /// A live spectrum's level over the audio band, read when no sine fires that it could
    /// read; it takes the harmonics' place on their plate.
    pub noise: Option<&'a ac2_proto::frame::SpecNoise>,
}

/// Opacity multiplier of a curve's bars and fill on stacking layer `layer`
/// ([`SpectrumTrace::layer`]): each layer down a step lighter, so a fill or bar beneath
/// reads as further back, down to a floor where it still shows on every theme (dark fill
/// 0.18 → 0.08, high-contrast bars 0.7 → 0.31).
pub fn layer_alpha(layer: u8) -> f32 {
    (1.0 - 0.3 * f32::from(layer)).max(0.45)
}

/// The state tags a curve's caption ends in ([`crate::caption::Caption::tags`]): `stopped`
/// on a stopped measurement's, whose curve is the final result.
pub(crate) fn state_tags(t: Option<&SpectrumTrace<'_>>) -> Vec<String> {
    t.and_then(|t| t.freshness)
        .filter(|f| f.is_stopped())
        .map(|_| "stopped".to_owned())
        .into_iter()
        .collect()
}

/// What the spectrum plot writes for a trace drawn with a display offset:
/// `Main L S1 · offset +3.0 dB`.
pub fn offset_note(name: &str, offset_db: f64) -> String {
    format!("{name} · offset {}", format::db_readout(offset_db))
}

/// What a live RTA or spectrum trace takes besides its frame: the frame's capture time (for
/// the calibration age), the mic-curve note of its input, the display columns, its name,
/// colour and freshness.
#[derive(Clone, Debug)]
pub struct LiveMeta<'a, 'c> {
    pub captured: WallNs,
    pub curve: Option<&'c str>,
    pub freqs: &'a [f64],
    pub edges: &'a [(f64, f64)],
    pub name: String,
    pub color: Color,
    pub freshness: Freshness,
}

impl<'a> SpectrumTrace<'a> {
    /// A live RTA trace; `captured` is the frame's capture time (for the calibration age),
    /// `curve` the mic-curve note of its input.
    pub fn rta(frame: &'a RtaFrame, meta: LiveMeta<'a, '_>) -> Self {
        let LiveMeta {
            captured,
            curve,
            freqs,
            edges,
            name,
            color,
            freshness,
        } = meta;
        Self {
            key: TraceKey::Live(frame.meas),
            name,
            color,
            freqs,
            edges,
            level: &frame.level,
            drawn: None,
            validity: Some(&frame.validity),
            peak: None,
            min_max: None,
            tracked: None,
            scale: frame.meta.scale,
            quantity: Quantity::of_rta(&frame.meta),
            bin_hz: None,
            caption: format!(
                "{} · {}{}",
                fraction_label(frame.meta.fraction),
                rta_weighting(frame.meta.weighting),
                cal_caption(frame.meta.cal, curve, captured),
            ),
            weighting: Some(rta_weighting(frame.meta.weighting)),
            freshness: Some(freshness),
            stale: Vec::new(),
            clocks_lost: None,
            offset_db: 0.0,
            selected: false,
            compared: false,
            mic_range: frame.meta.mic_range,
            style: SpectrumStyle::default(),
            layer: 0,
            bands: None,
            harmonics: None,
            captured_tones: &[],
            no_tone: None,
            noise: None,
        }
    }

    /// A live narrowband spectrum; `captured` is the frame's capture time, `curve` the
    /// mic-curve note of its input. Its columns are display columns of FFT bins, each the
    /// highest tone level among its bins (the mean density, a density); a gap is NaN.
    pub fn spectrum(frame: &'a SpecFrame, meta: LiveMeta<'a, '_>) -> Self {
        let LiveMeta {
            captured,
            curve,
            freqs,
            edges,
            name,
            color,
            freshness,
        } = meta;
        Self {
            key: TraceKey::Live(frame.meas),
            name,
            color,
            freqs,
            edges,
            level: &frame.level,
            drawn: None,
            validity: None,
            peak: None,
            min_max: None,
            tracked: None,
            scale: frame.meta.scale,
            quantity: Quantity::of_frame(&frame.meta),
            bin_hz: None,
            // The axis unit says whether the level is smoothed (`level_unit`).
            caption: format!(
                "{}{}{}",
                window_label(frame.meta.window),
                frame.meta.bands.as_ref().map_or(String::new(), |b| format!(
                    " · {}",
                    format::spec_resolution(ac2_proto::model::SpecResolution::Multi {
                        grid: b.unresolved.resolution
                    })
                )),
                cal_caption(frame.meta.cal, curve, captured),
            ),
            weighting: None,
            freshness: Some(freshness),
            stale: Vec::new(),
            clocks_lost: None,
            offset_db: 0.0,
            selected: false,
            compared: false,
            mic_range: frame.meta.mic_range,
            style: SpectrumStyle::default(),
            layer: 0,
            bands: frame.meta.bands.as_deref(),
            harmonics: frame.meta.harmonics.as_deref(),
            captured_tones: &[],
            no_tone: frame.meta.no_tone,
            noise: frame.meta.noise.as_deref(),
        }
    }

    /// The bands whose filters have not filled yet since the start or the last gap: they have
    /// no level.
    fn settling(&self) -> Option<FreqRange> {
        let on = |m: &ValidityMask| m.contains(ValidityMask::SETTLING);
        let v = self.validity?;
        let (first, last) = (v.iter().position(on)?, v.iter().rposition(on)?);
        Some(FreqRange {
            lo_hz: Hz(self.edges.get(first)?.0),
            hi_hz: Hz(self.edges.get(last)?.1),
        })
    }

    fn value(&self, i: usize) -> f64 {
        let ok = self
            .validity
            .is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE));
        match self.level.get(i) {
            Some(l) if ok && l.is_finite() => f64::from(*l) + self.offset_db,
            _ => f64::NAN,
        }
    }

    /// The level the curve is drawn at in column `i`: [`Self::value`], or where its glide
    /// to it has got to.
    fn drawn_value(&self, i: usize) -> f64 {
        let Some(drawn) = self.drawn else {
            return self.value(i);
        };
        let ok = self
            .validity
            .is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE));
        match drawn.get(i) {
            Some(l) if ok && l.is_finite() => f64::from(*l) + self.offset_db,
            _ => f64::NAN,
        }
    }

    /// Peak-hold value at column `i`, with the display offset.
    fn peak_value(&self, i: usize) -> Option<f64> {
        let p = self.peak?.get(i)?;
        Some(f64::from(*p) + self.offset_db)
    }

    /// Its columns with a level.
    fn valued(&self) -> impl Iterator<Item = f64> + Clone + '_ {
        let columns = self.freqs.iter().zip(self.level);
        columns.filter(|(_, v)| v.is_finite()).map(|(f, _)| *f)
    }

    fn is_stale(&self) -> bool {
        self.freshness.is_some_and(|f| f.is_stale())
            || (!self.stale.is_empty() && crate::stale::whole(&self.stale, self.valued()))
    }
}

/// Thins a line to one point per pixel column (`xs` ascending, `ys` in pixels, NaN = gap):
/// the highest point among the columns falling in that pixel, at its own x. A narrowband
/// spectrum has far more bins than pixels; drawing every bin wastes vertices, and averaging
/// or picking any bin would let a single-bin tone fall out of the picture. A pixel whose
/// columns are all gaps stays a gap; a gap narrower than a pixel next to valid columns is
/// not visible and is dropped.
pub fn max_per_pixel(xs: &[f32], ys: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let n = xs.len().min(ys.len());
    let mut ox = Vec::with_capacity(n.min(4096));
    let mut oy = Vec::with_capacity(n.min(4096));
    let mut i = 0;
    while i < n {
        let px = xs[i].floor();
        let mut best: Option<usize> = None;
        let mut j = i;
        while j < n && (j == i || xs[j].floor() == px) {
            if ys[j].is_finite() && best.is_none_or(|b| ys[j] < ys[b]) {
                best = Some(j);
            }
            j += 1;
        }
        match best {
            Some(b) => {
                ox.push(xs[b]);
                oy.push(ys[b]);
            }
            None => {
                ox.push(xs[i]);
                oy.push(f32::NAN);
            }
        }
        i = j;
    }
    (ox, oy)
}

/// Cursor values on the spectrum.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrumCursor {
    pub freq_hz: f64,
    pub freq: String,
    /// `(trace name, "−23.5 dBFS")`.
    pub rows: Vec<(String, String)>,
}

/// One tracked curve's peaks and dips as listed and marked.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrumPeaks {
    /// The curve, with its display offset when it has one ([`offset_note`]).
    pub name: String,
    /// The peaks, highest first: the list's `max` rows, each marked with a box.
    pub rows: Vec<PeakRow>,
    /// The dips, deepest first: the list's `min` rows, each marked ▼. Empty on a
    /// spectrograph, which has no level axis to stand a dip on.
    pub dips: Vec<PeakRow>,
}

/// A tracked peak or dip: where it is, what the list says about it, and its mark.
#[derive(Clone, Debug, PartialEq)]
pub struct PeakRow {
    pub freq_hz: f64,
    /// The displayed level (with the display offset).
    pub level: f64,
    /// `1  1.00 kHz  −32.0 dBFS`.
    pub text: String,
    /// The square its mark is drawn in around the point on the curve (a box, or a
    /// triangle's bounds); `None` off the plot (zoomed past it),
    /// when only the list names it, and at *traces only*, when nothing marks it.
    pub mark: Option<Rect>,
}

impl AsRef<str> for PeakRow {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpectrumScene {
    pub scene: Scene,
    pub plot: Rect,
    pub x_axis: Axis,
    pub y_axis: Axis,
    /// Axis unit as drawn ([`level_unit_forms`]: the longest that fits).
    pub unit: String,
    /// Where the unit is drawn, and what it means ([`tone_unit_help`]) for a narrowband
    /// spectrum, for a tooltip over it.
    pub unit_rect: Rect,
    pub unit_help: Option<String>,
    /// The caption as drawn ([`caption_forms`]: the longest that leaves the unit room).
    pub caption: String,
    pub cursor: Option<SpectrumCursor>,
    /// The plate of the cursor's values.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// The cursor read against its mark ([`ViewState::cursor_mark_hz`]) on the selected
    /// curve (else the pane's own), on its own plate as on every pane.
    pub mark: Option<crate::readout::MarkReadout>,
    /// The mark's plate, when a mark is set.
    pub mark_box: Option<crate::plate::PlateBox>,
    /// Tracked peaks and dips, per tracked curve; empty unless peak tracking is on.
    pub peaks: Vec<SpectrumPeaks>,
    /// The peak list as drawn on its plate; `None` with no listed peaks, or at *traces
    /// only* (T), which hides every peak mark.
    pub peak_list: Option<String>,
    /// The peak list's plate, when the list is drawn.
    pub peaks_box: Option<crate::plate::PlateBox>,
    /// What each live curve reads of the generator's sine; empty unless it fires one.
    pub harmonics: Vec<harmonics::SpectrumHarmonics>,
    /// The harmonics plate's text as drawn; `None` without a reading, or at *traces
    /// only* (T).
    pub harmonic_list: Option<String>,
    /// The harmonics plate, when it is drawn.
    pub harmonics_box: Option<crate::plate::PlateBox>,
    /// One entry per curve, in drawing order: name, colour and tags (`stopped`,
    /// `STALE 3.2 s`, `offset +3.0 dB`), on the legend plate as on the transfer view.
    pub legend: Vec<LegendEntry>,
    /// The legend's shown rows as drawn (cut to the plate's width; the rest scroll).
    pub legend_shown: Vec<String>,
    /// Where the legend went (`None`: hidden or no curve): the UI moves, resizes and
    /// scrolls it by this.
    pub legend_box: Option<crate::legend::LegendBox>,
    /// Where each shown legend row is, for a click to select its curve.
    pub legend_hits: Vec<crate::legend::LegendHit>,
    /// Banner strip above the plot; zero height when no banner is up.
    pub strip: Rect,
    pub banners: Vec<BannerRow>,
    /// Where the marked multi-resolution spectrum's windows change (the selected curve's,
    /// else the first's that has bands); empty when the marker is off.
    pub stitches: Vec<crate::stitch::Stitch>,
    /// Its columns finer than the window behind them resolves, shaded.
    pub unresolved: Vec<crate::unresolved::RangeMark>,
}

impl SpectrumScene {
    /// The plates the operator moves: the legend, the cursor values, the mark, the peak
    /// list and the harmonics.
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.legend_box
            .as_ref()
            .map(|b| b.plate)
            .into_iter()
            .chain(self.readout_box)
            .chain(self.mark_box)
            .chain(self.peaks_box)
            .chain(self.harmonics_box)
            .collect()
    }

    /// What the fit found of each curve's sine, for the harmonics plate's hover.
    pub fn harmonics_note(&self) -> Option<String> {
        harmonics::fit_notes(&self.harmonics)
    }
}

/// The bands of the selected curve that has them, else of the first that does; `None`
/// when the valid-resolution marker is off.
/// Where the mic curve of the selected corrected curve ends, else the first corrected
/// curve's: one curve's, as for the valid-resolution marks.
pub(crate) fn mic_marks(
    traces: &[SpectrumTrace<'_>],
    view: &ViewState,
) -> Vec<crate::unresolved::RangeMark> {
    if !view.marks() {
        return Vec::new();
    }
    let with = || traces.iter().filter(|t| t.mic_range.is_some());
    with()
        .find(|t| t.selected)
        .or_else(|| with().find(|t| !t.compared))
        .and_then(|t| {
            Some(crate::unresolved::mic_marks(
                t.mic_range?,
                t.freqs.first().copied()?,
                t.freqs.last().copied()?,
            ))
        })
        .unwrap_or_default()
}

/// Where the selected RTA's bands are still filling, else the first of the pane's own that
/// has such: one curve's, as for the other marks.
pub(crate) fn settling_marks(
    traces: &[SpectrumTrace<'_>],
    view: &ViewState,
) -> Vec<crate::unresolved::RangeMark> {
    if !view.marks() {
        return Vec::new();
    }
    let with = || traces.iter().filter(|t| t.settling().is_some());
    with()
        .find(|t| t.selected)
        .or_else(|| with().find(|t| !t.compared))
        .and_then(|t| {
            Some(crate::unresolved::settling_marks(
                t.settling()?,
                t.edges.first()?.0,
                t.edges.last()?.1,
            ))
        })
        .unwrap_or_default()
}

pub(crate) fn marked_bands<'a>(
    traces: &[SpectrumTrace<'a>],
    view: &ViewState,
) -> Option<(&'a SpecBands, f64)> {
    if !view.marks() {
        return None;
    }
    let with = || traces.iter().filter(|t| t.bands.is_some());
    let t = with().find(|t| t.selected).or_else(|| with().next())?;
    Some((t.bands?, t.freqs.first().copied().unwrap_or(0.0)))
}

#[cfg(test)]
pub(crate) mod tests;
