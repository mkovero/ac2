//! Mic curves applied to stored traces after capture (`docs/design/q7-calibration.md` §9).
//!
//! The curve is a display edit, like smoothing: the stored columns stay as measured, and
//! the correction (the curve normalised to 0 dB at `f_norm`) is subtracted from the
//! magnitude when the trace is served, at the same places the live jobs subtract it — per
//! log-grid column for transfer and sweep traces, per bin for spectra, as the band power
//! average for RTA bands. Phase and coherence are never touched (decision 7c).

use ac2_core::ir_view::FLOOR_DB;
pub use ac2_core::mic_curve::Correction;
use ac2_core::mic_curve::MicCurve;
use ac2_proto::GridDef;
use ac2_proto::model::{
    BandFraction, CrosstalkCurve, DistortionCurve, MicState, SweepData, TraceKind, TraceMeta,
    TraceMicCurve,
};

use crate::columns::StoredTrace;

/// Why a mic curve cannot be applied to (or removed from) a trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicCurveError {
    /// Targets are specified curves, not measured through a mic.
    Target,
    /// The trace's columns carry a curve from its capture already.
    InColumns {
        /// That curve's name.
        curve: String,
    },
    /// Locked traces keep their curve.
    Locked,
}

impl std::fmt::Display for MicCurveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Target => {
                f.write_str("a target is a specified curve; mic curves apply to measured traces")
            }
            Self::InColumns { curve } => write!(
                f,
                "captured with mic curve {curve:?} applied: it is in the columns already, \
                 a second curve would correct twice"
            ),
            Self::Locked => f.write_str("the trace is locked; unlock it to change its curve"),
        }
    }
}

impl std::error::Error for MicCurveError {}

/// Whether the mic curve of `meta` may change.
pub fn check(meta: &TraceMeta) -> Result<(), MicCurveError> {
    may_change(meta, meta.mic.as_ref())
}

/// Whether the mic curve of `x`, a crosstalk input of `meta`, may change: its own columns
/// may carry one already, whatever the measurement input's do.
pub fn check_undriven(meta: &TraceMeta, x: &CrosstalkCurve) -> Result<(), MicCurveError> {
    may_change(meta, x.mic.as_ref())
}

fn may_change(meta: &TraceMeta, mic: Option<&MicState>) -> Result<(), MicCurveError> {
    if meta.kind == TraceKind::Target {
        return Err(MicCurveError::Target);
    }
    if let Some(curve) = mic.and_then(|m| m.curve.as_ref()) {
        return Err(MicCurveError::InColumns {
            curve: curve.label.clone(),
        });
    }
    if meta.edit.locked {
        return Err(MicCurveError::Locked);
    }
    Ok(())
}

/// The correction of the curve through `points` (Hz, dB), normalised to 0 dB at `f_norm`.
pub fn correction(points: &[[f64; 2]], f_norm: f64) -> Result<Correction, String> {
    let pts: Vec<(f64, f64)> = points.iter().map(|p| (p[0], p[1])).collect();
    MicCurve::from_points(&pts)
        .map(|c| c.normalised(f_norm))
        .map_err(|e| e.to_string())
}

/// The curve's points (Hz, dB), as a session stores them.
pub fn points(k: &Correction) -> Vec<[f64; 2]> {
    let c = k.curve();
    c.freqs()
        .iter()
        .zip(c.gains())
        .map(|(f, g)| [*f, *g])
        .collect()
}

fn core_fraction(f: BandFraction) -> ac2_core::rta::BandFraction {
    use ac2_core::rta::BandFraction as C;
    match f {
        BandFraction::Octave => C::Octave,
        BandFraction::Third => C::Third,
        BandFraction::Sixth => C::Sixth,
        BandFraction::Twelfth => C::Twelfth,
        BandFraction::TwentyFourth => C::TwentyFourth,
    }
}

/// dB the correction subtracts in each column of `grid`: at the column frequency on log
/// and linear grids; on IEC bands the power average over the band, which is what a band
/// power of pink noise through the mic needs and what the live RTA subtracts.
pub fn column_db(grid: &GridDef, k: &Correction) -> Vec<f64> {
    match grid {
        GridDef::IecBands { fraction, centres } => centres
            .iter()
            .map(|c| {
                let (lo, hi) = core_fraction(*fraction).edges(c.0);
                k.band_db(lo, hi)
            })
            .collect(),
        _ => grid.centres().iter().map(|f| k.db(*f)).collect(),
    }
}

/// Subtracts the correction from `mag_db` (on `grid`); gaps stay gaps.
pub fn correct(grid: &GridDef, mag_db: &mut [f32], k: &Correction) {
    for (v, d) in mag_db.iter_mut().zip(column_db(grid, k)) {
        *v = (f64::from(*v) - d) as f32;
    }
}

/// A sweep's distortion through a corrected mic. Order `n` at fundamental `f` is the
/// ratio of what the mic picked up at `n·f` to what it picked up at `f`, so its true
/// level is the measured one − (c(n·f) − c(f)); the floor (noise around `n·f`, re the
/// same fundamental) shifts the same way. THD is re-summed from the corrected orders as
/// the analysis sums them: the power sum of the orders measured in that column. Crosstalk at
/// `f` is an undriven input's level re what the mic picked up at `f`, so it reads c(f)
/// higher; the undriven input's own curve is no part of `k` ([`correct_undriven`]).
pub fn correct_sweep(grid: &GridDef, s: &SweepData, k: &Correction) -> SweepData {
    let f = grid.centres();
    let mut out = s.clone();
    for h in &mut out.harmonics {
        let n = f64::from(h.order);
        for (i, fi) in f.iter().enumerate() {
            let d = k.db(n * fi) - k.db(*fi);
            for v in [h.curve.level_db.get_mut(i), h.curve.floor_db.get_mut(i)]
                .into_iter()
                .flatten()
            {
                *v = (f64::from(*v) - d) as f32;
            }
        }
    }
    resum_thd(&mut out);
    for x in &mut out.crosstalk {
        shift_crosstalk(&f, &mut x.curve, |fi| k.db(fi));
    }
    out
}

/// Each crosstalk curve through its undriven input's own mic, whose correction is `mics` at
/// its place: the level that input picked up at `f`, and its noise, were c(f) lower.
pub fn correct_undriven(grid: &GridDef, s: &mut SweepData, mics: &[Option<Correction>]) {
    let f = grid.centres();
    for (x, k) in s.crosstalk.iter_mut().zip(mics) {
        if let Some(k) = k {
            shift_crosstalk(&f, &mut x.curve, |fi| -k.db(fi));
        }
    }
}

/// Moves a crosstalk curve, level and floor, by `by` dB at each column. An input of digital
/// silence reads at [`FLOOR_DB`]: no gain gives it a level.
fn shift_crosstalk(f: &[f64], c: &mut DistortionCurve, by: impl Fn(f64) -> f64) {
    for v in [&mut c.level_db, &mut c.floor_db] {
        for (v, fi) in v.iter_mut().zip(f) {
            if f64::from(*v) > FLOOR_DB {
                *v = (f64::from(*v) + by(*fi)) as f32;
            }
        }
    }
}

/// THD (level and floor) as the analysis sums it: in each column where it is measured, the
/// power sum of the orders measured there. What changes the orders (a mic curve, smoothing)
/// sums it again, so the THD drawn is the sum of the orders drawn.
pub(crate) fn resum_thd(s: &mut SweepData) {
    let sum = |pick: &dyn Fn(&DistortionCurve) -> Option<f32>| {
        let p: Vec<f64> = s
            .harmonics
            .iter()
            .filter_map(|h| pick(&h.curve))
            .filter(|v| !v.is_nan())
            .map(|v| 10f64.powf(f64::from(v) / 10.0))
            .collect();
        (!p.is_empty()).then(|| (10.0 * p.iter().sum::<f64>().log10()) as f32)
    };
    let n = s.thd.level_db.len().max(s.thd.floor_db.len());
    let mut level = s.thd.level_db.clone();
    let mut floor = s.thd.floor_db.clone();
    for i in 0..n {
        if level.get(i).is_some_and(|v| !v.is_nan())
            && let Some(v) = sum(&|c| c.level_db.get(i).copied())
        {
            level[i] = v;
        }
        if floor.get(i).is_some_and(|v| !v.is_nan())
            && let Some(v) = sum(&|c| c.floor_db.get(i).copied())
        {
            floor[i] = v;
        }
    }
    s.thd.level_db = level;
    s.thd.floor_db = floor;
}

/// The trace with its applied curve moved into the columns, as if it had been captured
/// with it: what averages and A−B combine, so a derived trace holds corrected columns and
/// says so in its `mic`. The columns and the sweep are corrected and stay unsmoothed; the
/// trace's smoothing stays set and is applied when it is displayed, once, after the
/// correction, as on the unbaked trace ([`StoredTrace::display_columns`]). A crosstalk
/// input's curve moves into that input's columns the same way.
pub fn bake(t: &StoredTrace) -> StoredTrace {
    let mut b = t.clone();
    let in_columns = |mc: &TraceMicCurve| MicState {
        name: mc.mic.clone(),
        curve: Some(mc.curve.clone()),
    };
    if let (Some(k), Some(mc)) = (&t.mic_curve, &t.meta.mic_curve) {
        correct(&t.grid, &mut b.columns.mag_db, k);
        b.sweep = t
            .sweep
            .as_ref()
            .map(|s| correct_sweep(&t.grid, s, k).into());
        b.meta.mic = Some(in_columns(mc));
        b.meta.mic_curve = None;
        b.mic_curve = None;
    }
    if let Some(s) = &mut b.sweep {
        correct_undriven(&t.grid, s, &t.crosstalk_mics);
        for x in &mut s.crosstalk {
            if let Some(mc) = x.mic_curve.take() {
                x.mic = Some(in_columns(&mc));
            }
        }
        b.crosstalk_mics.clear();
    }
    b
}
