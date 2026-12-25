//! Column data of a stored trace and resampling between grids.

use ac2_core::group_delay;
use ac2_core::mic_curve::Correction;
use ac2_core::phase_turns::{phase_turns, wrap_deg};
use ac2_proto::GridDef;
use ac2_proto::model::{DynamicsData, Smoothing, SweepData, TraceData, TraceMeta, TransferIr};

use crate::shared::Shared;

/// A trace's columns, in grid order. NaN = no value in that column (a gap, never bridged).
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    /// Magnitude or level, dB.
    pub mag_db: Vec<f32>,
    /// Phase, degrees in (−180, 180]; `None` for magnitude-only traces.
    pub phase_deg: Option<Vec<f32>>,
    /// Coherence γ² (0…1); `None` when not known.
    pub coherence: Option<Vec<f32>>,
}

impl Columns {
    /// Number of columns.
    pub fn len(&self) -> usize {
        self.mag_db.len()
    }

    /// No columns.
    pub fn is_empty(&self) -> bool {
        self.mag_db.is_empty()
    }

    /// Every optional array has as many columns as the magnitude.
    pub fn consistent(&self) -> bool {
        let n = self.mag_db.len();
        self.phase_deg.as_ref().is_none_or(|p| p.len() == n)
            && self.coherence.as_ref().is_none_or(|c| c.len() == n)
    }
}

/// A trace as the store keeps it: metadata, its grid and its columns.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredTrace {
    /// Metadata (the mirrored entity).
    pub meta: TraceMeta,
    /// Grid of the columns; `meta.grid_id` is its id.
    pub grid: GridDef,
    /// Data; shared by every copy of the trace, so handing a store of long sweeps to a
    /// writer copies no arrays.
    pub columns: Shared<Columns>,
    /// A sweep trace's distortion and impulse response (on the same grid as `columns`).
    pub sweep: Option<Shared<SweepData>>,
    /// A dynamics trace's step table and envelopes (it has no columns of its own).
    pub dynamics: Option<Shared<DynamicsData>>,
    /// A level-steps trace's table (it has no columns of its own).
    pub level_steps: Option<Box<ac2_proto::model::LevelStepsData>>,
    /// The impulse response a transfer trace was captured with.
    pub ir: Option<Shared<TransferIr>>,
    /// The mic curve applied after capture (`meta.mic_curve`), normalised at its `f_norm`;
    /// a display edit, never in `columns` ([`crate::mic`]).
    pub mic_curve: Option<Correction>,
    /// The mic curve of each of the sweep's crosstalk inputs ([`CrosstalkCurve::mic_curve`]),
    /// normalised at its `f_norm`, in the sweep's order; empty when none has one. A display
    /// edit, as `mic_curve` is.
    ///
    /// [`CrosstalkCurve::mic_curve`]: ac2_proto::model::CrosstalkCurve::mic_curve
    pub crosstalk_mics: Vec<Option<Correction>>,
}

impl StoredTrace {
    /// The columns as displayed: the stored ones with the trace's mic curve, then its
    /// display smoothing, as the live jobs do: a steep curve averaged over the smoothing's
    /// width is not its value at the column. The tones a spectrum was captured with stay
    /// out of the smoothing and read their own level, as on the live curve.
    pub fn display_columns(&self) -> Columns {
        let mut tones = self
            .meta
            .spectrum
            .as_ref()
            .map_or_else(Vec::new, |s| s.tones.clone());
        let mut measured = Columns::clone(&self.columns);
        if let Some(k) = &self.mic_curve {
            crate::mic::correct(&self.grid, &mut measured.mag_db, k);
            for t in &mut tones {
                t.level = t.level.map(|l| l - k.db(t.freq.0));
            }
        }
        let mut c = match self.meta.edit.smoothing {
            Some(s) if crate::smooth::smoothable(self.meta.kind) => {
                crate::tones::smooth_floor(&self.grid, &measured, s, &tones)
            }
            _ => measured.clone(),
        };
        crate::tones::draw(&self.grid, &mut c.mag_db, &measured.mag_db, &tones);
        c
    }

    /// The sweep data as displayed: its distortion corrected by the mic curve and each
    /// crosstalk input's by that input's too, where one is applied, then smoothed as the response is (the order of [`Self::display_columns`]).
    pub fn display_sweep(&self) -> Option<SweepData> {
        let mut s = self.sweep.as_deref()?.clone();
        if let Some(k) = &self.mic_curve {
            s = crate::mic::correct_sweep(&self.grid, &s, k);
        }
        crate::mic::correct_undriven(&self.grid, &mut s, &self.crosstalk_mics);
        if let Some(sm) = self.meta.edit.smoothing {
            crate::smooth::smooth_sweep(&self.grid, &mut s, sm);
        }
        Some(s)
    }

    /// Group delay of the display columns `c`, seconds; `None` without a phase.
    fn group_delay(&self, c: &Columns) -> Option<Vec<f32>> {
        let columns = group_delay::Columns {
            freqs: &self.grid.centres(),
            phase_deg: c.phase_deg.as_deref()?,
            coherence: c.coherence.as_deref(),
        };
        let column = |i: usize| match c.mag_db.get(i) {
            Some(m) if m.is_finite() => group_delay::Column::Value,
            _ => group_delay::Column::Gap,
        };
        let span_b = Smoothing::group_delay_span_b(self.meta.edit.smoothing);
        let g = group_delay::group_delay(columns, column, span_b);
        Some(g.into_iter().map(|g| g as f32).collect())
    }

    /// The whole turns that unwrap the phase of the display columns `c`; `None` without one.
    fn phase_turns(&self, c: &Columns) -> Option<Vec<i32>> {
        let p = c.phase_deg.as_deref()?;
        let shown = |(p, m): (&f32, &f32)| {
            if m.is_finite() {
                f64::from(*p)
            } else {
                f64::NAN
            }
        };
        Some(phase_turns(p.iter().zip(&c.mag_db).map(shown)))
    }

    /// The `trace.get` reply: display columns and sweep (mic curve and smoothing applied),
    /// with the peaks of its magnitude under each coherence mask of `peaks`.
    pub fn data(&self, peaks: &[Option<f32>]) -> TraceData {
        let c = self.display_columns();
        let mut data = TraceData {
            sweep_readings: None,
            ir_peak: None,
            phase_turns: self.phase_turns(&c),
            peaks: crate::peaks::of_stored(
                &self.grid.centres(),
                &c.mag_db,
                c.coherence.as_deref(),
                peaks,
            ),
            group_delay_s: self.group_delay(&c),
            meta: self.meta.clone(),
            mag_db: c.mag_db,
            phase_deg: c.phase_deg,
            coherence: c.coherence,
            sweep: self.display_sweep(),
            dynamics: self.dynamics.as_deref().cloned().map(Box::new),
            level_steps: self.level_steps.clone(),
            ir: self.ir.as_deref().cloned(),
        };
        crate::readings::read(&mut data, &self.grid.centres());
        data
    }
}

/// Degrees along the columns without their jumps of whole turns; NaN stays NaN.
fn unwrapped(p: &[f32]) -> Vec<f64> {
    let turns = phase_turns(p.iter().map(|v| f64::from(*v)));
    p.iter()
        .zip(turns)
        .map(|(v, k)| f64::from(*v) + 360.0 * f64::from(k))
        .collect()
}

/// Linear interpolation of `y` (sampled at ascending `x`) at `at`; NaN outside the sampled
/// range or where a neighbour is NaN. `x` is log frequency, so magnitude in dB is
/// interpolated linearly over log frequency — how response curves are drawn and how target
/// curves are specified.
fn interp(x: &[f64], y: &[f64], at: f64) -> f64 {
    let n = x.len();
    if n == 0 || !at.is_finite() || at < x[0] || at > x[n - 1] {
        return f64::NAN;
    }
    let i = x.partition_point(|v| *v < at);
    if i < n && x[i] == at {
        return y[i];
    }
    if i == 0 || i >= n {
        return f64::NAN;
    }
    let (x0, x1, y0, y1) = (x[i - 1], x[i], y[i - 1], y[i]);
    y0 + (y1 - y0) * (at - x0) / (x1 - x0)
}

/// Resamples columns given at frequencies `from` (ascending, positive) onto `to`.
/// Magnitude and coherence interpolate linearly over log frequency; phase is unwrapped,
/// interpolated and wrapped again so a wrap between two columns does not average to a
/// false 0°. Columns outside the source range (and 0 Hz) are NaN.
pub fn resample(from: &[f64], c: &Columns, to: &[f64]) -> Columns {
    let lx: Vec<f64> = from
        .iter()
        .map(|f| if *f > 0.0 { f.ln() } else { f64::NEG_INFINITY })
        .collect();
    // Columns at or below 0 Hz cannot sit on a log axis; drop them from the source.
    let first = lx.iter().position(|v| v.is_finite()).unwrap_or(lx.len());
    let lx = &lx[first..];
    let at: Vec<f64> = to
        .iter()
        .map(|f| if *f > 0.0 { f.ln() } else { f64::NAN })
        .collect();
    let run =
        |y: Vec<f64>| -> Vec<f64> { at.iter().map(|a| interp(lx, &y[first..], *a)).collect() };
    let to32 = |v: Vec<f64>| v.into_iter().map(|x| x as f32).collect::<Vec<f32>>();
    Columns {
        mag_db: to32(run(c.mag_db.iter().map(|v| f64::from(*v)).collect())),
        phase_deg: c.phase_deg.as_ref().map(|p| {
            run(unwrapped(p))
                .into_iter()
                .map(|v| {
                    if v.is_finite() {
                        wrap_deg(v) as f32
                    } else {
                        f32::NAN
                    }
                })
                .collect()
        }),
        coherence: c
            .coherence
            .as_ref()
            .map(|k| to32(run(k.iter().map(|v| f64::from(*v)).collect()))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn resample_is_exact_on_shared_points_and_linear_in_log_f() {
        let from = [100.0, 1000.0, 10_000.0];
        let c = Columns {
            mag_db: vec![0.0, -10.0, -20.0],
            phase_deg: Some(vec![170.0, -170.0, -150.0]),
            coherence: Some(vec![1.0, 0.5, 0.0]),
        };
        let to = [50.0, 100.0, 316.227_766, 1000.0, 20_000.0];
        let r = resample(&from, &c, &to);
        assert!(r.mag_db[0].is_nan() && r.mag_db[4].is_nan());
        assert_eq!(r.mag_db[1], 0.0);
        assert!((r.mag_db[2] + 5.0).abs() < 1e-4, "{}", r.mag_db[2]);
        assert_eq!(r.mag_db[3], -10.0);
        // 170° → −170° is a 20° step across the wrap, not a 340° swing through 0°.
        let p = r.phase_deg.unwrap();
        assert!((p[2] - 180.0).abs() < 1e-3, "{}", p[2]);
        let k = r.coherence.unwrap();
        assert!((k[2] - 0.75).abs() < 1e-4);
    }
}
