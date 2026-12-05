//! The 3D spike count: how many spikes stand on the floor, so how close, and where a step
//! meets what bounds it — the tier's GPU budget, the history's whole slots in time, the
//! spectrograph's own rows in frequency.

use crate::axis::Range;
use crate::primitives::SkylineTier;
use crate::spectrograph::SpectrographHistory;

/// Settings › Display › 3D spike count: how many spikes stand on the floor, this machine's
/// like the quality. More is finer in frequency and time, at more GPU time; fewer stand
/// wider apart. Each step is named by its count against the normal one, so a name stays
/// true whatever step is added at either end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SpikeCount {
    X16,
    X8,
    X4,
    X2,
    #[default]
    Normal,
    Half,
    Quarter,
}

impl SpikeCount {
    pub const ALL: [SpikeCount; 7] = [
        SpikeCount::X16,
        SpikeCount::X8,
        SpikeCount::X4,
        SpikeCount::X2,
        SpikeCount::Normal,
        SpikeCount::Half,
        SpikeCount::Quarter,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SpikeCount::X16 => "16×",
            SpikeCount::X8 => "8×",
            SpikeCount::X4 => "4×",
            SpikeCount::X2 => "2×",
            SpikeCount::Normal => "normal",
            SpikeCount::Half => "½",
            SpikeCount::Quarter => "¼",
        }
    }

    /// Spikes per unit of floor along each axis, of the normal step's. A step is √2 a
    /// side, twice or half the spikes.
    pub fn density(self) -> f64 {
        use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};
        match self {
            SpikeCount::X16 => 4.0,
            SpikeCount::X8 => 2.0 * SQRT_2,
            SpikeCount::X4 => 2.0,
            SpikeCount::X2 => SQRT_2,
            SpikeCount::Normal => 1.0,
            SpikeCount::Half => FRAC_1_SQRT_2,
            SpikeCount::Quarter => 0.5,
        }
    }

    /// `d` steps fewer spikes (negative: more), held at the ends.
    pub fn step(self, d: i32) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(4) as i32;
        Self::ALL[(i + d).clamp(0, Self::ALL.len() as i32 - 1) as usize]
    }

    /// The most spikes `tier` draws. Lite and Bare are the tiers of GPUs that cannot fill
    /// Full's picture (the Pi 4 kiosk class); 4× already asks four times their budget, and
    /// past it the spikes (each a quad of vertex work and fill) would outgrow
    /// what those GPUs were measured for, so they stop there. Full is chosen only for a
    /// GPU with room to spare, and its 16× stays within every texture and draw limit
    /// ([`grid`]).
    pub fn most(tier: SkylineTier) -> Self {
        match tier {
            SkylineTier::Full => SpikeCount::X16,
            SkylineTier::Lite | SkylineTier::Bare => SpikeCount::X4,
        }
    }

    /// This step as `tier` draws it: itself, or the tier's most when more.
    pub fn on(self, tier: SkylineTier) -> Self {
        let most = Self::most(tier);
        if self.density() > most.density() {
            most
        } else {
            self
        }
    }
}

/// The grid the skyline is made of: columns, and about how many rows of history. `tier`
/// sets what the GPU can fill; `count` scales both axes alike, so the cells stay the
/// same shape and the spikes as even in depth as across. Full's 16× is 768 × 384: its ring
/// texture (columns × [`ring_rows`]; a row being whole slots, at most 768 × 576 for any
/// history up to [`crate::spectrograph::MAX_SLOTS`] slots, 768 × 451 on the spans offered)
/// stays far inside the 2048 texels a side downlevel GPUs promise, and its spikes (at most
/// 442 368 a skyline) inside the u32 instance count.
pub fn grid(tier: SkylineTier, count: SpikeCount) -> (usize, usize) {
    let (cols, rows) = match tier {
        SkylineTier::Full => (192.0, 96.0),
        SkylineTier::Lite | SkylineTier::Bare => (128.0, 48.0),
    };
    let d = count.on(tier).density();
    ((cols * d).round() as usize, (rows * d).round() as usize)
}

/// The spectrograph's rows within `lo … hi` of a history whose `rows` rows run log-evenly
/// over `rows_lo … rows_hi`: the finest columns that can differ.
pub(super) fn rows_within(rows: usize, (rows_lo, rows_hi): (f64, f64), lo: f64, hi: f64) -> usize {
    let share = (hi / lo).ln() / (rows_hi / rows_lo).ln();
    if share.is_finite() && share > 0.0 {
        ((rows as f64 * share).floor() as usize).clamp(1, rows.max(1))
    } else {
        1
    }
}

/// The spectrograph rows history `h` holds within the pane's span `freq`; `None` without
/// rows or without a span.
pub fn span_rows(h: &SpectrographHistory, freq: Range) -> Option<usize> {
    let r = h.rows()?;
    let (lo, hi) = (freq.lo.max(r.lo_hz()), freq.hi.min(r.hi_hz()));
    (lo.is_finite() && hi > lo).then(|| rows_within(r.rows(), (r.lo_hz(), r.hi_hz()), lo, hi))
}

/// Columns of the skyline at `count` on `tier` over a span holding `span_rows`
/// spectrograph rows (`None`: not known, the grid's). Up to 4× the grid's: what those steps
/// draw is the look as tuned. Past 4× a column narrower than a spectrograph row only
/// repeats its neighbour's row — the same picture at more GPU time — so the columns stop
/// at the span's rows, never fewer than 4×'s.
pub fn columns(tier: SkylineTier, count: SpikeCount, span_rows: Option<usize>) -> usize {
    let cols = grid(tier, count).0;
    let floor = grid(tier, SpikeCount::X4).0;
    match span_rows {
        Some(r) if count.on(tier).density() > SpikeCount::X4.density() => cols.min(r.max(floor)),
        _ => cols,
    }
}

/// History slots per row of the skyline: an integer, so rows are whole slots anchored on
/// absolute slot numbers and never shift as the history scrolls. One slot a row is the
/// finest the history holds.
pub fn bucket_slots(slots: usize, tier: SkylineTier, count: SpikeCount) -> usize {
    let rows = grid(tier, count).1;
    ((slots as f64 / rows as f64).round() as usize).max(1)
}

/// Rows the ring holds for `slots` slots of `k` each: those the history covers and the
/// partial one at the other end.
pub fn ring_rows(slots: usize, k: usize) -> usize {
    slots.div_ceil(k) + 1
}

/// Where a skyline is drawn, for what a step draws there: its history's slots and the
/// spectrograph rows within the pane's span (`None`: not known yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridAt {
    pub slots: usize,
    pub span_rows: Option<usize>,
}

/// The grid a step draws at a place: columns, history slots per row, ring rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub cols: usize,
    pub k: usize,
    pub rows: usize,
}

/// The grid `count` draws on `tier` at `at`.
pub fn fit(tier: SkylineTier, count: SpikeCount, at: GridAt) -> Fit {
    let k = bucket_slots(at.slots, tier, count);
    Fit {
        cols: columns(tier, count, at.span_rows),
        k,
        rows: ring_rows(at.slots, k),
    }
}

/// What keeps a step from drawing more spikes than the next step down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The tier draws this step as its most, the one named.
    Tier(SpikeCount),
    /// Here it draws the same grid as the step named, the fewest that does: no finer in
    /// time or in frequency.
    Same(SpikeCount),
    /// Finer in frequency only: rows stay `k` slots, as the step down's (1: the history's
    /// finest).
    Time { k: usize },
    /// Finer in time only: the columns are already the spectrograph's own rows within the
    /// span.
    Rows,
    /// Finer in time only: the span holds fewer spectrograph rows than 4× has columns, and
    /// the columns stay 4×'s ([`columns`]).
    FourFold,
}

/// What holds `count` back on `tier` against the next step down: the tier's limit whatever
/// the place, the others where it is drawn (`at`, `None`: no place known). `None` when it
/// draws finer in both axes, or is the fewest.
pub fn held(count: SpikeCount, tier: SkylineTier, at: Option<GridAt>) -> Option<Held> {
    let fewer = count.step(1);
    if fewer == count {
        return None;
    }
    let drawn = count.on(tier);
    if drawn != count {
        return Some(Held::Tier(drawn));
    }
    let at = at?;
    let f = fit(tier, count, at);
    let l = fit(tier, fewer, at);
    if f.cols == l.cols && f.k == l.k {
        let mut same = fewer;
        while same.step(1) != same && fit(tier, same.step(1), at) == f {
            same = same.step(1);
        }
        Some(Held::Same(same))
    } else if f.k == l.k {
        Some(Held::Time { k: f.k })
    } else if f.cols == l.cols {
        let four = grid(tier, SpikeCount::X4).0;
        Some(if at.span_rows.is_some_and(|r| r < four) {
            Held::FourFold
        } else {
            Held::Rows
        })
    } else {
        None
    }
}
