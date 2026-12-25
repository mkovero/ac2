//! The group delay in transfer frames, while a client asks for it ([`Topic::GroupDelay`]).
//!
//! Added where the frames wait to be sent, not where they are formed: a measurement that has
//! stopped forms none, and its curve is still drawn. It is calculated from the values the
//! frame carries, so what is read of it is what its phase says.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ac2_core::group_delay::{Column, Columns, group_delay};
use ac2_proto::frame::{FrameData, TfFrame, ValidityMask};
use ac2_proto::grid::{GridDef, GridId};
use ac2_proto::model::Smoothing;
use ac2_proto::units::MeasId;
use ac2_proto::{CodedFrame, Stream, Topic};

use crate::io::{Interest, Slots};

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

/// Adds group delays to the frames waiting to be sent.
#[derive(Debug)]
pub(crate) struct GroupDelays {
    grids: Grids,
    /// Column frequencies of the grids met.
    freqs: HashMap<GridId, Vec<f64>>,
    /// The measurements asked for, as of this [`Interest::generation`].
    asked: Option<(u64, Vec<MeasId>)>,
}

impl GroupDelays {
    pub(crate) fn new(grids: Grids) -> Self {
        Self {
            grids,
            freqs: HashMap::new(),
            asked: None,
        }
    }

    /// Adds it to every newest `tf` it is asked for and that has none yet: one that just
    /// came, or one standing since before it was asked for.
    pub(crate) fn add(&mut self, slots: &mut Slots, interest: &Interest) {
        // Read before the subscriptions are, so the answer is never older than the count.
        let generation = interest.generation();
        if self.asked.as_ref().is_none_or(|(g, _)| *g != generation) {
            self.asked = Some((generation, interest.group_delays()));
        }
        let Self {
            grids,
            freqs,
            asked,
        } = self;
        for &meas in asked.iter().flat_map(|(_, m)| m) {
            let topic = Topic::Data {
                meas,
                stream: Stream::Tf,
            };
            if let Some(f) = slots.get(&topic).and_then(|f| with(f, grids, freqs)) {
                slots.replace(f);
            }
        }
    }
}

/// `f` with its group delay; `None` when it has it already.
fn with(
    f: &CodedFrame,
    grids: &Grids,
    freqs: &mut HashMap<GridId, Vec<f64>>,
) -> Option<CodedFrame> {
    if f.has_group_delay() {
        return None;
    }
    let id = f.stamp.grid_id?;
    let freqs = match freqs.entry(id) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => e.insert(grids.get(id)?.centres()),
    };
    let FrameData::Tf(tf) = f.to_frame().ok()?.data else {
        return None;
    };
    let g: Vec<f32> = of(&tf, freqs).into_iter().map(|g| g as f32).collect();
    f.with_group_delay(&g)
}

/// Group delay of `tf`'s columns, at `freqs`, seconds.
fn of(tf: &TfFrame, freqs: &[f64]) -> Vec<f64> {
    let joined = tf.meta.unresolved.as_deref().unwrap_or_default();
    // Inside an unresolved range the columns without a bin of their own lie between
    // estimates; anywhere else, or for any other reason, an empty column is a gap.
    let column = |i: usize| match tf.validity[i] {
        ValidityMask::NONE if tf.mag[i].is_finite() => Column::Value,
        ValidityMask::THINNED
            if joined
                .iter()
                .any(|r| (r.lo_hz.0..=r.hi_hz.0).contains(&freqs[i])) =>
        {
            Column::Thinned
        }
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
