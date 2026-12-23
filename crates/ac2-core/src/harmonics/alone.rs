//! Whether the power in a tone's lobe is that tone's own.
//!
//! [`super::read_harmonics`] sums whatever a lobe holds. A lone tone at offset δ from where it is
//! read puts P·T(k − c − δ) into bin k, T being the window's transform, so every bin of the
//! lobe names the same P. Another tone in or beside the lobe adds its own shape, centred
//! elsewhere, and the bins disagree: what the sum reads above the P its lowest bin allows is
//! not the tone's. Where the powers are averaged over the beat between the two, that bin holds
//! at least the tone's own part, so the excess is the reading's error or less.
//!
//! # What cannot be told
//! Two tones closer than about a bin have nearly one shape, and one stronger tone at the
//! wrong frequency has exactly the shape of the right one displaced. δ is therefore bounded
//! by evidence: the sine's fitted frequency, or else how far two clocks can differ. A
//! tone within that of the sine is not told from it.

use super::{Harmonics, Lobe, Reader};
use crate::sine_fit::START_PPM;
use crate::spectrum::PowerSpectrum;
use crate::window::Window;

#[cfg(test)]
mod tests;

/// Bins whose share of a lone tone is within this of its strongest are asked, dB. The edge of a
/// lobe holds too little of the tone: the skirt of one far enough off to leave the sum right to
/// some hundredths of a decibel moves those bins by several.
const ASKED_DB: f64 = 10.0;

/// The largest amplitude noise is taken to add to a bin or take from it, re the square root of
/// the noise's median power there. The power of Gaussian noise in one unaveraged bin is
/// exponential: above 30 medians with probability 2⁻³⁰, once in a day of 10⁸ bins asked.
const NOISE_REACH: f64 = 5.5;

/// Fewest bins beside a lobe whose median is taken for the noise on its own.
const MEDIAN_BINS: usize = 8;

/// A lobe's sum this far above its own tone holds something else, dB. The figure is then
/// off by about this much or more, and up to a decibel when single frames are read.
const EXCESS_DB: f64 = 0.4;

/// A tone so far off its place that its lobe misses this much of it is not read there, dB.
const MISSED_DB: f64 = 1.0;

/// How far from its place, bins, a tone is looked for when no fit says where it is.
const SEARCH_BINS: f64 = 1.0;

/// Steps of that search either side.
const SEARCH_STEPS: i32 = 10;

/// What is left of a harmonic's place, bins per order, when the sine's was found by its
/// lobe's shape.
const SEARCHED_SLACK: f64 = 0.02;

/// Where the sine is known to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SineAt {
    /// Fitted at this frequency, Hz.
    Fitted(f64),
    /// Not fitted yet: within two clocks' tolerance of its nominal frequency.
    Clocks,
    /// No fit holds it: within two clocks' tolerance and a bin.
    NotFitted,
}

/// What a tone's lobe says of whose power it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alone {
    /// 1: the fundamental.
    pub order: u32,
    /// How far the lobe's sum stands above the tone every bin of it allows, dB; 0 for a lone
    /// tone, noise around it allowed for.
    pub excess_db: f64,
    /// What the lobe misses of a tone as far off its place as this one is, dB (≥ 0).
    pub missed_db: f64,
}

impl Alone {
    /// How much of the evidence that the lobe's sum is not its tone's level there is: at 1
    /// and above it is not.
    pub fn doubt(&self) -> f64 {
        (self.excess_db / EXCESS_DB).max(self.missed_db / MISSED_DB)
    }
}

/// The lobes of the fundamental and of each resolved harmonic of `h`, which
/// [`super::read_harmonics`] read from `spectrum` under `window`, and the power the fundamental's
/// lobe would hold without it ([`super::Harmonic::floor`]).
pub fn judge_alone(
    spectrum: &PowerSpectrum<'_>,
    window: Window,
    h: &Harmonics,
    at: SineAt,
) -> (f64, Vec<Alone>) {
    let r = Reader::new(spectrum, window);
    let c = h.f0 * r.n as f64 / r.fs;
    let mut scratch = Vec::new();
    let Some(first) = r.lobe(c, h.on_bin) else {
        return (0.0, Vec::new());
    };
    // The bins between a lobe and its neighbours', as `read_harmonics` takes them.
    let bins = |order: u32| r.lobe(f64::from(order) * c, h.on_bin).map(|l| l.bins);
    let above =
        |order: u32| bins(order + 1).map_or(r.folded.len(), |b| (*b.start()).min(r.folded.len()));
    let below = |order: u32| match order {
        1 => Some(r.half - 1),
        _ => bins(order - 1).map(|b| *b.end()),
    };
    let floor = r.floor(&first, r.half - 1, above(1), &mut scratch);
    // Another tone beside a lobe lifts the bins on its side: the quieter side is the noise,
    // where both have bins enough for a median to be one.
    let mut noise = |order: u32, lobe: &Lobe| {
        let (from, to) = (below(order).unwrap_or(0), above(order));
        let (l, u) = r.beside(lobe, from, to, &mut scratch);
        let (l, u) = (l.unwrap_or(0.0), u.unwrap_or(0.0));
        let room = (*lobe.bins.start()).saturating_sub(from + 1);
        if room.min(to.saturating_sub(*lobe.bins.end() + 1)) < MEDIAN_BINS {
            l.max(u)
        } else {
            l.min(u)
        }
    };
    let clocks = START_PPM * c;
    let (offset, slack) = match at {
        SineAt::Fitted(f) => ((f - h.f0) * r.n as f64 / r.fs, 0.0),
        SineAt::Clocks => (r.best_offset(&first, c, clocks), SEARCHED_SLACK),
        SineAt::NotFitted => (
            r.best_offset(&first, c, clocks.min(SEARCH_BINS)),
            SEARCHED_SLACK,
        ),
    };
    let mut out = vec![r.alone(1, &first, c, offset, noise(1, &first))];
    for x in h.harmonics.iter().filter(|x| x.resolved) {
        let k = f64::from(x.order);
        let Some(lobe) = r.lobe(k * c, h.on_bin) else {
            break;
        };
        let around = noise(x.order, &lobe);
        let judged = [0.0, -slack * k, slack * k]
            .into_iter()
            .take(if slack > 0.0 { 3 } else { 1 })
            .map(|s| r.alone(x.order, &lobe, k * c, k * offset + s, around));
        out.extend(judged.min_by(|a, b| a.excess_db.total_cmp(&b.excess_db)));
    }
    (floor, out)
}

impl Reader<'_> {
    /// The share of a unit tone at `at` bins in each bin of `lobe`.
    fn shape(&self, lobe: &Lobe, at: f64) -> Vec<f64> {
        lobe.bins
            .clone()
            .map(|b| self.window.transform_power(b as f64 - at, self.n) * self.scale)
            .collect()
    }

    /// The offset from `c` within `reach` bins at which one tone's shape lies closest to the
    /// amplitudes in `lobe`: the largest cosine between the two.
    fn best_offset(&self, lobe: &Lobe, c: f64, reach: f64) -> f64 {
        let cosine = |d: f64| {
            let (mut dot, mut norm) = (0.0, 0.0);
            for (t, f) in self
                .shape(lobe, c + d)
                .iter()
                .zip(&self.folded[lobe.bins.clone()])
            {
                dot += (t * f).sqrt();
                norm += t;
            }
            if norm > 0.0 { dot / norm.sqrt() } else { 0.0 }
        };
        if lobe.bins.clone().count() == 1 {
            // One bin has no shape to place.
            return 0.0;
        }
        let step = reach / f64::from(SEARCH_STEPS);
        let best = |around: f64, step: f64| {
            (-SEARCH_STEPS..=SEARCH_STEPS)
                .map(|i| around + f64::from(i) * step)
                .filter(|d| d.abs() <= reach)
                .map(|d| (d, cosine(d)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(around, |(d, _)| d)
        };
        best(best(0.0, step), step / f64::from(SEARCH_STEPS))
    }

    /// `lobe`, of the tone read at `c` bins, taken as one tone `offset` bins off over noise
    /// of `around` folded power per bin.
    fn alone(&self, order: u32, lobe: &Lobe, c: f64, offset: f64, around: f64) -> Alone {
        let shape = self.shape(lobe, c + offset);
        let held: f64 = shape.iter().sum();
        let sum = self.folded[lobe.bins.clone()].iter().sum::<f64>() * self.scale;
        let noise = NOISE_REACH * (around * self.scale).sqrt();
        let asked = shape.iter().copied().fold(0.0, f64::max) * 10f64.powf(-ASKED_DB / 10.0);
        let allowed = shape
            .iter()
            .zip(&self.folded[lobe.bins.clone()])
            .filter(|(t, _)| **t > asked)
            .map(|(t, f)| ((f * self.scale).sqrt() + noise).powi(2) / t)
            .fold(f64::INFINITY, f64::min);
        Alone {
            order,
            excess_db: (10.0 * (sum / held / allowed).log10()).max(0.0),
            missed_db: (-10.0 * (held / lobe.captured).log10()).max(0.0),
        }
    }
}
