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
//! A tone's column never states less than was measured by more than [`MARGIN_DB`]: its reading
//! is drawn, under its name, only where its column's unsmoothed level is at most that much
//! above it. Any higher and the column shows what was measured, and the frame says the
//! tone is not what is drawn there ([`LouderBin`]). The margin is for what a lone tone's own
//! column can stand above its reading: the flat-top's ripple (0.0044 dB), noise that rides on
//! one bin and on the lobe's sum by different amounts, and the shorter windows of a
//! multi-resolution column, which run ahead of the longest, the tone's, while its level moves.

use ac2_core::grid::LogGrid;
use ac2_core::harmonics::harmonic_lobe;
use ac2_core::multires::MultiResLadder;
use ac2_core::window::Window;
use ac2_proto::GridDef;
use ac2_proto::frame::{
    HarmonicReading, HarmonicUnreadable, LouderBin, SpecBand, SpecHarmonics, SpecMeta,
};
use ac2_proto::model::{CapturedTone, FreqRange, SpecLevel, SpectrumConfig};
use ac2_proto::units::Hz;

use super::{Engine, Fixed, Multi, Sine, Spectrum};
use crate::conv;

/// How far a column's measured level may stand above the tone's reading drawn in it, dB, and
/// the reading above what a tone between two bins would leave in the column.
pub(super) const MARGIN_DB: f64 = 1.0;

/// A tone of the sine on the live curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ToneLine {
    /// 1: the fundamental.
    pub order: u32,
    pub hz: f64,
    /// The level the reading gives it in the frame's scale; `None` on a density axis (a
    /// tone has no density), before the sine is read and where another tone shares its lobe.
    pub db: Option<f64>,
    /// What was measured above it in its column, which then shows that and not `db`.
    pub louder: Option<FreqRange>,
}

/// The tones of `h` that are kept out of the smoothing: the fundamental whenever the sine
/// fires at the spectrum (its lobe is a tone whether read yet or not), and each harmonic
/// the reading resolved or found another tone at. An unresolved harmonic is under the floor
/// around it and is floor.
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
        .chain(
            harmonics
                .iter()
                .filter(|k| k.resolved || k.other_tone)
                .map(|k| ToneLine {
                    order: u32::from(k.order),
                    hz: f0 * f64::from(k.order),
                    db: (tone_axis && k.resolved).then_some(fundamental + k.level.0),
                    louder: louder(u32::from(k.order)),
                }),
        )
        .collect(),
        // No sine stands out of the noise there: its lobe is floor.
        HarmonicReading::Unreadable {
            reason: HarmonicUnreadable::NoFundamental,
        } => Vec::new(),
        HarmonicReading::Settling | HarmonicReading::Unreadable { .. } => vec![ToneLine {
            order: 1,
            hz: f0,
            db: None,
            louder: louder(1),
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

/// The centres of the log columns, `ppo` to the octave, that a lobe reaching `half` Hz either
/// side of `hz` lies in: a column takes what lies between its edges, so one whose centre is
/// clear of the lobe holds a part of the tone where its edge is not.
fn lobe_centres(hz: f64, half: f64, ppo: u32) -> (f64, f64) {
    let edge = (0.5 / f64::from(ppo)).exp2();
    ((hz - half) / edge, (hz + half) * edge)
}

/// `keep` (one per column of `grid`) true except on the columns a main lobe of `lines` lies
/// in: half a lobe either side of the tone at the bin spacing of the coarsest band behind its
/// column.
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
        let (lo, hi) = lobe_centres(l.hz, half, grid.ppo);
        for (i, k) in keep.iter_mut().enumerate() {
            if (lo..hi).contains(&grid.frequency(i)) {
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
                (GridDef::Log { ppo, .. }, Some(b)) => {
                    let half = window.lobe_half_width() as f64 * cell_hz(&b.bands, l.hz)?;
                    lobe_centres(l.hz, half, *ppo)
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
/// that column measured higher or the tone cannot be read, the column at its unsmoothed level
/// in `raw`.
pub(super) fn draw_lines(
    levels: &mut [f32],
    raw: &[f32],
    lines: &[ToneLine],
    column: impl Fn(f64) -> Option<usize>,
) {
    for l in lines {
        let Some(c) = column(l.hz) else { continue };
        let drawn = match (l.louder, l.db) {
            (Some(_), _) => raw.get(c).copied(),
            (None, db) => db.map(|db| db as f32),
        };
        if let (Some(v), Some(drawn)) = (levels.get_mut(c), drawn) {
            *v = drawn;
        }
    }
}

impl Spectrum {
    /// The tones `h` reads whose display column measured more than [`MARGIN_DB`] above them,
    /// and those not read for what else stands there; none on a density axis. Such a column of a
    /// multi-resolution spectrum is raised in its `power` to what was measured
    /// ([`measured_column`]).
    pub(super) fn louder(&mut self, h: &SpecHarmonics) -> Vec<LouderBin> {
        let (fs, n) = (self.fs(), self.engine.finest().config().n);
        let mut louder = Vec::new();
        let settling = self.sine.as_ref().is_none_or(Sine::harmonics_settling);
        if self.cfg.level != SpecLevel::Tone || settling {
            return louder;
        }
        let now = self.sine.as_ref().map_or(0, Sine::since);
        for l in tone_lines(Some(h), self.cfg.level) {
            // `p` is what was measured in the column: held, so that a column at the margin
            // does not lose and find its tone's name from frame to frame.
            let mut above = |p: f64| {
                // Not read: something else stands there, and is shown as measured.
                let Some(db) = l.db else { return true };
                let over = 10.0 * p.log10() - db;
                self.sine.as_mut().map_or(over > MARGIN_DB, |s| {
                    s.doubts.louder(now, l.order, over, MARGIN_DB)
                })
            };
            let at = match &mut self.engine {
                Engine::Fixed(e) => measured_bin(e, l.hz, fs / n as f64)
                    .filter(|(_, p)| above(*p))
                    .map(|(k, _)| {
                        let edge = |b: f64| b * fs / n as f64;
                        (edge(k as f64 - 0.5), edge(k as f64 + 0.5))
                    }),
                Engine::Multi(e) => {
                    measured_column(e, l.hz)
                        .filter(|(_, p)| above(*p))
                        .map(|(c, p)| {
                            e.power[c] = p;
                            e.grid.edges(c)
                        })
                }
            };
            if let (Some((lo, hi)), Ok(order)) = (at, u8::try_from(l.order)) {
                let at = FreqRange {
                    lo_hz: Hz(lo),
                    hi_hz: Hz(hi),
                };
                louder.push(LouderBin { order, at });
            }
        }
        louder
    }
}

/// How far the reading `read_db` of the tone at `hz` stands above what its display column and
/// the bin nearest it measured, past the most `window` can lose between two bins, dB: a lone
/// tone's never does but for the noise. 0 where neither has a level.
pub(super) fn missing_db(engine: &Engine, window: Window, hz: f64, read_db: f64) -> f64 {
    let measured = match engine {
        Engine::Fixed(e) => {
            let c = e.analyzer.config();
            measured_bin(e, hz, c.fs / c.n as f64).map(|(_, p)| p)
        }
        // A column narrower than a bin may hold no bin's centre, or its neighbour's.
        Engine::Multi(e) => measured_column(e, hz).map(|(_, p)| {
            let longest = e.analyzer.longest();
            let own = (hz * longest.config().n as f64 / longest.config().fs).round() as usize;
            let power = longest.average().and_then(|s| s.folded().get(own).copied());
            let gain = e.analyzer.longest_gain().nth(own);
            power
                .zip(gain)
                .map_or(p, |(f, g)| p.max(f * g * longest.tone_power_factor()))
        }),
    };
    measured.map_or(0.0, |p| {
        read_db - 10.0 * p.log10() - window.max_scalloping_loss_db()
    })
}

/// The highest bin, with its power, in the display column of the tone at `hz`. The bin nearest
/// the tone counts too where its centre is in the next column: a capture, which keeps every
/// bin, draws the tone there.
fn measured_bin(e: &Fixed, hz: f64, bin_hz: f64) -> Option<(usize, f64)> {
    let c = bin_column(&e.edges, hz)?;
    let own = (hz / bin_hz).round() as usize;
    let column = *e.first_bin.get(c)? as usize..*e.first_bin.get(c + 1)? as usize;
    (column.start.min(own)..column.end.max(own + 1))
        .filter_map(|k| Some((k, *e.power.get(k)?)))
        .filter(|(_, p)| p.is_finite())
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// The display column of the tone at `hz` of a multi-resolution spectrum and the power
/// measured in it: the higher of its own and of the longest FFT's highest bin whose centre
/// it covers. The shorter windows a column blends do not part two tones the longest does, and
/// at a null of their beat read less than either.
fn measured_column(e: &Multi, hz: f64) -> Option<(usize, f64)> {
    let longest = e.analyzer.longest();
    let bin_hz = longest.config().fs / longest.config().n as f64;
    let c = log_column(&e.grid, hz)?;
    let (lo, hi) = e.grid.edges(c);
    let (first, end) = ((lo / bin_hz).ceil() as usize, (hi / bin_hz).ceil() as usize);
    let tone = longest.tone_power_factor();
    let highest = longest
        .average()?
        .folded()
        .iter()
        .zip(e.analyzer.longest_gain())
        .take(end)
        .skip(first)
        .map(|(f, g)| f * g * tone)
        .fold(*e.power.get(c)?, f64::max);
    Some((c, highest))
}
