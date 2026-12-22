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
//!
//! A column shows the highest thing in it, so a tone's reading is drawn only where nothing
//! else in its column stands higher: another tone there keeps the column at its own
//! unsmoothed level (of a multi-resolution column at least the other tone's), and the frame says so ([`LouderBin`]). The reading is not compared with
//! the tone's own bins. Without noise none of them exceeds it (a window's transform is
//! highest at its centre: 0 dB for Hann and Blackman-Harris, 0.0044 dB of ripple for the
//! flat-top), and all their power is in the lobe's sum; but noise rides on one bin and on
//! the sum by different amounts, up to a few tenths of a dB on a tone 20 dB above it, and
//! drawing the larger would lift a lone tone off the level the plate prints.

use ac2_core::grid::LogGrid;
use ac2_core::harmonics::harmonic_lobe;
use ac2_core::multires::MultiResLadder;
use ac2_core::window::Window;
use ac2_proto::GridDef;
use ac2_proto::frame::{HarmonicReading, LouderBin, SpecBand, SpecHarmonics, SpecMeta};
use ac2_proto::model::{CapturedTone, FreqRange, SpecLevel, SpectrumConfig};
use ac2_proto::units::Hz;

use super::{Engine, Fixed, Multi, Spectrum};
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
    /// What stands higher in its column, which then shows that and not `db`.
    pub louder: Option<FreqRange>,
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
    let louder = |order: u32| {
        let b = h.louder.iter().find(|b| u32::from(b.order) == order)?;
        Some(b.at)
    };
    match &h.reading {
        HarmonicReading::Read {
            fundamental,
            harmonics,
            ..
        } => std::iter::once(ToneLine {
            order: 1,
            hz: f0,
            db: tone_axis.then_some(*fundamental),
            louder: louder(1),
        })
        .chain(harmonics.iter().filter(|k| k.resolved).map(|k| ToneLine {
            order: u32::from(k.order),
            hz: f0 * f64::from(k.order),
            db: tone_axis.then_some(fundamental + k.level.0),
            louder: louder(u32::from(k.order)),
        }))
        .collect(),
        HarmonicReading::Settling | HarmonicReading::Unreadable { .. } => vec![ToneLine {
            order: 1,
            hz: f0,
            db: None,
            louder: None,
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
                louder: l.louder,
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

/// Each read tone of `lines` drawn at its level in the column `column` gives it, or, where
/// something louder shares that column, the column at its unsmoothed level in `raw`.
pub(super) fn draw_lines(
    levels: &mut [f32],
    raw: &[f32],
    lines: &[ToneLine],
    column: impl Fn(f64) -> Option<usize>,
) {
    for l in lines {
        if let (Some(db), Some(c)) = (l.db, column(l.hz))
            && let (Some(v), Some(raw)) = (levels.get_mut(c), raw.get(c))
        {
            *v = match l.louder {
                Some(_) => v.max(*raw),
                None => db as f32,
            };
        }
    }
}

impl Spectrum {
    /// The tones `h` reads whose display column holds something louder; none on a density
    /// axis. The column of a multi-resolution spectrum that does is raised in its `power` to
    /// what was found: the shorter windows it blends do not part two tones the longest does,
    /// and at a null of their beat read less than either.
    pub(super) fn louder(&mut self, h: &SpecHarmonics) -> Vec<LouderBin> {
        let window = conv::window(self.cfg.window);
        let (fs, n) = (self.fs(), self.engine.finest().config().n);
        let mut louder = Vec::new();
        for l in tone_lines(Some(h), self.cfg.level) {
            let Some(db) = l.db else { continue };
            let level = 10f64.powf(db / 10.0);
            let at = match &mut self.engine {
                Engine::Fixed(e) => louder_bin(e, l.hz, level, fs, n, window),
                Engine::Multi(e) => louder_column(e, l.hz, level, window).map(|(c, p)| {
                    if let Some(column) = e.power.get_mut(c) {
                        *column = column.max(p);
                    }
                    let (lo, hi) = e.grid.edges(c);
                    FreqRange {
                        lo_hz: Hz(lo),
                        hi_hz: Hz(hi),
                    }
                }),
            };
            if let (Some(at), Ok(order)) = (at, u8::try_from(l.order)) {
                louder.push(LouderBin { order, at });
            }
        }
        louder
    }
}

/// The highest bin in the display column of the tone at `hz`, when it stands above the
/// tone's `level` (power) and is not the tone's own.
fn louder_bin(
    e: &Fixed,
    hz: f64,
    level: f64,
    fs: f64,
    n: usize,
    window: Window,
) -> Option<FreqRange> {
    let c = bin_column(&e.edges, hz)?;
    let bins = *e.first_bin.get(c)? as usize..*e.first_bin.get(c + 1)? as usize;
    let bins = bins.filter_map(|k| Some((k, *e.power.get(k)?)));
    let (k, p) = highest_other(bins, hz * n as f64 / fs, n, window)?;
    let edge = |b: f64| Hz(b * fs / n as f64);
    (p > level).then(|| FreqRange {
        lo_hz: edge(k as f64 - 0.5),
        hi_hz: edge(k as f64 + 0.5),
    })
}

/// The highest of `bins` (of an `n`-point FFT, each with its power) that is not one of the
/// own bins of a tone centred on bin `centre`: those where the window's transform centred
/// on the tone is within half its peak power. A single other tone whose highest bin is one
/// of these lies within the lobe that was summed, so the tone's level is not below it.
fn highest_other(
    bins: impl Iterator<Item = (usize, f64)>,
    centre: f64,
    n: usize,
    window: Window,
) -> Option<(usize, f64)> {
    let half = 0.5 * window.transform_power(0.0, n);
    bins.filter(|(k, p)| p.is_finite() && window.transform_power(*k as f64 - centre, n) < half)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Bins on each side of a tone's lobe whose median is the noise beside it: enough for a
/// median to ignore a line, few enough to stay local.
const NOISE_BINS: usize = 8;

/// How many times the RMS of the noise beside a tone a bin must stand over the tone's
/// amplitude to be another tone. The highest of the hundred bins a column at 10 kHz holds
/// has 2.1 times it on noise alone, and one bin in 10^4 has 3: on an input the tone has not
/// arrived at, noise is not called louder than the noise read as the tone.
const NOISE_REACH: f64 = 3.0;

/// The display column of the tone at `hz` of a multi-resolution spectrum and the power of
/// its highest bin that is not the tone's own, when that stands above the tone's `level`
/// (power) by more than noise explains. The bins are those of the longest FFT, which the
/// tone was read from: the column's own value blends shorter windows, which run ahead of
/// that reading whenever the tone's level moves and ripple differently between bins, so a
/// lone tone's column stands above its reading as readily as below it.
fn louder_column(e: &Multi, hz: f64, level: f64, window: Window) -> Option<(usize, f64)> {
    let longest = e.analyzer.longest();
    let (fs, n) = (longest.config().fs, longest.config().n);
    let folded = longest.average()?.folded();
    let bin = |f: f64| f * n as f64 / fs;
    let c = log_column(&e.grid, hz)?;
    let (lo, hi) = e.grid.edges(c);
    // The bins whose centre the column covers. A column narrower than a bin may cover none:
    // the bin under it is then the tone's own.
    let column = bin(lo).ceil() as usize..bin(hi).ceil() as usize;
    let half = window.lobe_half_width() as f64;
    let (below, above) = (
        (bin(hz) - half).floor().max(0.0) as usize,
        (bin(hz) + half).ceil() as usize,
    );
    let first = below.saturating_sub(NOISE_BINS).min(column.start);
    let end = (above + NOISE_BINS).max(column.end);
    let tone = longest.tone_power_factor();
    let bins: Vec<(usize, f64)> = folded
        .iter()
        .zip(e.analyzer.longest_gain())
        .map(|(f, g)| f * g * tone)
        .enumerate()
        .take(end)
        .skip(first)
        .collect();
    let within = |r: std::ops::Range<usize>| {
        let bins = bins.iter().copied();
        bins.filter(move |(k, _)| r.contains(k))
    };
    let median = |r| {
        let mut v: Vec<f64> = within(r).map(|(_, p)| p).collect();
        v.sort_unstable_by(f64::total_cmp);
        v.get(v.len() / 2).copied()
    };
    // Another tone's skirt lifts the side it is on, never both alike: the lower is the noise.
    let noise = median(below.saturating_sub(NOISE_BINS)..below)
        .into_iter()
        .chain(median(above..above + NOISE_BINS))
        .min_by(f64::total_cmp)
        .unwrap_or(0.0);
    let reach = level.sqrt() + NOISE_REACH * noise.sqrt();
    let (_, p) = highest_other(within(column), bin(hz), n, window)?;
    (p > reach * reach).then_some((c, p))
}
