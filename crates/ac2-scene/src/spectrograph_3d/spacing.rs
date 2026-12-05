//! Spike spacing: how close the spikes stand, and where a step meets what bounds it — the
//! tier's GPU budget, the history's whole slots in time, the spectrograph's own rows in
//! frequency.

use crate::axis::Range;
use crate::primitives::SkylineTier;
use crate::spectrograph::SpectrographHistory;

/// Settings › Display › 3D spike spacing: how close the spikes stand, this machine's like
/// the quality. Tighter is more spikes on the same floor, finer in frequency and time, at
/// more GPU time; looser is fewer and wider apart. Each step is named by its spike count
/// against the normal one, so a name stays true whatever step is added at either end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SpikeSpacing {
    X16,
    X8,
    X4,
    X2,
    #[default]
    Normal,
    Half,
    Quarter,
}

impl SpikeSpacing {
    pub const ALL: [SpikeSpacing; 7] = [
        SpikeSpacing::X16,
        SpikeSpacing::X8,
        SpikeSpacing::X4,
        SpikeSpacing::X2,
        SpikeSpacing::Normal,
        SpikeSpacing::Half,
        SpikeSpacing::Quarter,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SpikeSpacing::X16 => "16×",
            SpikeSpacing::X8 => "8×",
            SpikeSpacing::X4 => "4×",
            SpikeSpacing::X2 => "2×",
            SpikeSpacing::Normal => "normal",
            SpikeSpacing::Half => "½",
            SpikeSpacing::Quarter => "¼",
        }
    }

    /// Spikes per unit of floor along each axis, of the normal step's. A step is √2 a
    /// side, twice or half the spikes.
    pub fn density(self) -> f64 {
        use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};
        match self {
            SpikeSpacing::X16 => 4.0,
            SpikeSpacing::X8 => 2.0 * SQRT_2,
            SpikeSpacing::X4 => 2.0,
            SpikeSpacing::X2 => SQRT_2,
            SpikeSpacing::Normal => 1.0,
            SpikeSpacing::Half => FRAC_1_SQRT_2,
            SpikeSpacing::Quarter => 0.5,
        }
    }

    /// `d` steps looser (negative: tighter), held at the ends.
    pub fn step(self, d: i32) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(4) as i32;
        Self::ALL[(i + d).clamp(0, Self::ALL.len() as i32 - 1) as usize]
    }

    /// The tightest step `tier` draws. Lite and Bare are the tiers of GPUs that cannot fill
    /// Full's picture (the Pi 4 kiosk class); 4× already asks four times their budget, and
    /// past it the spike count (each spike a quad of vertex work and fill) would outgrow
    /// what those GPUs were measured for, so they stop there. Full is chosen only for a
    /// GPU with room to spare, and its 16× stays within every texture and draw limit
    /// ([`grid`]).
    pub fn tightest(tier: SkylineTier) -> Self {
        match tier {
            SkylineTier::Full => SpikeSpacing::X16,
            SkylineTier::Lite | SkylineTier::Bare => SpikeSpacing::X4,
        }
    }

    /// This step as `tier` draws it: itself, or the tier's tightest when tighter.
    pub fn on(self, tier: SkylineTier) -> Self {
        let most = Self::tightest(tier);
        if self.density() > most.density() {
            most
        } else {
            self
        }
    }
}

/// The grid the skyline is made of: columns, and about how many rows of history. `tier`
/// sets what the GPU can fill; `spacing` scales both axes alike, so the cells stay the
/// same shape and the spikes as even in depth as across. Full's 16× is 768 × 384: its ring
/// texture (columns × [`ring_rows`], at most 768 × 577 as a row is a whole slot) stays far
/// inside the 2048 texels a side downlevel GPUs promise, and its spikes (under 450 000 a
/// skyline) inside the u32 instance count.
pub fn grid(tier: SkylineTier, spacing: SpikeSpacing) -> (usize, usize) {
    let (cols, rows) = match tier {
        SkylineTier::Full => (192.0, 96.0),
        SkylineTier::Lite | SkylineTier::Bare => (128.0, 48.0),
    };
    let d = spacing.on(tier).density();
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

/// Columns of the skyline at `spacing` on `tier` over a span holding `span_rows`
/// spectrograph rows (`None`: not known, the grid's). Up to 4× the grid's: what those steps
/// draw is the look as tuned. Past 4× a column narrower than a spectrograph row only
/// repeats its neighbour's row — the same picture at more GPU time — so the columns stop
/// at the span's rows, never fewer than 4×'s.
pub fn columns(tier: SkylineTier, spacing: SpikeSpacing, span_rows: Option<usize>) -> usize {
    let cols = grid(tier, spacing).0;
    let floor = grid(tier, SpikeSpacing::X4).0;
    match span_rows {
        Some(r) if spacing.on(tier).density() > SpikeSpacing::X4.density() => {
            cols.min(r.max(floor))
        }
        _ => cols,
    }
}

/// History slots per row of the skyline: an integer, so rows are whole slots anchored on
/// absolute slot numbers and never shift as the history scrolls. One slot a row is the
/// finest the history holds.
pub fn bucket_slots(slots: usize, tier: SkylineTier, spacing: SpikeSpacing) -> usize {
    let rows = grid(tier, spacing).1;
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

/// The grid `spacing` draws on `tier` at `at`.
pub fn fit(tier: SkylineTier, spacing: SpikeSpacing, at: GridAt) -> Fit {
    let k = bucket_slots(at.slots, tier, spacing);
    Fit {
        cols: columns(tier, spacing, at.span_rows),
        k,
        rows: ring_rows(at.slots, k),
    }
}

/// What keeps a step from drawing tighter than the next looser one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The tier draws this step as its tightest, the one named.
    Tier(SpikeSpacing),
    /// Here it draws the same grid as the step named, the loosest that does: no finer in
    /// time or in frequency.
    Same(SpikeSpacing),
    /// Finer in frequency only: rows stay `k` slots, as the looser step's (1: the history's
    /// finest).
    Time { k: usize },
    /// Finer in time only: the columns are already the spectrograph's own rows.
    Frequency,
}

/// What holds `spacing` back on `tier` against the next looser step: the tier's limit
/// whatever the place, the others where it is drawn (`at`, `None`: no place known). `None`
/// when it draws tighter in both axes, or is the loosest.
pub fn held(spacing: SpikeSpacing, tier: SkylineTier, at: Option<GridAt>) -> Option<Held> {
    let looser = spacing.step(1);
    if looser == spacing {
        return None;
    }
    let drawn = spacing.on(tier);
    if drawn != spacing {
        return Some(Held::Tier(drawn));
    }
    let at = at?;
    let f = fit(tier, spacing, at);
    let l = fit(tier, looser, at);
    if f.cols == l.cols && f.k == l.k {
        let mut same = looser;
        while same.step(1) != same && fit(tier, same.step(1), at) == f {
            same = same.step(1);
        }
        Some(Held::Same(same))
    } else if f.k == l.k {
        Some(Held::Time { k: f.k })
    } else if f.cols == l.cols {
        Some(Held::Frequency)
    } else {
        None
    }
}
