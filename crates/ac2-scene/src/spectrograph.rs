//! Spectrograph: the level of a spectrum / RTA measurement over frequency and time, as a
//! colour field under the spectrum, frequency on the spectrum's own axis (it follows zoom
//! and pan) and the newest frame at the top.
//!
//! The history is display state kept by the UI between frames, like [`PeakHold`]: the
//! frames' columns resampled once, when they arrive, onto an even log-frequency grid of
//! [`ROWS_PER_OCTAVE`], and placed by the audio time they end at (the stream's sample
//! clock, `audio_sample ÷ rate`) on a time grid of
//! [`SLOTS_PER_S`] slots a second over the history length ([`slots`]): the slot is as
//! long at every length, so a spectrum that updates about 30 times a second keeps a row
//! per update over two minutes as over ten seconds. A frame stands for the time since the previous one, so a
//! long FFT that updates a few times a second fills its slots, and so does a run of frames
//! the link left out because they drew the same. Time without frames (the stream went
//! STALE, the measurement stopped) is a gap, never the last spectrum smeared across it.
//! The sample clock spaces the frames as the audio did; a capture time on the wall clock
//! would add the daemon's hand-off jitter to their spacing.
//!
//! The picture scrolls on the display's clock, not frame by frame
//! ([`crate::scroll_clock`]): [`SpectrographHistory::lead_slots`] is how far past
//! their places the slots are drawn at a moment between frames.
//!
//! The renderer keeps the history's columns on the GPU and uploads only the slots a new
//! frame wrote ([`crate::primitives::Heatmap`]); zoom, pan and the level range change the
//! drawing, not the texture.
//!
//! [`PeakHold`]: crate::spectrum::PeakHold

use std::sync::Arc;

use ac2_proto::GridId;
use ac2_proto::frame::ValidityMask;
use ac2_proto::model::LevelScale;

use crate::axis::{self, Axis, Range, TickKind};
use crate::banner::Status;
use crate::canvas::{self, Canvas, Margins, anchor, label};
use crate::format;
use crate::primitives::{
    HAlign, Heatmap, HeatmapAxes, HeatmapColumn, HeatmapId, Polyline, Rect, Scene, VAlign, Viewport,
};
use crate::spectrum::{SpectrumTrace, offset_note};
use crate::theme::Theme;
use crate::time::Freshness;
use crate::view::Style;
use crate::view::{FREQ_LIMIT_HI, FREQ_LIMIT_LO, SpectrumMode, ViewState};

mod plates;
pub(crate) use plates::{cursor_lines, legend_over, legend_shows};
use plates::{history_cursor, tracked_marks};

/// Time slots a second: one per 33 ms, the period frames are published at over the
/// network, and about the update rate of a spectrum of up to 4096 points at 48 kHz.
pub const SLOTS_PER_S: u32 = 30;
/// How far the time axis may stand from the end of the newest slot, slots
/// ([`SpectrographHistory::lead_slots`]): back to the newest slot's start, and on past it
/// while the next frame is due, which the axis's own reach bounds
/// ([`crate::scroll_clock::ScrollClock::reach_s`]); this bound only keeps a picture of a
/// slow stream from standing far from its data (a quarter second at 30 slots a second).
pub const LEAD_SLOTS: (f64, f64) = (-1.0, 8.0);
/// At most this many slots, whatever the history length: the 4096 texels a Pi 4 class GPU
/// allows per texture side (the ring is one texture). A longer history has longer slots.
pub const MAX_SLOTS: usize = 4096;

/// Time slots of a history `span_s` seconds long: [`SLOTS_PER_S`] a second, at most
/// [`MAX_SLOTS`]. 120 s: 3600 slots; of [`MAX_ROWS`] f32 levels each, 29 MB at most (a
/// 20 Hz – 20 kHz spectrum has under half the rows).
pub fn slots(span_s: u32) -> usize {
    (span_s.max(1) as usize * SLOTS_PER_S as usize).min(MAX_SLOTS)
}
/// Frequency rows per octave: the spectrum's own display columns per octave, so the
/// spectrograph resolves what the curve above it shows.
pub const ROWS_PER_OCTAVE: f64 = 96.0;
/// At most this many frequency rows (about 21 octaves at [`ROWS_PER_OCTAVE`]).
pub const MAX_ROWS: usize = 2048;

/// A grid's columns resampled onto rows evenly spaced in log frequency: each row is the
/// highest level among the columns that overlap it, so a tone in one narrow column keeps
/// its level, and a wide column (a third-octave band, a low single-bin column) fills every
/// row it spans.
#[derive(Clone, Debug, PartialEq)]
pub struct RowMap {
    lo_hz: f64,
    hi_hz: f64,
    /// Columns `[first, end)` overlapping each row.
    cols: Vec<(u32, u32)>,
}

impl RowMap {
    /// The rows for columns with band `edges` (ascending), from the lowest positive edge to
    /// the highest; `None` when that is no span (no column above 0 Hz).
    pub fn new(edges: &[(f64, f64)]) -> Option<Self> {
        let lo = edges
            .iter()
            .flat_map(|e| [e.0, e.1])
            .find(|f| *f > 0.0)?
            .max(FREQ_LIMIT_LO);
        let hi = edges.last()?.1.min(FREQ_LIMIT_HI);
        if hi.is_nan() || hi <= lo {
            return None;
        }
        let rows = ((hi / lo).log2() * ROWS_PER_OCTAVE)
            .ceil()
            .clamp(1.0, MAX_ROWS as f64) as usize;
        let step = (hi / lo).ln() / rows as f64;
        let cols = (0..rows)
            .map(|r| {
                let a = lo * (step * r as f64).exp();
                let b = lo * (step * (r + 1) as f64).exp();
                let first = edges.partition_point(|e| e.1 <= a);
                let end = edges.partition_point(|e| e.0 < b).max(first);
                (first as u32, end as u32)
            })
            .collect();
        Some(Self {
            lo_hz: lo,
            hi_hz: hi,
            cols,
        })
    }

    pub fn rows(&self) -> usize {
        self.cols.len()
    }

    /// Lower edge of the lowest row, Hz.
    pub fn lo_hz(&self) -> f64 {
        self.lo_hz
    }

    /// Upper edge of the highest row, Hz.
    pub fn hi_hz(&self) -> f64 {
        self.hi_hz
    }

    /// The row `hz` falls in; `None` outside the rows.
    pub fn row_of(&self, hz: f64) -> Option<usize> {
        if !(hz >= self.lo_hz && hz < self.hi_hz) {
            return None;
        }
        let t = (hz / self.lo_hz).ln() / (self.hi_hz / self.lo_hz).ln();
        Some(((t * self.rows() as f64) as usize).min(self.rows() - 1))
    }

    /// One frame's `level` per column (NaN, or a validity flag set, is no value) as rows;
    /// a row without a value is NaN. A row is the highest of its columns, so a single-bin
    /// tone keeps its level, or with `mean` (a density) their mean in power, so a noise
    /// reads its density as the spectrum's own columns do.
    pub fn resample(
        &self,
        level: &[f32],
        validity: Option<&[ValidityMask]>,
        mean: bool,
    ) -> HeatmapColumn {
        let ok =
            |i: usize| validity.is_none_or(|v| v.get(i).is_some_and(|m| *m == ValidityMask::NONE));
        self.cols
            .iter()
            .map(|&(a, b)| {
                let values = (a as usize..(b as usize).min(level.len()))
                    .filter(|&i| ok(i) && level[i].is_finite())
                    .map(|i| level[i]);
                if mean {
                    let (sum, n) = values.fold((0.0f64, 0u32), |(s, n), l| {
                        (s + 10f64.powf(f64::from(l) / 10.0), n + 1)
                    });
                    if n == 0 {
                        f32::NAN
                    } else {
                        (10.0 * (sum / f64::from(n)).log10()) as f32
                    }
                } else {
                    values.fold(f32::NAN, f32::max)
                }
            })
            .collect()
    }
}

/// One spectrum / RTA frame as the history takes it.
#[derive(Clone, Copy, Debug)]
pub struct SpectrographFrame<'a> {
    pub seq: u64,
    /// The audio time the frame ends at, ns on the stream's sample clock
    /// (`audio_sample ÷ rate`): frames are placed by when they were measured, not by when
    /// the link delivered them.
    pub at_ns: u64,
    pub grid: GridId,
    /// Band edges of the grid's columns ([`GridDef::edges`](ac2_proto::GridDef::edges)).
    pub edges: &'a [(f64, f64)],
    pub scale: LevelScale,
    /// What the levels are: a narrowband spectrum's tone level or density, smoothed or
    /// not, or RTA bands.
    pub quantity: crate::spectrum::Quantity,
    pub level: &'a [f32],
    pub validity: Option<&'a [ValidityMask]>,
}

/// The spectrograph history of one measurement: a ring of [`slots`] time slots of
/// resampled frames, newest at `newest`.
#[derive(Clone, Debug)]
pub struct SpectrographHistory {
    span_s: u32,
    slot_ns: u64,
    grid: Option<GridId>,
    scale: Option<LevelScale>,
    quantity: Option<crate::spectrum::Quantity>,
    map: Option<Arc<RowMap>>,
    ring: Vec<Option<HeatmapColumn>>,
    /// Per ring position, whether its levels have the sine's tones kept out of the
    /// smoothing ([`Quantity::tones_out`](crate::spectrum::Quantity::tones_out)): the sine
    /// starts and stops within one history.
    tones_out: Vec<bool>,
    /// Absolute slot (audio time / slot length) of the newest frame.
    newest: Option<u64>,
    last_seq: Option<u64>,
    /// The stream had a break (stale, stopped) since the newest frame.
    broken: bool,
    /// Counts the times the ring was emptied or rewritten whole, so a picture made of it
    /// (the 3D spectrograph's skyline) knows to start over rather than fold.
    generation: u64,
    /// Counts every change to the ring, so a picture made of it knows when it has nothing
    /// new to take (a second frame in the newest slot changes the ring, not the slot).
    revision: u64,
}

impl SpectrographHistory {
    /// An empty history `span_s` seconds long.
    pub fn new(span_s: u32) -> Self {
        let span_s = span_s.max(1);
        let n = slots(span_s);
        Self {
            span_s,
            slot_ns: u64::from(span_s) * 1_000_000_000 / n as u64,
            grid: None,
            scale: None,
            quantity: None,
            map: None,
            ring: vec![None; n],
            tones_out: vec![false; n],
            newest: None,
            last_seq: None,
            broken: false,
            generation: 0,
            revision: 0,
        }
    }

    pub fn span_s(&self) -> u32 {
        self.span_s
    }

    /// Time slots in the ring.
    pub fn slots(&self) -> usize {
        self.ring.len()
    }

    /// Length of one time slot, seconds.
    pub fn slot_s(&self) -> f64 {
        self.slot_ns as f64 / 1e9
    }

    /// The level scale of the frames held.
    pub fn scale(&self) -> Option<LevelScale> {
        self.scale
    }

    /// What the levels held are: tone level or density (smoothed or not), or bands.
    fn quantity(&self) -> crate::spectrum::Quantity {
        self.quantity.unwrap_or(crate::spectrum::Quantity::Tone)
    }

    /// The unit of the levels held: `dBFS`, `dB SPL/Hz`, …
    pub fn unit(&self) -> Option<&'static str> {
        self.scale
            .map(|s| crate::spectrum::value_unit(s, self.quantity()))
    }

    /// Displayed level `v` of the history `before_s` seconds before its newest frame, as
    /// the spectrum's cursor reads one: `−23.5 dBFS (tone)`, `94.0 dB SPL/Hz (density)`; a
    /// dash for none, or before the first frame said what the levels are in.
    pub fn level_noted(&self, v: f64, before_s: f64) -> String {
        let Some(s) = self.scale else {
            return format::NO_VALUE.to_string();
        };
        let out = self.position(before_s).is_some_and(|at| self.tones_out[at]);
        crate::spectrum::level_noted(v, s, self.quantity().with_tones_out(out))
    }

    /// Whether the slots held differ in having the sine's tones kept out of the smoothing.
    fn tones_differ(&self) -> bool {
        let mut held = self
            .ring
            .iter()
            .zip(&self.tones_out)
            .filter_map(|(c, out)| c.as_ref().map(|_| *out));
        held.next()
            .is_some_and(|first| held.any(|out| out != first))
    }

    /// The unit with what the levels are, as the spectrum's cursor reads it:
    /// `dBFS (tone)`, `dB SPL/Hz (density)`; what holds of every slot while the sine
    /// started or stopped within them.
    pub fn unit_noted(&self) -> Option<String> {
        let note = if self.tones_differ() {
            crate::spectrum::floor_note(self.quantity())
        } else {
            crate::spectrum::quantity_note(self.quantity())
        };
        self.unit().map(|u| format!("{u} ({note})"))
    }

    pub fn rows(&self) -> Option<&RowMap> {
        self.map.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.newest.is_none()
    }

    /// The ring of slots by ring position.
    pub fn ring(&self) -> &[Option<HeatmapColumn>] {
        &self.ring
    }

    /// Ring position of the oldest slot shown (the bottom of the picture).
    pub fn scroll(&self) -> u32 {
        self.newest
            .map_or(0, |n| ((n + 1) % self.ring.len() as u64) as u32)
    }

    /// Forgets every frame (the grid and scale are taken again from the next one).
    pub fn clear(&mut self) {
        self.ring.iter_mut().for_each(|c| *c = None);
        self.newest = None;
        self.broken = false;
        self.generation += 1;
        self.revision += 1;
    }

    /// Changes whenever the ring is emptied or rewritten whole; between two equal values
    /// frames only ever went in after the newest.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Changes whenever the ring changes at all.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Audio time at the end of the newest frame's slot, seconds: what a cursor's age
    /// counts back from.
    pub fn newest_end_s(&self) -> Option<f64> {
        self.newest.map(|n| (n + 1) as f64 * self.slot_s())
    }

    /// Absolute slot (audio time ÷ slot length) of the newest frame.
    pub fn newest_slot(&self) -> Option<u64> {
        self.newest
    }

    /// The column at absolute slot `slot`; `None` outside the history or where it has no
    /// frame.
    pub fn at_slot(&self, slot: u64) -> Option<&HeatmapColumn> {
        let newest = self.newest?;
        let n = self.ring.len() as u64;
        if slot > newest || newest - slot >= n {
            return None;
        }
        self.ring[(slot % n) as usize].as_ref()
    }

    /// The stream stopped delivering (STALE, measurement stopped): the time until the next
    /// frame is a gap.
    pub fn mark_break(&mut self) {
        self.broken = true;
    }

    /// Takes frame `f`; whether the picture changed. A frame seen already (same `seq`) is
    /// ignored. A new grid, level scale or spectrum level starts over: rows of another grid,
    /// or levels in another unit, cannot share a colour field.
    pub fn push(&mut self, f: &SpectrographFrame<'_>) -> bool {
        if self.last_seq == Some(f.seq) {
            return false;
        }
        self.last_seq = Some(f.seq);
        if self.grid != Some(f.grid)
            || self.scale != Some(f.scale)
            || self.quantity.is_none_or(|q| !q.same_axis(f.quantity))
            || self.map.is_none()
        {
            self.clear();
            self.grid = Some(f.grid);
            self.scale = Some(f.scale);
            self.map = RowMap::new(f.edges).map(Arc::new);
        }
        self.quantity = Some(f.quantity);
        let Some(map) = &self.map else {
            return false;
        };
        let col = map.resample(f.level, f.validity, f.quantity.is_density());
        let slot = f.at_ns / self.slot_ns;
        let n = self.ring.len() as u64;
        let at = |a: u64| (a % n) as usize;
        match self.newest {
            // Two frames in one slot: the slot shows the higher level of each row, as a
            // pixel over several slots does.
            Some(p) if slot == p => {
                let merged = match &self.ring[at(p)] {
                    Some(old) => old.iter().zip(col.iter()).map(|(a, b)| a.max(*b)).collect(),
                    None => col,
                };
                self.ring[at(p)] = Some(merged);
            }
            Some(p) if slot > p && slot - p < n => {
                // Without a break, the slots since the previous frame held what it showed
                // (the link leaves out frames that draw the same); after one, nothing.
                let fill = if self.broken {
                    None
                } else {
                    self.ring[at(p)].clone()
                };
                let out = self.tones_out[at(p)];
                for a in p + 1..slot {
                    self.ring[at(a)] = fill.clone();
                    self.tones_out[at(a)] = out;
                }
                self.ring[at(slot)] = Some(col);
            }
            // First frame, more than a history after the last, or the clock went back.
            _ => {
                self.ring.iter_mut().for_each(|c| *c = None);
                self.ring[at(slot)] = Some(col);
                self.generation += 1;
            }
        }
        self.tones_out[at(slot)] = f.quantity.tones_out();
        self.newest = Some(slot);
        self.broken = false;
        self.revision += 1;
        true
    }

    /// How far past the end of the newest slot the time axis stands at audio time `at_s`
    /// ([`crate::scroll_clock::ScrollClock::position_s`]), in slots, within
    /// [`LEAD_SLOTS`]: the picture scrolls on by it, its top edge (the 3D view's front
    /// edge) standing at `at_s`. Negative while the axis is inside the newest slot (its
    /// later part is not drawn yet); positive while the next frame is due, the newest
    /// column then standing in for the time since, as the slots between two frames do once
    /// the next one is in. 0 without frames or a position (drawn at their places).
    pub fn lead_slots(&self, at_s: Option<f64>) -> f64 {
        let (Some(n), Some(at)) = (self.newest, at_s.filter(|a| a.is_finite())) else {
            return 0.0;
        };
        (at / self.slot_s() - (n + 1) as f64).clamp(LEAD_SLOTS.0, LEAD_SLOTS.1)
    }

    /// The audio time, s, the time axis stands at when drawn `lead_slots` past the end of
    /// the newest slot: [`Self::lead_slots`]'s inverse within its bounds. `None` without
    /// frames.
    pub fn axis_s(&self, lead_slots: f64) -> Option<f64> {
        let n = self.newest?;
        let lead = if lead_slots.is_finite() {
            lead_slots
        } else {
            0.0
        };
        Some(((n + 1) as f64 + lead) * self.slot_s())
    }

    /// Where this history's rows are drawn with the time axis at audio time `at_s`, s:
    /// `at_s` within [`LEAD_SLOTS`] of the newest slot's end. A second history drawn beside
    /// this one (the 3D view's mirror) stands on it, so it is where this one's rows are
    /// also when they wait past their newest frame. `None` (rows at their places) stays
    /// `None`; without frames, `at_s` as given.
    pub fn drawn_axis_s(&self, at_s: Option<f64>) -> Option<f64> {
        let at = at_s.filter(|a| a.is_finite())?;
        self.axis_s(self.lead_slots(Some(at))).or(Some(at))
    }

    /// The level at `hz`, `before_s` seconds before the newest frame; `None` outside the
    /// history or where there is no value.
    pub fn value_at(&self, hz: f64, before_s: f64) -> Option<f32> {
        let at = self.position(before_s)?;
        let row = self.rows()?.row_of(hz)?;
        let col = self.ring[at].as_ref()?;
        col.get(row).copied().filter(|v| v.is_finite())
    }

    /// The level the picture shows at `hz` in a pixel covering `pixel` (Hz), `before_s`
    /// seconds before the newest frame: the row holding `hz`, or where a pixel covers
    /// several rows the highest of them, as the picture draws one (`heatmap.wgsl`).
    pub fn value_under(&self, hz: f64, pixel: (f64, f64), before_s: f64) -> Option<f32> {
        let rows = self.rows()?;
        let row_oct = (rows.hi_hz() / rows.lo_hz()).log2() / rows.rows() as f64;
        if (pixel.1 / pixel.0).log2() <= row_oct {
            return self.value_at(hz, before_s);
        }
        let last = rows.rows() - 1;
        let (a, b) = (
            rows.row_of(pixel.0).unwrap_or(0),
            rows.row_of(pixel.1).unwrap_or(last),
        );
        rows.row_of(hz)?;
        let col = self.ring[self.position(before_s)?].as_ref()?;
        col.get(a..=b)?
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .reduce(f32::max)
    }

    /// Ring position of the slot `before_s` seconds before the newest frame; `None` outside
    /// the history.
    fn position(&self, before_s: f64) -> Option<usize> {
        let newest = self.newest?;
        if before_s.is_nan() || before_s < 0.0 {
            return None;
        }
        let back = (before_s / self.slot_s()).floor() as u64;
        let n = self.ring.len() as u64;
        (back < n && back <= newest).then(|| ((newest - back) % n) as usize)
    }
}

/// What the spectrograph shows: the history of the pane's measurement and how to read it.
#[derive(Clone, Debug)]
pub struct SpectrographInput<'a> {
    /// The measurement's live curve: its legend row's, and the one whose
    /// tracked peaks (P) are marked on the newest row.
    pub key: crate::trace::TraceKey,
    pub history: &'a SpectrographHistory,
    pub name: String,
    /// The level range the colours span (the pane's level axis for the history's scale).
    pub range: Range,
    /// The measurement's display offset, dB, added to its levels as on its curve.
    pub offset_db: f64,
    pub freshness: Option<Freshness>,
    /// The measurement's colour map ([`ac2_proto::model::SpectrumDisplay`]).
    pub colours: crate::primitives::Colormap,
    /// How far past the newest slot the time axis stands
    /// ([`SpectrographHistory::lead_slots`]); 0 draws the slots at their places.
    pub lead_slots: f64,
}

/// Cursor values in the spectrograph.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrographCursor {
    pub freq_hz: f64,
    pub before_s: f64,
    /// Its lines on the cursor values' plate ([`cursor_lines`]): the frequency, then
    /// `4.2 s ago  −23.5 dBFS (tone)`.
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpectrographScene {
    /// The whole picture.
    pub scene: Scene,
    /// Banners above the spectrograph.
    pub banners: Vec<crate::banner::BannerRow>,
    /// The spectrograph's plot rectangle.
    pub plot: Rect,
    /// Frequency, as the spectrum's (same pixels).
    pub x_axis: Axis,
    /// Seconds before the newest frame, 0 at the top.
    pub time_axis: Axis,
    /// The colour bar and its level axis.
    pub bar: Rect,
    pub bar_axis: Axis,
    /// Above the plot: `Main L · last 30 s · dBFS`, ` · stopped` when it is.
    pub caption: String,
    pub cursor: Option<SpectrographCursor>,
    /// The cursor values' plate.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// Shown in the plot instead of a picture (nothing measured yet).
    pub message: Option<String>,
    /// Where the marked multi-resolution spectrum's windows change, drawn across the
    /// history too: its rows above a line update more often than those below.
    pub stitches: Vec<crate::stitch::Stitch>,
    /// The legend's rows as drawn: the measurement's curve, named and tagged as in the
    /// spectrum's legend.
    pub legend_shown: Vec<String>,
    /// The legend's plate; `None` when hidden or without a curve.
    pub legend_box: Option<crate::legend::LegendBox>,
    /// Where its row is: a click there selects the measurement.
    pub legend_hits: Vec<crate::legend::LegendHit>,
    /// The measurement's tracked peaks (P), each marked at its frequency on the newest row
    /// with its rank; empty while its peak mode does not track.
    pub peaks: Vec<crate::spectrum::SpectrumPeaks>,
    /// Their list as drawn; `None` without one, or at traces only (T).
    pub peak_list: Option<String>,
    /// The peak list's plate.
    pub peaks_box: Option<crate::plate::PlateBox>,
    /// The harmonics plate's text: what the measurement's spectrum reads of the generator's
    /// sine, as the spectrum view writes it (no marks: there is no level axis to put them
    /// on). `None` without a reading and at traces only.
    pub harmonic_list: Option<String>,
    /// The harmonics plate.
    pub harmonics_box: Option<crate::plate::PlateBox>,
    /// What the fit found of the sine, for the harmonics plate's hover.
    pub harmonics_note: Option<String>,
}

impl SpectrographScene {
    /// The plates the operator moves.
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.legend_box
            .as_ref()
            .map(|b| b.plate)
            .into_iter()
            .chain(self.readout_box)
            .chain(self.peaks_box)
            .chain(self.harmonics_box)
            .collect()
    }
}

/// The caption's last words when a layout names the 3D view on a GPU without it.
pub const NO_3D: &str = "3D needs a faster GPU";

const BAR_GAP: f32 = 8.0;
const BAR_W: f32 = 10.0;
/// Right of the plots: the colour bar and its labels.
pub const RIGHT_MARGIN: f32 = BAR_GAP + BAR_W + 4.0 + 34.0;
/// Above the spectrograph plot: its caption.
const CAPTION_H: f32 = 16.0;
/// Entries of the colour bar: the colormap's own resolution.
const BAR_STEPS: usize = 256;

const HISTORY_ID: HeatmapId = HeatmapId(1);
pub(crate) const BAR_ID: HeatmapId = HeatmapId(2);

/// The spectrum pane in its spectrograph view: the banners and the spectrograph of `sg`,
/// its caption carrying the calibration the spectrum's would; the curves of `traces` (as
/// [`crate::spectrum::spectrum_scene`] takes them) give its legend, peaks and harmonics. A
/// colour bar with the level range right of it. `Err` (the pane has no measurement to draw a history of: none, or its own hidden or
/// stopped before a frame) draws an empty plot with that text, which says why and what
/// brings one ([`crate::missing`]).
///
/// Asked for [`SpectrumMode::Spectrograph3d`], the GPU has no 3D view (the UI draws that
/// one itself otherwise): the flat spectrograph, its caption ending in [`NO_3D`].
pub fn spectrograph_scene(
    traces: &[SpectrumTrace<'_>],
    status: &Status,
    sg: Result<&SpectrographInput<'_>, &str>,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> SpectrographScene {
    let (sg, missing) = (sg.ok(), sg.err());
    let chrome = view.chrome;
    let cursor_hz = view.cursor_hz.filter(|_| chrome.cursor());
    let no_3d = view.spectrum.mode == SpectrumMode::Spectrograph3d;
    // The colour bar sits right of the plots; a column neighbour may reserve more. The
    // picture alone on the stage has no bar: its colours are read as a picture there.
    let m = Margins::of(view);
    let naked = view.naked();
    let right = if naked {
        0.0
    } else {
        crate::freq_column::right(RIGHT_MARGIN, view)
    };
    let span = sg.map_or(ac2_proto::model::SpectrumDisplay::DEFAULT_SPAN_S, |s| {
        s.history.span_s()
    });
    let mut c0 = Canvas::of(size, theme, naked);
    let plot_w = (size.width - m.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c0, status, m.left, plot_w, size, naked, theme);
    let top = strip.rect.bottom() + m.top;
    let (mut layers, banners) = (c0.into_scene(size).layers, strip.rows);
    let mut c = Canvas {
        naked,
        ..Canvas::default()
    };
    // Outside the stage the plot keeps its place at every step, so the picture's scale
    // does not move with T; on it, no caption means no band for one.
    let caption_h = if naked { 0.0 } else { CAPTION_H };
    let plot = Rect::new(
        m.left,
        top + caption_h,
        (size.width - m.left - right).max(1.0),
        (size.height - top - caption_h - m.bottom).max(1.0),
    );
    let x_axis = axis::freq_axis(view.freq.range(), plot.x, plot.right());
    let cursor = sg.and_then(|s| history_cursor(s, cursor_hz, view, span, &x_axis.mapping));
    let colormap = sg.map_or_else(Default::default, |s| s.colours);
    let mut time_axis = axis::linear_axis(
        Range::new(0.0, f64::from(span)),
        plot.y,
        plot.bottom(),
        "s ago",
    );
    for t in &mut time_axis.ticks {
        if let Some(l) = &mut t.label {
            l.push_str(" s");
        }
    }
    // Only the major lines over the colours: the minor ones would hatch them.
    let major = |a: &Axis| Axis {
        ticks: a
            .ticks
            .iter()
            .filter(|t| t.kind == TickKind::Major)
            .cloned()
            .collect(),
        ..a.clone()
    };
    canvas::pane_frame(
        &mut c,
        plot,
        &major(&x_axis),
        &major(&time_axis),
        true,
        "",
        Style { chrome, theme },
    );

    let range = sg.map_or(view.spectrum.level, |s| s.range);
    let bar = Rect::new(plot.right() + BAR_GAP, plot.y, BAR_W, plot.h);
    let unit = sg
        .and_then(|s| s.history.unit())
        .map_or(String::new(), str::to_string);
    let bar_axis = axis::linear_axis(range, bar.bottom(), bar.y, &unit);
    crate::canvas::follow_shade(
        &mut c,
        Rect::new(
            bar.right(),
            bar.y,
            (size.width - bar.right()).max(0.0),
            bar.h,
        ),
        view.spectrum.follow_shade,
        theme,
    );
    if range.is_valid() && !naked {
        let values: HeatmapColumn = (0..BAR_STEPS)
            .map(|i| (range.lo + range.span() * (i as f64 + 0.5) / BAR_STEPS as f64) as f32)
            .collect();
        c.base.heatmaps.push(Heatmap {
            id: BAR_ID,
            rect: bar,
            clip: None,
            columns: 1,
            rows: BAR_STEPS as u32,
            axes: HeatmapAxes::TimeAcross,
            scroll: 0,
            lead: 0.0,
            range: [range.lo as f32, range.hi as f32],
            colormap,
            opacity: 1.0,
            data: vec![Some(values)],
        });
        for t in bar_axis.ticks.iter().filter(|_| chrome.labels()) {
            if let Some(text) = &t.label {
                c.base.labels.push(label(
                    text.clone(),
                    [bar.right() + 4.0, t.pos],
                    anchor(HAlign::Left, VAlign::Center),
                    theme.small_font_size,
                    theme.axis_text,
                ));
            }
        }
    }

    let mut cap = crate::caption::Caption::default();
    let mut message = None;
    let xm = x_axis.mapping;
    let tm = time_axis.mapping;
    match sg {
        None => message = missing.map(str::to_string),
        Some(s) => {
            // The inputs and the span the time axis covers; the legend names the curve, and
            // without one (hidden) the caption does, ahead of its inputs. An offset
            // measurement says so: its colours are of the offset level.
            let offset = if s.offset_db == 0.0 {
                String::new()
            } else {
                offset_note("", s.offset_db)
            };
            let named = legend_shows(traces, s.key, view);
            cap.inputs = if named {
                status.inputs.clone()
            } else {
                crate::caption::line(&[s.name.as_str(), status.inputs.as_str()])
            };
            let span = format!("last {span} s");
            let unit = s.history.unit_noted().unwrap_or_default();
            cap.details = vec![crate::caption::line(&[
                offset.trim_start_matches(" · "),
                &span,
                &unit,
            ])];
            // The legend tags the curve; without one (hidden), the caption does.
            let tag = match s.freshness {
                Some(f) if !named => f.tag(),
                Some(f) if f.is_stopped() => f.tag(),
                _ => None,
            };
            cap.tags.extend(tag);
            match s.history.rows() {
                Some(rows) if !s.history.is_empty() && range.is_valid() => {
                    let x0 = xm.to_px(rows.lo_hz());
                    let x1 = xm.to_px(rows.hi_hz());
                    let off = s.offset_db;
                    // Under the grid's lines in a window; drawn naked it is the data.
                    let under = if naked { &mut c.data } else { &mut c.base };
                    under.heatmaps.push(Heatmap {
                        id: HISTORY_ID,
                        rect: Rect::new(x0, plot.y, (x1 - x0).max(1.0), plot.h),
                        clip: Some(plot),
                        columns: s.history.slots() as u32,
                        rows: rows.rows() as u32,
                        axes: HeatmapAxes::TimeUp,
                        scroll: s.history.scroll(),
                        lead: s.lead_slots as f32,
                        // The colours are those of the displayed (offset) level.
                        range: [(range.lo - off) as f32, (range.hi - off) as f32],
                        colormap,
                        opacity: if s.freshness.is_some_and(|f| f.is_stale()) {
                            theme.stale_alpha
                        } else {
                            1.0
                        },
                        data: s.history.ring().to_vec(),
                    });
                }
                _ => {
                    message = Some(crate::missing::missing_text(
                        &s.name,
                        crate::missing::Missing::NotYet {
                            what: "frames",
                            after: None,
                        },
                        "",
                    ))
                }
            }
        }
    }
    // The caption also says what the spectrum's would: the window and the calibration of
    // the pane's first curve, shortened as the spectrum shortens it, before its own
    // details go.
    if let Some(own) = cap.details.first().cloned()
        && let Some(cal) = traces.first().map(|t| t.caption.as_str())
        && !cal.is_empty()
    {
        let mut forms: Vec<String> = crate::spectrum::caption_forms(cal)
            .iter()
            .filter(|f| !f.is_empty())
            .map(|f| crate::caption::line(&[own.as_str(), f]))
            .collect();
        forms.push(own);
        cap.details = forms;
    }
    // The note stays at every width: it tells why the layout's 3D view is flat.
    if no_3d {
        cap.tags.push(NO_3D.to_string());
    }
    let caption = if chrome.caption() {
        cap.full()
    } else {
        String::new()
    };
    // At the right of the plot's top line as every caption, on the band above the history
    // rather than over it: dim text over the colours would not read.
    let line = Rect::new(plot.x, plot.y - CAPTION_H, plot.w, plot.h);
    crate::caption::draw(&mut c.base, &cap, line, plot.x, chrome, theme);
    // The reason nothing is drawn stands for the picture in a window, at every step;
    // drawn naked the pane is simply empty.
    if let Some(m) = &message {
        c.overlay.labels.push(label(
            m.clone(),
            [plot.x + plot.w / 2.0, plot.y + plot.h / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.small_font_size,
            theme.text_dim,
        ));
    }
    let stitches = crate::spectrum::marked_bands(traces, view)
        .map_or_else(Vec::new, |(b, _)| crate::stitch::stitches(b));
    let foot = crate::stitch::draw(&mut c, plot, &xm, &stitches, theme);
    if let Some(hz) = cursor_hz {
        canvas::vline(&mut c.overlay, plot, xm.to_px(hz), theme.cursor);
    }
    if let Some(cur) = &cursor {
        let y = tm.to_px(cur.before_s);
        if y.is_finite() && y >= plot.y && y <= plot.bottom() {
            c.overlay.polylines.push(Polyline::clipped(
                vec![[plot.x, y], [plot.right(), y]],
                theme.cursor,
                plot,
            ));
        }
    }
    // The legend plate over the one curve drawn, over the cursor's lines, as the plates
    // are on every view.
    let keys: Vec<_> = sg.map(|s| (s.key, None)).into_iter().collect();
    let legend = legend_over(&mut c.overlay, traces, &keys, view, plot, theme);
    let legend_rect: Vec<Rect> = legend
        .as_ref()
        .and_then(|l| l.b.as_ref())
        .map(|b| b.rect)
        .into_iter()
        .collect();
    // The cursor values' plate as every pane's, at the plot's top right.
    let mut readout_box = None;
    if let Some(cur) = &cursor {
        let lines: Vec<(String, crate::primitives::Color)> =
            cur.lines.iter().map(|l| (l.clone(), theme.text)).collect();
        let b = crate::plate::readout(
            &mut c.overlay,
            &lines,
            plot,
            &legend_rect,
            &view.plates.readout,
            view.plate_hover,
            theme,
        );
        readout_box = Some(b);
    }
    let (peaks, peak_list, peaks_box) = match sg {
        Some(s) if message.is_none() => tracked_marks(
            &mut c,
            traces,
            s.key,
            view,
            plot,
            &xm,
            &legend_rect
                .iter()
                .copied()
                .chain(readout_box.map(|b| b.rect))
                .collect::<Vec<_>>(),
            theme,
        ),
        _ => (Vec::new(), None, None),
    };
    let (harmonic_list, harmonics_box, harmonics_note) = match sg {
        Some(s) if message.is_none() => {
            let own: Vec<SpectrumTrace<'_>> =
                traces.iter().filter(|t| t.key == s.key).cloned().collect();
            let avoid: Vec<crate::plate::PlateBox> = readout_box
                .into_iter()
                .chain(peaks_box)
                .chain(legend.as_ref().and_then(|l| l.b.as_ref()).map(|b| b.plate))
                .collect();
            let (read, list, b) = crate::spectrum::harmonics::draw(
                &mut c, &own, &xm, None, plot, foot, &avoid, view, theme,
            );
            (list, b, crate::spectrum::harmonics::fit_notes(&read))
        }
        _ => (None, None, None),
    };
    let own = c.into_scene(size).layers;
    if naked {
        // The ground of the banners' canvas under this one's data.
        layers.truncate(1);
        layers.extend(own.into_iter().skip(1));
    } else {
        layers.extend(own.into_iter().take(3));
    }
    SpectrographScene {
        scene: Scene {
            viewport: size,
            layers,
        },
        banners,
        plot,
        x_axis,
        time_axis,
        bar,
        bar_axis,
        caption,
        cursor,
        readout_box,
        message,
        stitches,
        legend_shown: legend.as_ref().map_or_else(Vec::new, |l| l.shown.clone()),
        legend_box: legend.as_ref().and_then(|l| l.b.clone()),
        legend_hits: legend.as_ref().map_or_else(Vec::new, |l| l.hits.clone()),
        peaks,
        peak_list,
        peaks_box,
        harmonic_list,
        harmonics_box,
        harmonics_note,
    }
}

#[cfg(test)]
pub(crate) mod tests;
