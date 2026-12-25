//! Group delay of a transfer function: `−dφ/dω`, from its columns.
//!
//! The slope of a line fitted to the unwrapped phase over a stated span, not a neighbour
//! difference: on a 48-per-octave grid neighbours are 1.5 % of f apart, so a phase error of
//! 0.03° at 50 Hz is already 58 µs across the two neighbours of a column. The fit weights
//! each column by `γ²/(1−γ²)`, the inverse of an averaged phase estimate's variance (columns
//! without coherence weigh 1); the slope's error falls as `n^{−3/2}` with the columns
//! fitted.

/// What a column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// An estimate.
    Value,
    /// Nothing, for a reason the reader must see: no group delay here, and none of its phase
    /// used.
    Gap,
    /// No estimate of its own on a grid finer than the analysis: left out altogether, so
    /// the estimates on either side of it are neighbours.
    Thinned,
}

/// The columns of a transfer function.
#[derive(Debug, Clone, Copy)]
pub struct Columns<'a> {
    /// Ascending, Hz.
    pub freqs: &'a [f64],
    /// Degrees, in any wrapping; a non-finite one is no estimate.
    pub phase_deg: &'a [f32],
    /// γ²; `None` when not measured.
    pub coherence: Option<&'a [f32]>,
}

/// A column that is not thinned: where it is, and its estimate.
struct Kept {
    column: usize,
    freq: f64,
    estimate: Option<Estimate>,
}

#[derive(Clone, Copy)]
struct Estimate {
    /// Unwrapped, degrees.
    phase: f64,
    weight: f64,
}

/// Group delay at each column, seconds, fitted over `1/span_b` octave centred on it and at
/// least over the two neighbouring estimates, on a grid too coarse for that. NaN where the
/// column is no [`Column::Value`] or fewer than three estimates can be fitted. `column` says
/// what each holds.
///
/// Gaps do not restart the unwrapping: the next estimate is unwrapped against the last one.
pub fn group_delay(c: Columns<'_>, column: impl Fn(usize) -> Column, span_b: u32) -> Vec<f64> {
    let n = c.freqs.len().min(c.phase_deg.len());
    let mut own = Vec::with_capacity(n);
    let mut prev: Option<f64> = None;
    for i in 0..n {
        let kind = column(i);
        if kind == Column::Thinned {
            continue;
        }
        let phase = f64::from(c.phase_deg[i]);
        let estimate = (kind == Column::Value && phase.is_finite()).then(|| {
            let u = match prev {
                None => phase,
                // The step to the last estimate in (−180, 180].
                Some(p) => phase - 360.0 * ((phase - p - 180.0) / 360.0).ceil(),
            };
            prev = Some(u);
            let g = c.coherence.and_then(|g| g.get(i)).copied();
            Estimate {
                phase: u,
                weight: weight(g.unwrap_or(f32::NAN)),
            }
        });
        own.push(Kept {
            column: i,
            freq: c.freqs[i],
            estimate,
        });
    }
    let mut out = vec![f64::NAN; c.freqs.len()];
    // The slack keeps a column sitting exactly on the edge of the span in it.
    let reach = 2f64.powf(0.5 / f64::from(span_b) * (1.0 + 1e-9));
    for (at, k) in own.iter().enumerate() {
        let (f, Some(e)) = (k.freq, k.estimate) else {
            continue;
        };
        if f <= 0.0 || !f.is_finite() {
            continue;
        }
        let near = |j: usize| {
            j.abs_diff(at) <= 1 || (own[j].freq <= f * reach && own[j].freq * reach >= f)
        };
        let lo = (0..at).rev().take_while(|&j| near(j)).last().unwrap_or(at);
        let hi = (at + 1..own.len())
            .take_while(|&j| near(j))
            .last()
            .unwrap_or(at);
        if let Some(slope) = fitted_slope(&own[lo..=hi], f, e.phase) {
            out[k.column] = -slope / 360.0;
        }
    }
    out
}

/// The weight of a phase estimate of coherence `g2`.
fn weight(g2: f32) -> f64 {
    if !g2.is_finite() {
        return 1.0;
    }
    // γ² of 1 would weigh infinitely; 1 − 10⁻⁶ already outweighs any noisy column.
    let g = f64::from(g2).clamp(0.0, 1.0 - 1e-6);
    g / (1.0 - g)
}

/// Slope of the weighted least-squares line through `columns`, taken about (`f`, `phase`) so no digits are lost to their size.
fn fitted_slope(columns: &[Kept], f: f64, phase: f64) -> Option<f64> {
    let (mut sw, mut sx, mut sy, mut sxx, mut sxy, mut used) = (0.0, 0.0, 0.0, 0.0, 0.0, 0);
    for k in columns {
        let Some(e) = k.estimate.filter(|e| e.weight > 0.0) else {
            continue;
        };
        let (x, y, w) = (k.freq - f, e.phase - phase, e.weight);
        sw += w;
        sx += w * x;
        sy += w * y;
        sxx += w * x * x;
        sxy += w * x * y;
        used += 1;
    }
    let den = sw * sxx - sx * sx;
    (used >= 3 && den > 0.0).then(|| (sw * sxy - sx * sy) / den)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
