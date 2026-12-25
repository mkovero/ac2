//! What the daemon serves with a curve, for tests that build their own: its peaks and dips,
//! and the turns that unwrap its phase; the bound a harmonic lies under, the places of band
//! windows, a simulation's reflection levels. Worked out by the code the daemon runs.

use ac2_core::band_leq::{Standing, severity};
use ac2_core::leq::Judgement;
use ac2_core::peaks::ExtremeTracker;
use ac2_core::phase_turns::phase_turns;
use ac2_proto::frame::{BandLeqFrame, LeqFlags, ValidityMask};
use ac2_proto::model::{CurvePeaks, DistortionCurve, LeqJudgement, SimState};
use ac2_proto::units::Db;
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

/// The bound a ratio of `level` dB re the sine lies under; `floor` when it is not resolved
/// from that.
pub(crate) fn below(level: f64, floor: Option<f64>) -> Option<Db> {
    ac2_core::harmonics::below(level, floor, DistortionCurve::SAMPLE_LIMIT_DB).map(Db)
}

/// `f` with each window's place from the worst on.
pub(crate) fn placed(f: &BandLeqFrame) -> BandLeqFrame {
    let mut f = f.clone();
    let at = |v: &[f32], k: usize| v.get(k).map_or(f64::NAN, |v| f64::from(*v));
    let standings: Vec<_> = (0..f.meta.windows.len())
        .map(|k| {
            let flags = *f.flags.get(k)?;
            Some(Standing {
                judgement: match flags.judgement() {
                    LeqJudgement::Ok => Judgement::Ok,
                    LeqJudgement::Near => Judgement::Near,
                    LeqJudgement::Over => Judgement::Over,
                    _ => return None,
                },
                on_course: flags.contains(LeqFlags::ON_COURSE),
                level_db: at(&f.leq, k),
                limit_db: at(&f.limit, k),
            })
        })
        .collect();
    for (w, p) in f.meta.windows.iter_mut().zip(severity(&standings)) {
        w.severity = p.and_then(|p| u8::try_from(p).ok());
    }
    f
}

/// `s` with each arrival's level re its receiver's direct sound.
pub(crate) fn levelled(s: &SimState) -> SimState {
    let mut s = s.clone();
    for r in s.sources.iter_mut().flat_map(|s| &mut s.receivers) {
        let direct = r.arrivals.iter().position(|a| a.path.is_empty());
        let energy: Vec<&[f32]> = r.arrivals.iter().map(|a| a.energy.as_slice()).collect();
        let levels = ac2_core::simulated::arrival_levels(&energy, direct.unwrap_or(0));
        for (a, l) in r.arrivals.iter_mut().zip(levels) {
            a.level = l.map(Db);
        }
    }
    s
}
