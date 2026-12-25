//! The marked peaks and dips of a curve ([`CurvePeaks`]): of a stored trace as served, and
//! of a live frame's columns, by one rule.

use ac2_core::peaks::{Extreme, ExtremeTracker, Peak, TRACKED, comb_spacing, find_extremes};
use ac2_proto::model::{CurvePeaks, PeakAt, TracePeaks};
use ac2_proto::units::Hz;

const _: () = assert!(TRACKED == CurvePeaks::MARKED);

/// Every peak and dip of a curve, the most outstanding first, and the comb its dips make.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub max: Vec<Peak>,
    pub min: Vec<Peak>,
    pub comb: Option<f64>,
}

impl Found {
    /// Those of a transfer magnitude (`mag`, dB, column-aligned with `freqs`; NaN where the
    /// curve has no value). `passed_over(i)`: the analysis has no bin of its own for column
    /// `i`, so the columns either side of it are neighbours, as the line joins them.
    pub fn transfer(freqs: &[f64], mag: &[f64], passed_over: impl Fn(usize) -> bool) -> Self {
        let columns: Vec<usize> = (0..freqs.len().min(mag.len()))
            .filter(|i| !passed_over(*i))
            .collect();
        let f: Vec<f64> = columns.iter().map(|i| freqs[*i]).collect();
        let v: Vec<f64> = columns.iter().map(|i| mag[*i]).collect();
        let find = |dir| {
            let mut p = find_extremes(&f, &v, dir, |_| true);
            for p in &mut p {
                p.column = columns[p.column];
            }
            p
        };
        let (max, min) = (find(Extreme::Max), find(Extreme::Min));
        let comb = comb_spacing(&min);
        Self { max, min, comb }
    }

    /// Those of a level curve (`level`, dB, NaN where it has no value). Evenly spaced dips
    /// of a level say nothing about a delay: there is no reference they are relative to.
    /// `fitted` as [`find_extremes`] takes it.
    pub fn level(freqs: &[f64], level: &[f64], fitted: impl Fn(usize) -> bool) -> Self {
        Self {
            max: find_extremes(freqs, level, Extreme::Max, &fitted),
            min: find_extremes(freqs, level, Extreme::Min, &fitted),
            comb: None,
        }
    }

    /// The marks `tracker` chooses from these after those of the frame before.
    pub fn mark(&self, tracker: &mut ExtremeTracker) -> CurvePeaks {
        tracker.update(&self.max, &self.min);
        let t = tracker.tracked();
        let at = |p: &[Peak]| {
            p.iter()
                .map(|p| PeakAt {
                    freq: Hz(p.freq_hz),
                    column: p.column as u32,
                })
                .collect()
        };
        CurvePeaks {
            max: at(t.max),
            min: at(t.min),
            comb: self.comb.map(Hz),
        }
    }
}

/// The peaks of a stored transfer magnitude under each coherence mask of `masks`. A stored
/// curve does not move, so its marks are its most outstanding ones.
pub(crate) fn of_stored(
    freqs: &[f64],
    mag_db: &[f32],
    coherence: Option<&[f32]>,
    masks: &[Option<f32>],
) -> Vec<TracePeaks> {
    masks
        .iter()
        .map(|&blank_below| {
            let coh = |i: usize| {
                coherence
                    .and_then(|c| c.get(i))
                    .copied()
                    .unwrap_or(f32::NAN)
            };
            let mag: Vec<f64> = mag_db
                .iter()
                .enumerate()
                .map(|(i, m)| f64::from(ac2_core::extremes::trusted(*m, coh(i), blank_below)))
                .collect();
            let found = Found::transfer(freqs, &mag, |_| false);
            TracePeaks {
                blank_below,
                peaks: found.mark(&mut ExtremeTracker::default()),
            }
        })
        .collect()
}
