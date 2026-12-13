//! The level a spectrum holds in a band, unweighted or A-weighted: what a noise floor reads
//! as one number.
//!
//! Every bin of a windowed spectrum is the power the window's response passes around its
//! centre, a response whose noise bandwidth is ENBW bins wide. Neighbouring bins' responses
//! overlap, so a flat density summed bin by bin is counted ENBW times over; the sum divided
//! by ENBW is the power in the band. Equivalently, by Parseval the folded powers over every
//! bin sum to N·Σ(w·x)², the windowed mean square times N·S₂: the band power is
//! Σ F_k / (N·S₂), each bin taken by the share of its width that lies in the band.

use crate::spectrum::{PowerSpectrum, power_dbfs};
use crate::thdn;
use crate::weighting::Weighting;
use crate::window::Window;

/// The band a level is read in for an `n`-point transform at `fs` through `window`: the
/// THD band ([`thdn::band`], 20 Hz to the lower of 20 kHz and fs/2). A transform whose bins
/// are wider than 20 Hz does not resolve that edge: its band starts at the first bin above
/// DC's main lobe instead, since the lobe's bins hold whatever DC offset the input carries
/// spread by the window, which is no part of an audio band's level.
pub fn band(fs: f64, n: usize, window: Window) -> (f64, f64) {
    let (lo, hi) = thdn::band(fs);
    let df = fs / n as f64;
    if df <= lo {
        return (lo, hi);
    }
    // Bin K = lobe half-width is DC's first null; it starts half a bin below its centre.
    let dc_lobe_edge = (window.lobe_half_width() as f64 - 0.5) * df;
    (lo.max(dc_lobe_edge), hi)
}

/// The level in `band` (Hz) of a spectrum's averaged power, in dBFS (0 dBFS = the mean
/// square of a full-scale sine), weighted by `weighting` when given. A bin covers half a bin
/// either side of its centre (DC and fs/2 only the half inside 0…fs/2) and counts by the
/// share of that width inside the band, weighted at its centre frequency. Exactly zero
/// power (digital silence) reads −∞.
pub fn band_level(
    spectrum: &PowerSpectrum<'_>,
    band: (f64, f64),
    weighting: Option<Weighting>,
) -> f64 {
    let fs = spectrum.fs();
    let n = spectrum.n();
    let df = fs / n as f64;
    let nyquist = 0.5 * fs;
    let (lo, hi) = (band.0.max(0.0), band.1.min(nyquist));
    let first = ((lo / df - 0.5).floor().max(0.0)) as usize;
    let last = ((hi / df + 0.5).ceil() as usize).min(spectrum.bins() - 1);
    let folded = spectrum.folded();
    let mut sum = 0.0;
    for (k, f) in folded.iter().enumerate().take(last + 1).skip(first) {
        let centre = k as f64 * df;
        let (b_lo, b_hi) = (
            (centre - 0.5 * df).max(0.0),
            (centre + 0.5 * df).min(nyquist),
        );
        let width = b_hi - b_lo;
        let inside = (b_hi.min(hi) - b_lo.max(lo)).max(0.0);
        if inside <= 0.0 || width <= 0.0 {
            continue;
        }
        let w = weighting.map_or(1.0, |wt| 10f64.powf(wt.analytic_db(centre) / 10.0));
        sum += f * w * inside / width;
    }
    power_dbfs(sum / (n as f64 * spectrum.gains().sum_sq))
}

#[cfg(test)]
mod tests;
