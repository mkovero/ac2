//! The spectrograph's history: the frames of one measurement as levels over log frequency
//! and time.
//!
//! The frames' columns are resampled once, when they arrive, onto an even log-frequency
//! grid of [`ROWS_PER_OCTAVE`], and placed on a time grid of [`SLOTS_PER_S`] slots a second
//! over the history length ([`slots`]): the slot is as long at every length, so a spectrum
//! that updates about 30 times a second keeps a row per update over two minutes as over ten
//! seconds.
//!
//! A frame is stamped with the end of its audio (the stream's sample clock, `audio_sample ÷
//! rate`), but shows a whole window of it, and a sound shows most in the frame whose window
//! is centred on it. Each frame says how far back that middle is
//! ([`ac2_proto::frame::AudioCentre`]) and goes in there, frequency by frequency, as a
//! multi-resolution spectrum has windows of several lengths: a click stands level over
//! frequency. The slots from there to the newest frame's end are empty until the frames
//! that will be centred on them arrive.
//!
//! A frame stands for the time around its middle up to the next one's, so a long FFT that
//! updates a few times a second fills its slots, and so does a run of frames the link left
//! out because they drew the same. Time without frames (the stream went STALE, the
//! measurement stopped) is a gap, never the last spectrum smeared across it. The sample
//! clock spaces the frames as the audio did; a capture time on the wall clock would add the
//! daemon's hand-off jitter to their spacing.

use std::collections::BTreeMap;
use std::sync::Arc;

use ac2_proto::GridId;
use ac2_proto::frame::{ColumnTime, ValidityMask};
use ac2_proto::model::LevelScale;

use crate::format;
use crate::primitives::HeatmapColumn;
use crate::view::{FREQ_LIMIT_HI, FREQ_LIMIT_LO};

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

    /// When the audio behind row `r` was, of `times` per column: that of the column it
    /// mostly shows, the highest of `level`.
    fn time_of(&self, r: usize, times: &[ColumnTime], level: &[f32]) -> ColumnTime {
        let (a, b) = self.cols[r];
        let at = (a as usize..b as usize)
            .filter(|c| level.get(*c).is_some_and(|v| v.is_finite()))
            .max_by(|x, y| level[*x].total_cmp(&level[*y]))
            .unwrap_or(a as usize);
        times.get(at).copied().unwrap_or_default()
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
    /// When the audio behind each column was, against that end; empty: at the end.
    pub times: &'a [ColumnTime],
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

/// One row of the history as far as it is written.
#[derive(Clone, Copy, Debug, Default)]
struct Written {
    /// The slot after the last one written.
    until: u64,
    /// The newest level and the audio time of the middle of its audio, s; `None` after a
    /// break and while the row has no level.
    held: Option<(f64, f32)>,
}

/// The spectrograph history of one measurement: a ring of [`slots`] time slots of
/// resampled frames, up to the end of the newest frame's audio at `newest`.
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
    /// Per ring position, the [`Self::revision`] that last changed it.
    changed: Vec<u64>,
    /// Per row, how far it is written: each has windows of its own length in a
    /// multi-resolution spectrum, and reaches as near to the end as they let it.
    written: Vec<Written>,
    /// [`Quantity::tones_out`](crate::spectrum::Quantity::tones_out) of the newest frame.
    held_out: bool,
    /// Absolute slot (audio time / slot length) the newest frame's audio ends in.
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
            changed: vec![0; n],
            written: Vec::new(),
            held_out: false,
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

    /// Displayed level `v` of the history at audio time `at_s`, as the spectrum's cursor reads one: `−23.5 dBFS (tone)`, `94.0 dB SPL/Hz (density)`; a
    /// dash for none, or before the first frame said what the levels are in.
    pub fn level_noted(&self, v: f64, at_s: f64) -> String {
        let Some(s) = self.scale else {
            return format::NO_VALUE.to_string();
        };
        let out = self.position(at_s).is_some_and(|at| self.tones_out[at]);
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
            crate::spectrum::rest_note(self.quantity())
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
        self.empty();
        self.newest = None;
        self.broken = false;
        self.revision += 1;
    }

    fn empty(&mut self) {
        self.ring.iter_mut().for_each(|c| *c = None);
        self.written.fill(Written::default());
        self.generation += 1;
    }

    /// Changes whenever the ring is emptied; between two equal values only the slots
    /// [`Self::changed_since`] tells of changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Changes whenever the ring changes at all.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The oldest absolute slot changed since [`Self::revision`] was `revision`: a frame's
    /// levels go in at the middle of its audio, behind the newest slot.
    pub fn changed_since(&self, revision: u64) -> Option<u64> {
        let newest = self.newest?;
        let n = self.ring.len() as u64;
        (newest.saturating_sub(n - 1)..=newest).find(|s| self.changed[(s % n) as usize] > revision)
    }

    /// Audio time at the end of the slot the newest frame's audio ends in, seconds.
    pub fn newest_end_s(&self) -> Option<f64> {
        self.newest.map(|n| (n + 1) as f64 * self.slot_s())
    }

    /// Absolute slot (audio time ÷ slot length) the newest frame's audio ends in.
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

    /// Whether the newest frame taken is `seq`: taking it again changes nothing.
    pub fn has(&self, seq: u64) -> bool {
        self.last_seq == Some(seq)
    }

    /// Takes frame `f`; whether the picture changed. A frame seen already (same `seq`) is
    /// ignored. A new grid, level scale or spectrum level starts over: rows of another grid,
    /// or levels in another unit, cannot share a colour field.
    pub fn push(&mut self, f: &SpectrographFrame<'_>) -> bool {
        if self.has(f.seq) {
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
        let Some(map) = self.map.clone() else {
            return false;
        };
        let col = map.resample(f.level, f.validity, f.quantity.is_density());
        self.written.resize(map.rows(), Written::default());
        let end = f.at_ns / self.slot_ns;
        let n = self.ring.len() as u64;
        self.revision += 1;
        match self.newest {
            Some(p) if end >= p && end - p < n => {
                for s in p + 1..=end {
                    self.ring[(s % n) as usize] = None;
                    self.changed[(s % n) as usize] = self.revision;
                }
            }
            // First frame, more than a history after the last, or the clock went back.
            _ => self.empty(),
        }
        if std::mem::take(&mut self.broken) {
            self.written.iter_mut().for_each(|w| w.held = None);
        }
        self.newest = Some(end);
        let out = f.quantity.tones_out();
        self.place(f, &map, &col, end, out);
        self.held_out = out;
        true
    }

    /// Writes `col`, frame `f` as rows, ending in slot `end`, each row at its own time.
    ///
    /// A spectrum stands for the hop around the middle of its audio: the slots there show
    /// it, and at least the one the middle is in. The slots since the previous spectrum's
    /// held what that one showed (the link leaves out frames that draw the same); after a
    /// break they hold nothing. Two spectra in one slot show the higher level, as a pixel
    /// over several slots does. A row whose audio is no newer than what it has (an average
    /// that took on more frames) waits for one that is.
    fn place(&mut self, f: &SpectrographFrame<'_>, map: &RowMap, col: &[f32], end: u64, out: bool) {
        let n = self.ring.len() as u64;
        let first = end.saturating_sub(n - 1);
        let slot_s = self.slot_s();
        let at_s = f.at_ns as f64 / 1e9;
        // Slots are written as a whole: the ring's columns are shared with what draws them.
        let mut open: BTreeMap<u64, (Vec<f32>, bool)> = BTreeMap::new();
        let (ring, held_out, rows) = (&self.ring, self.held_out, map.rows());
        let mut write = |s: u64, row: usize, v: f32, new: bool| {
            let (c, is_new) = open.entry(s).or_insert_with(|| {
                let kept = ring[(s % n) as usize].as_deref();
                (
                    kept.map_or_else(|| vec![f32::NAN; rows], <[f32]>::to_vec),
                    false,
                )
            });
            // `max` keeps the number where one side has none (NaN).
            c[row] = c[row].max(v);
            *is_new |= new;
        };
        for (r, (w, &v)) in self.written.iter_mut().zip(col).enumerate() {
            let t = map.time_of(r, f.times, f.level);
            let middle = at_s - t.age;
            if w.held.is_some_and(|(before, _)| middle < before) {
                continue;
            }
            let place = (middle / slot_s).max(0.0);
            let s = (place as u64).min(end);
            // The slots whose own middle is within half a hop.
            let half = t.hop / slot_s / 2.0;
            let from = ((place - half - 0.5).ceil().max(0.0) as u64).min(s);
            let to = ((place + half - 0.5).ceil().max(0.0) as u64).clamp(s + 1, end + 1);
            let next = w.until.max(first);
            if let Some((_, old)) = w.held {
                (next..from).for_each(|s| write(s, r, old, false));
            }
            if v.is_finite() {
                if s >= first && s < next {
                    write(s, r, v, true);
                }
                (from.max(next)..to).for_each(|s| write(s, r, v, true));
            }
            // Without a level nothing is written past what the last one held.
            if v.is_finite() {
                w.until = w.until.max(to);
            } else if w.held.is_some() {
                w.until = w.until.max(from);
            }
            w.held = v.is_finite().then_some((middle, v));
        }
        let mut last: Option<HeatmapColumn> = None;
        for (s, (c, new)) in open {
            let at = (s % n) as usize;
            // Slots that hold one level share their column.
            let same =
                |l: &HeatmapColumn| l.iter().zip(&c).all(|(a, b)| a.to_bits() == b.to_bits());
            let column = last.take().filter(same).unwrap_or_else(|| c.into());
            last = Some(Arc::clone(&column));
            self.ring[at] = Some(column);
            self.tones_out[at] = if new { out } else { held_out };
            self.changed[at] = self.revision;
        }
    }

    /// How far past the end of the newest slot the time axis stands at audio time `at_s`
    /// ([`crate::scroll_clock::ScrollClock::position_s`]), in slots, within
    /// [`LEAD_SLOTS`]: the picture scrolls on by it, its top edge (the 3D view's front
    /// edge) standing at `at_s`. Negative while the axis is inside the newest slot (its
    /// later part is not drawn yet); positive while the next frame is due, the newest
    /// column (empty, or of a spectrum so short that it reaches there) then standing in for
    /// the time since. 0 without frames or a position (drawn at their places).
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

    /// The level at `hz` at audio time `at_s`; `None` outside the history or where there is
    /// no value.
    pub fn value_at(&self, hz: f64, at_s: f64) -> Option<f32> {
        let at = self.position(at_s)?;
        let row = self.rows()?.row_of(hz)?;
        let col = self.ring[at].as_ref()?;
        col.get(row).copied().filter(|v| v.is_finite())
    }

    /// The level the picture shows at `hz` in a pixel covering `pixel` (Hz) at audio time
    /// `at_s`: the row holding `hz`, or where a pixel covers several rows the highest of
    /// them, as the picture draws one (`heatmap.wgsl`).
    pub fn value_under(&self, hz: f64, pixel: (f64, f64), at_s: f64) -> Option<f32> {
        let rows = self.rows()?;
        let row_oct = (rows.hi_hz() / rows.lo_hz()).log2() / rows.rows() as f64;
        if (pixel.1 / pixel.0).log2() <= row_oct {
            return self.value_at(hz, at_s);
        }
        let last = rows.rows() - 1;
        let (a, b) = (
            rows.row_of(pixel.0).unwrap_or(0),
            rows.row_of(pixel.1).unwrap_or(last),
        );
        rows.row_of(hz)?;
        let col = self.ring[self.position(at_s)?].as_ref()?;
        col.get(a..=b)?
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .reduce(f32::max)
    }

    /// Ring position of the slot audio time `at_s` is in; past the newest slot, where the
    /// picture repeats it ([`Self::lead_slots`]), the newest. `None` outside the history.
    fn position(&self, at_s: f64) -> Option<usize> {
        let newest = self.newest?;
        if !at_s.is_finite() || at_s < 0.0 {
            return None;
        }
        let s = ((at_s / self.slot_s()) as u64).min(newest);
        let n = self.ring.len() as u64;
        (newest - s < n).then(|| (s % n) as usize)
    }
}
