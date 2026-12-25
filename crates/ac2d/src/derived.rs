//! What is calculated from a curve's own values, while a client asks for it: a transfer's
//! group delay ([`Topic::GroupDelay`]) and the whole turns of its phase
//! ([`Topic::PhaseTurns`]), its median coherence ([`Topic::MedianCoherence`]), and the marked
//! peaks and dips of any curve ([`Topic::Peaks`]).
//!
//! Added where the frames wait to be sent, not where they are formed: a measurement that has
//! stopped forms none, and its curve is still drawn. It is calculated from the values the
//! frame carries, so what is read of it is what the curve drawn says.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, PoisonError};

use ac2_core::extremes::trusted;
use ac2_core::group_delay::{Column, Columns, group_delay};
use ac2_core::peaks::ExtremeTracker;
use ac2_core::phase_turns::phase_turns;
use ac2_proto::frame::{FrameData, MedianCoherence, RtaFrame, SpecFrame, TfFrame, ValidityMask};
use ac2_proto::grid::{GridDef, GridId};
use ac2_proto::model::{CalStatus, CurvePeaks, LevelScale, Smoothing};
use ac2_proto::units::MeasId;
use ac2_proto::{CodedFrame, Stream, Topic};
use ac2_traces::peaks::Found;

use crate::io::{Interest, Slots};

/// What control knows and this needs, shared with the I/O thread.
#[derive(Clone, Debug, Default)]
pub(crate) struct Known {
    pub(crate) grids: Grids,
    pub(crate) masks: Masks,
}

/// Every grid a frame or trace refers to, by id. Control adds a grid before anything on it
/// is sent.
#[derive(Clone, Debug, Default)]
pub(crate) struct Grids(Arc<Mutex<HashMap<GridId, GridDef>>>);

impl Grids {
    pub(crate) fn add(&self, id: GridId, g: GridDef) {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.entry(id).or_insert(g);
    }

    pub(crate) fn get(&self, id: GridId) -> Option<GridDef> {
        let m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.get(&id).cloned()
    }
}

/// The coherence mask of every measurement that has one. Control sets them before the event
/// that says so is sent, and that event wakes the I/O thread.
#[derive(Clone, Debug, Default)]
pub(crate) struct Masks(Arc<Mutex<HashMap<MeasId, f32>>>);

impl Masks {
    pub(crate) fn set(&self, masks: HashMap<MeasId, f32>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = masks;
    }

    fn get(&self, meas: MeasId) -> Option<f32> {
        let m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.get(&meas).copied()
    }
}

/// What clients ask to have beside one measurement's curve.
#[derive(Clone, Copy, Debug, Default)]
struct Asked {
    group_delay: bool,
    phase_turns: bool,
    coherence: bool,
    peaks: bool,
}

/// What a level curve's numbers mean: its unit, the calibration behind them and whether the
/// mic's curve is in them. The same sound reads another number under another one, so marks
/// kept over the change would compare two different quantities. `None`: a response, a ratio.
type Reading = Option<(LevelScale, CalStatus, bool)>;

/// The marks of one measurement's curve, from the frame it was asked for on.
#[derive(Debug, Default)]
struct Marks {
    tracker: ExtremeTracker,
    /// The frame they were last chosen from (its `seq`), under which mask, and its reading.
    at: Option<(u64, Option<f32>, Reading)>,
}

/// Adds what is asked for to the frames waiting to be sent.
#[derive(Debug)]
pub(crate) struct Derived {
    known: Known,
    /// Column frequencies of the grids met.
    freqs: HashMap<GridId, Vec<f64>>,
    /// The measurements asked for, as of this [`Interest::generation`].
    asked: Option<(u64, HashMap<MeasId, Asked>)>,
    marks: HashMap<MeasId, Marks>,
}

impl Derived {
    pub(crate) fn new(known: Known) -> Self {
        Self {
            known,
            freqs: HashMap::new(),
            asked: None,
            marks: HashMap::new(),
        }
    }

    /// Adds it to every newest curve it is asked for and that has none yet: one that just
    /// came, or one standing since before it was asked for.
    pub(crate) fn add(&mut self, slots: &mut Slots, interest: &Interest) {
        // Read before the subscriptions are, so the answer is never older than the count.
        let generation = interest.generation();
        if self.asked.as_ref().is_none_or(|(g, _)| *g != generation) {
            let mut asked: HashMap<MeasId, Asked> = HashMap::new();
            for t in interest.topics() {
                match t {
                    Topic::GroupDelay { meas } => asked.entry(meas).or_default().group_delay = true,
                    Topic::PhaseTurns { meas } => asked.entry(meas).or_default().phase_turns = true,
                    Topic::MedianCoherence { meas } => {
                        asked.entry(meas).or_default().coherence = true;
                    }
                    Topic::Peaks { meas } => asked.entry(meas).or_default().peaks = true,
                    _ => {}
                }
            }
            self.marks
                .retain(|m, _| asked.get(m).is_some_and(|a| a.peaks));
            self.asked = Some((generation, asked));
        }
        let Self {
            known,
            freqs,
            asked,
            marks,
        } = self;
        for (&meas, a) in asked.iter().flat_map(|(_, m)| m) {
            // A measurement has one curve: the others have no newest frame.
            for stream in [Stream::Tf, Stream::Spec, Stream::Rta] {
                if stream != Stream::Tf && !a.peaks {
                    continue;
                }
                let topic = Topic::Data { meas, stream };
                let Some(f) = slots.get(&topic) else {
                    continue;
                };
                let mut need = *a;
                need.group_delay &= stream == Stream::Tf && !f.has_group_delay();
                need.phase_turns &= stream == Stream::Tf && !f.has_phase_turns();
                need.coherence &= stream == Stream::Tf && f.coherence().is_none();
                let mask = known.masks.get(meas).filter(|_| stream == Stream::Tf);
                need.peaks &= f.peaks().is_none()
                    || marks
                        .get(&meas)
                        .and_then(|m| m.at)
                        .is_none_or(|(seq, m, _)| (seq, m) != (f.stamp.seq, mask));
                if let Some(f) = with(f, need, mask, &known.grids, freqs, || {
                    marks.entry(meas).or_default()
                }) {
                    slots.replace(f);
                }
            }
        }
    }
}

/// `f` with what it `need`s; `None` when that is nothing.
fn with<'a>(
    f: &CodedFrame,
    need: Asked,
    mask: Option<f32>,
    grids: &Grids,
    freqs: &mut HashMap<GridId, Vec<f64>>,
    marks: impl FnOnce() -> &'a mut Marks,
) -> Option<CodedFrame> {
    if !(need.group_delay || need.phase_turns || need.coherence || need.peaks) {
        return None;
    }
    let id = f.stamp.grid_id?;
    let freqs = match freqs.entry(id) {
        Entry::Occupied(e) => e.into_mut(),
        Entry::Vacant(e) => e.insert(grids.get(id)?.centres()),
    };
    let frame = f.to_frame().ok()?;
    let mut out = None;
    if let FrameData::Tf(tf) = &frame.data {
        if need.group_delay {
            let g: Vec<f32> = of(tf, freqs).into_iter().map(|g| g as f32).collect();
            out = f.with_group_delay(&g);
        }
        if need.phase_turns {
            out = out
                .as_ref()
                .unwrap_or(f)
                .with_phase_turns(&turns(tf))
                .or(out);
        }
        if need.coherence {
            let c = MedianCoherence {
                median: ac2_core::coherence::median(&tf.coh, |i| {
                    tf.validity[i].0 & NOT_JUDGED.0 == 0
                }),
            };
            out = out.as_ref().unwrap_or(f).with_coherence(c).or(out);
        }
    }
    if need.peaks {
        let (found, reading) = found(&frame.data, freqs, mask)?;
        let m = marks();
        if m.at.is_some_and(|(_, _, r)| r != reading) {
            m.tracker.reset();
        }
        m.at = Some((f.stamp.seq, mask, reading));
        let p: CurvePeaks = found.mark(&mut m.tracker);
        out = out.as_ref().unwrap_or(f).with_peaks(p).or(out);
    }
    out
}

/// Columns that say nothing about the stimulus's level: no bin there, outside the band,
/// still averaging, no stimulus energy there (a band-limited stimulus), withheld, or a
/// math column. Below-floor and no-measurement columns stay in: a too-quiet measurement
/// input is exactly what makes them.
const NOT_JUDGED: ValidityMask = ValidityMask(
    ValidityMask::THINNED.0
        | ValidityMask::OUT_OF_BAND.0
        | ValidityMask::SETTLING.0
        | ValidityMask::NO_REFERENCE.0
        | ValidityMask::PROTECTED.0
        | ValidityMask::INSUFFICIENT_RESOLUTION.0
        | ValidityMask::ABOVE_NYQUIST.0
        | ValidityMask::FEW_OPERANDS.0,
);

/// The whole turns of `tf`'s phase. The coherence mask does not count: a column left out for
/// its low coherence still carries the phase on.
fn turns(tf: &TfFrame) -> Vec<i32> {
    let p = |i: usize| {
        if tf.validity[i] == ValidityMask::NONE && tf.mag[i].is_finite() {
            f64::from(tf.phase[i])
        } else {
            f64::NAN
        }
    };
    phase_turns((0..tf.phase.len()).map(p))
}

/// The peaks and dips of a curve's frame, and what its numbers mean; `None` for a frame that
/// is no curve.
fn found(d: &FrameData, freqs: &[f64], mask: Option<f32>) -> Option<(Found, Reading)> {
    let valid = |v: &[ValidityMask], i: usize, x: f32| {
        if v[i] == ValidityMask::NONE {
            f64::from(x)
        } else {
            f64::NAN
        }
    };
    Some(match d {
        FrameData::Tf(tf) => {
            let mag: Vec<f64> = (0..tf.mag.len())
                .map(|i| valid(&tf.validity, i, trusted(tf.mag[i], tf.coh[i], mask)))
                .collect();
            (
                Found::transfer(freqs, &mag, |i| passed_over(tf, freqs, i)),
                None,
            )
        }
        FrameData::Spec(SpecFrame { meta, level, .. }) => {
            let level: Vec<f64> = level.iter().map(|l| f64::from(*l)).collect();
            // Where the columns are finer than the window resolves, the curve between its
            // bins is interpolated: a maximum there is a bin's, its shape is not.
            let resolved = |i: usize| {
                meta.bands.as_deref().is_none_or(|b| {
                    !b.unresolved
                        .ranges
                        .iter()
                        .any(|r| (r.lo_hz.0..=r.hi_hz.0).contains(&freqs[i]))
                })
            };
            let fitted = |i: usize| {
                let end = (i + 1).min(freqs.len() - 1);
                (i.saturating_sub(1)..=end).all(resolved)
            };
            (
                Found::level(freqs, &level, fitted),
                Some((meta.scale, meta.cal, meta.mic_curve)),
            )
        }
        FrameData::Rta(RtaFrame {
            meta,
            level,
            validity,
            ..
        }) => {
            let level: Vec<f64> = (0..level.len())
                .map(|i| valid(validity, i, level[i]))
                .collect();
            // A band's level is the power in the whole band: no point in it is the peak's
            // frequency more than another.
            (
                Found::level(freqs, &level, |_| false),
                Some((meta.scale, meta.cal, meta.mic_curve)),
            )
        }
        _ => return None,
    })
}

/// Whether the analysis has no bin of its own for column `i` while the frame joins the
/// columns either side of it: inside an unresolved range, and empty for no other reason.
fn passed_over(tf: &TfFrame, freqs: &[f64], i: usize) -> bool {
    tf.validity[i] == ValidityMask::THINNED
        && tf
            .meta
            .unresolved
            .iter()
            .flatten()
            .any(|r| (r.lo_hz.0..=r.hi_hz.0).contains(&freqs[i]))
}

/// Group delay of `tf`'s columns, at `freqs`, seconds.
fn of(tf: &TfFrame, freqs: &[f64]) -> Vec<f64> {
    // Inside an unresolved range the columns without a bin of their own lie between
    // estimates; anywhere else, or for any other reason, an empty column is a gap.
    let column = |i: usize| match tf.validity[i] {
        ValidityMask::NONE if tf.mag[i].is_finite() => Column::Value,
        _ if passed_over(tf, freqs, i) => Column::Thinned,
        _ => Column::Gap,
    };
    let columns = Columns {
        freqs,
        phase_deg: &tf.phase,
        coherence: Some(&tf.coh),
    };
    group_delay(
        columns,
        column,
        Smoothing::group_delay_span_b(tf.meta.smoothing),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Inside an unresolved range a thinned column is passed over; outside one, or invalid
    /// for another reason as well, it is a gap.
    #[test]
    fn thinned_columns_are_passed_over_only_where_the_frame_says_so() {
        let FrameData::Tf(sample) = ac2_proto::samples::tf_frame().data else {
            panic!("not a tf");
        };
        let freqs: Vec<f64> = (0..200)
            .map(|i| 100.0 * 2f64.powf(f64::from(i) / 96.0))
            .collect();
        let n = freqs.len();
        let tau = 1e-3;
        let mut tf = TfFrame {
            phase_turns: None,
            mag: vec![0.0; n],
            phase: freqs
                .iter()
                .map(|f| ((-360.0 * f * tau + 180.0).rem_euclid(360.0) - 180.0) as f32)
                .collect(),
            coh: vec![0.9; n],
            validity: vec![ValidityMask::NONE; n],
            group_delay: None,
            ..sample
        };
        // Every eighth column has a bin of its own: neighbours only once joined.
        for i in (0..n).filter(|i| i % 8 != 0) {
            tf.validity[i] = ValidityMask::THINNED;
        }
        let mut range = tf.meta.unresolved.take().unwrap()[0];
        assert!(of(&tf, &freqs).iter().all(|g| g.is_nan()));
        range.lo_hz.0 = freqs[0];
        range.hi_hz.0 = freqs[n - 1];
        tf.meta.unresolved = Some(vec![range]);
        let g = of(&tf, &freqs);
        for i in (8..n - 8).step_by(8) {
            assert!((g[i] - tau).abs() < 1e-7, "{i}: {}", g[i]);
        }
        tf.validity[81] = ValidityMask(ValidityMask::THINNED.0 | ValidityMask::PROTECTED.0);
        let g = of(&tf, &freqs);
        assert!(g[80].is_nan() && g[88].is_nan() && g[96].is_finite());
    }
}
