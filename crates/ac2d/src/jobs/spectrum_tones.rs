//! The generator's sine and its harmonics on the live curve.
//!
//! A tone's level does not depend on the bin width, a noise's per bin does, and the display
//! smoothing is a power average that suits only the noise: averaged over a 1/6-octave
//! kernel, a sine at 1 kHz on a 65 536-point FFT falls by over 15 dB, on an axis that still
//! reads tone level. So the main lobe of the fundamental and of each resolved harmonic is
//! kept out of the smoothing (its bins are gaps to the kernel and pass through as measured),
//! and, on a tone-level axis, the column holding each tone's frequency is drawn at the
//! level the harmonics reading gives it: the main-lobe sum, which corrects the window's
//! scallop between bins (up to 1.4 dB with Hann) that the highest bin keeps. The curve's
//! peak at a tone is then the number the plate prints, smoothed or not; the floor between
//! the tones is smoothed as set.

use ac2_core::grid::LogGrid;
use ac2_core::harmonics::harmonic_lobe;
use ac2_core::multires::MultiResLadder;
use ac2_core::window::Window;
use ac2_proto::GridDef;
use ac2_proto::frame::{HarmonicReading, SpecBand, SpecHarmonics, SpecMeta};
use ac2_proto::model::{CapturedTone, FreqRange, SpecLevel, SpectrumConfig};
use ac2_proto::units::Hz;

use crate::conv;

/// A tone of the sine on the live curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ToneLine {
    /// 1: the fundamental.
    pub order: u32,
    pub hz: f64,
    /// The level the reading gives it in the frame's scale; `None` on a density axis (a
    /// tone has no density) or before the sine is read.
    pub db: Option<f64>,
}

/// The tones of `h` that are kept out of the smoothing: the fundamental whenever the sine
/// fires at the spectrum (its lobe is a tone whether read yet or not), and each harmonic
/// the reading resolved. An unresolved harmonic is under the floor around it and is floor.
pub(super) fn tone_lines(h: Option<&SpecHarmonics>, level: SpecLevel) -> Vec<ToneLine> {
    let Some(h) = h else {
        return Vec::new();
    };
    let f0 = h.f0.0;
    let tone_axis = level == SpecLevel::Tone;
    match &h.reading {
        HarmonicReading::Read {
            fundamental,
            harmonics,
            ..
        } => std::iter::once(ToneLine {
            order: 1,
            hz: f0,
            db: tone_axis.then_some(*fundamental),
        })
        .chain(harmonics.iter().filter(|k| k.resolved).map(|k| ToneLine {
            order: u32::from(k.order),
            hz: f0 * f64::from(k.order),
            db: tone_axis.then_some(fundamental + k.level.0),
        }))
        .collect(),
        HarmonicReading::Settling | HarmonicReading::Unreadable { .. } => vec![ToneLine {
            order: 1,
            hz: f0,
            db: None,
        }],
    }
}

/// `keep` (one per bin of an `n`-point FFT at `fs`, `bins` long) true except on the main
/// lobes of `lines`, as the harmonics reading sums them.
pub(super) fn keep_off_lobes(
    keep: &mut Vec<bool>,
    bins: usize,
    lines: &[ToneLine],
    f0: f64,
    fs: f64,
    n: usize,
    window: Window,
) {
    keep.clear();
    keep.resize(bins, true);
    for l in lines {
        if let Some(lobe) = harmonic_lobe(f0, l.order, fs, n, window) {
            let (lo, hi) = (*lobe.start(), (*lobe.end() + 1).min(bins));
            if lo < hi {
                keep[lo..hi].fill(false);
            }
        }
    }
}

/// `keep` (one per column of `grid`) true except on the columns within a main lobe of
/// `lines`: half a lobe either side of the tone at the bin spacing of the coarsest band
/// behind its column.
pub(super) fn keep_off_lobe_columns(
    keep: &mut Vec<bool>,
    grid: &LogGrid,
    ladder: &MultiResLadder,
    lines: &[ToneLine],
    window: Window,
) {
    keep.clear();
    keep.resize(grid.len(), true);
    for l in lines {
        let half = window.lobe_half_width() as f64 * ladder.cell_hz(l.hz);
        for (i, k) in keep.iter_mut().enumerate() {
            if (grid.frequency(i) - l.hz).abs() < half {
                *k = false;
            }
        }
    }
}

/// The tones of a capture (`meta`, of a spectrum `cfg` on `grid`) with the columns the live
/// curve keeps out of its smoothing for each, as frequencies: a stored trace is smoothed
/// where no FFT or window is at hand. A tone whose lobe reaches below DC has none.
pub(crate) fn captured_tones(
    meta: &SpecMeta,
    cfg: &SpectrumConfig,
    grid: &GridDef,
) -> Vec<CapturedTone> {
    let h = meta.harmonics.as_deref();
    let window = conv::window(cfg.window);
    let f0 = h.map_or(0.0, |h| h.f0.0);
    tone_lines(h, cfg.level)
        .into_iter()
        .filter_map(|l| {
            let (lo, hi) = match (grid, &meta.bands) {
                (GridDef::Linear { fs, n }, _) => {
                    let lobe = harmonic_lobe(f0, l.order, fs.0, *n as usize, window)?;
                    let df = fs.0 / f64::from(*n);
                    (
                        (*lobe.start() as f64 - 0.5) * df,
                        (*lobe.end() as f64 + 0.5) * df,
                    )
                }
                (_, Some(b)) => {
                    let half = window.lobe_half_width() as f64 * cell_hz(&b.bands, l.hz)?;
                    (l.hz - half, l.hz + half)
                }
                _ => return None,
            };
            Some(CapturedTone {
                order: u8::try_from(l.order).ok()?,
                freq: Hz(l.hz),
                level: l.db,
                lobe: FreqRange {
                    lo_hz: Hz(lo.max(0.0)),
                    hi_hz: Hz(hi),
                },
            })
        })
        .collect()
}

/// The bin width of the coarsest of `bands` (longest window first) behind a column at `f`,
/// as [`MultiResLadder::cell_hz`]: between two bands' own frequencies the shorter window's.
fn cell_hz(bands: &[SpecBand], f: f64) -> Option<f64> {
    let i = bands.partition_point(|b| b.sole.0 < f);
    let b = bands.get(i).or(bands.last())?;
    Some(1.0 / b.window.0)
}

/// The display column of a log-bins grid (`edges`: each column's lower edge, then the
/// last's upper) whose band holds `hz`: the column a client finds there.
pub(super) fn bin_column(edges: &[f64], hz: f64) -> Option<usize> {
    let i = edges.partition_point(|e| *e <= hz).checked_sub(1)?;
    (i + 1 < edges.len()).then_some(i)
}

/// The column of `grid` nearest `hz` on a log scale (its band holds `hz`).
pub(super) fn log_column(grid: &LogGrid, hz: f64) -> Option<usize> {
    if !(hz.is_finite() && hz > 0.0) {
        return None;
    }
    let k = (f64::from(grid.ppo) * (hz / 1000.0).log2()).round() as i64;
    let i = k - i64::from(grid.k_min);
    (0..grid.len() as i64).contains(&i).then_some(i as usize)
}

/// Each read tone of `lines` drawn at its level in the column `column` gives it.
pub(super) fn draw_lines(
    levels: &mut [f32],
    lines: &[ToneLine],
    column: impl Fn(f64) -> Option<usize>,
) {
    for l in lines {
        if let (Some(db), Some(c)) = (l.db, column(l.hz))
            && let Some(v) = levels.get_mut(c)
        {
            *v = db as f32;
        }
    }
}
