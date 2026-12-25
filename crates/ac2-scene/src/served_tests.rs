//! What the daemon serves with a curve, for tests that build their own: its peaks and dips,
//! and the turns that unwrap its phase. Worked out by the code the daemon runs.

use ac2_core::peaks::ExtremeTracker;
use ac2_core::phase_turns::phase_turns;
use ac2_proto::frame::ValidityMask;
use ac2_proto::model::CurvePeaks;
use ac2_traces::peaks::Found;

use crate::spectrum::peaks::Marks;
use crate::trace::TfTrace;
use crate::unresolved::Source;

/// The marks of a level curve; `fitted`: its columns are FFT bins, a peak's frequency read
/// between them.
pub(crate) fn level_marks(freqs: &[f64], level: &[f32], fitted: bool) -> Marks {
    let v: Vec<f64> = level.iter().map(|l| f64::from(*l)).collect();
    let p = Found::level(freqs, &v, |_| fitted).mark(&mut ExtremeTracker::default());
    Marks::of(&p, level)
}

/// The marks of `t`'s magnitude, as its frame carries them.
pub(crate) fn tf_peaks(t: &TfTrace<'_>) -> CurvePeaks {
    let mag: Vec<f64> = (0..t.freqs.len())
        .map(|i| {
            if t.validity.is_some_and(|v| v[i] != ValidityMask::NONE) {
                return f64::NAN;
            }
            let coh = t.coherence.map_or(f32::NAN, |c| c[i]);
            f64::from(ac2_core::extremes::trusted(t.mag_db[i], coh, t.blank_below))
        })
        .collect();
    let ranges = match &t.unresolved {
        Some(u @ Source::Joined(_)) => u.ranges(),
        _ => Vec::new(),
    };
    let joined = |i: usize| {
        t.validity.is_some_and(|v| v[i] == ValidityMask::THINNED)
            && ranges
                .iter()
                .any(|(lo, hi)| (*lo..=*hi).contains(&t.freqs[i]))
    };
    Found::transfer(t.freqs, &mag, joined).mark(&mut ExtremeTracker::default())
}

/// `t` of a measurement whose peak mode tracks, with its marks. The marks live as long as
/// the test does.
pub(crate) fn tracking(t: TfTrace<'_>) -> TfTrace<'_> {
    let peaks = Box::leak(Box::new(tf_peaks(&t)));
    TfTrace {
        tracks: true,
        peaks: Some(peaks),
        ..t
    }
}

/// The turns of `phase_deg`.
pub(crate) fn turns(phase_deg: &[f32]) -> Vec<i32> {
    phase_turns(phase_deg.iter().map(|p| f64::from(*p)))
}
