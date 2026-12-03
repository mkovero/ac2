//! The cache of stored traces' display math between scenes: a stored trace's columns do
//! not change, so its display math is kept until something it depends on does.

use super::*;

/// What a stored trace's display math depends on beyond its name and colour.
#[derive(Debug)]
struct CacheKey {
    data: Arc<TraceData>,
    freqs: Vec<f64>,
    offset_db: f64,
    polarity: Polarity,
    shift_s: f64,
    relation: PhaseRelation,
    blank_below: Option<f32>,
    style: CoherenceStyle,
}

impl CacheKey {
    fn matches(
        &self,
        t: &TfTrace<'_>,
        data: &Arc<TraceData>,
        shift: (f64, PhaseRelation),
        style: &CoherenceStyle,
    ) -> bool {
        // The entry holds its `Arc`, so an equal pointer is the same, unchanged columns.
        Arc::ptr_eq(&self.data, data)
            && self.freqs == t.freqs
            && self.offset_db.to_bits() == t.offset_db.to_bits()
            && self.polarity == t.polarity
            && self.shift_s.to_bits() == shift.0.to_bits()
            && self.relation == shift.1
            && self.blank_below == t.blank_below
            && self.style == *style
    }
}

/// The trace's columns are its stored data's own (only then can they be keyed by it).
fn columns_of_stored(t: &TfTrace<'_>, data: &TraceData) -> bool {
    t.validity.is_none()
        && std::ptr::eq(t.mag_db, data.mag_db.as_slice())
        && t.phase_deg.map(<[f32]>::as_ptr) == data.phase_deg.as_deref().map(<[f32]>::as_ptr)
        && t.coherence.map(<[f32]>::as_ptr) == data.coherence.as_deref().map(<[f32]>::as_ptr)
}

/// Stored traces' display math from the previous scene. A stored trace's columns do not
/// change, so its unwrap, group delay and coherence opacity are worked out again only when
/// its data, edits, reference or the coherence style change — not on every frame a live
/// trace beside it moves. Entries not used by a scene are dropped. A clone starts empty.
///
/// It also keeps what peak tracking marked on each curve in the previous scene, so the
/// marks hold still from frame to frame ([`crate::spectrum::peaks::PeakTracker`]).
#[derive(Default)]
pub struct DisplayCache {
    traces: Mutex<Vec<(CacheKey, DisplayTrace)>>,
    extremes: Mutex<Vec<(TraceKey, crate::spectrum::peaks::ExtremeTracker)>>,
}

/// Curves whose marks are kept: a few transfer panes' worth, so the list stays small
/// while each pane's tracked curve keeps its marks.
const EXTREME_CURVES: usize = 8;

impl Clone for DisplayCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for DisplayCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.traces.lock().map_or(0, |v| v.len());
        write!(f, "DisplayCache({n})")
    }
}

impl DisplayCache {
    /// Stored traces whose display math is kept.
    pub fn len(&self) -> usize {
        self.traces.lock().map_or(0, |v| v.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `key`'s marks chosen again from a scene's `max` peaks and `min` dips: (peaks, dips),
    /// each in list order.
    pub(crate) fn track_extremes(
        &self,
        key: TraceKey,
        max: &[crate::spectrum::peaks::Peak],
        min: &[crate::spectrum::peaks::Peak],
    ) -> (
        Vec<crate::spectrum::peaks::Peak>,
        Vec<crate::spectrum::peaks::Peak>,
    ) {
        let mut all = self.extremes.lock().unwrap_or_else(|e| e.into_inner());
        let mut t = match all.iter().position(|(k, _)| *k == key) {
            Some(i) => all.remove(i).1,
            None => Default::default(),
        };
        t.update(max, min);
        let marks = t.tracked();
        let out = (marks.max.to_vec(), marks.min.to_vec());
        all.push((key, t));
        if all.len() > EXTREME_CURVES {
            all.remove(0);
        }
        out
    }

    /// Forgets every curve's marks: tracking off, the next start chooses afresh.
    pub(crate) fn clear_extremes(&self) {
        self.extremes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

/// Display math for every trace against the resolved reference; stored traces come from
/// `cache` when nothing they depend on changed.
pub fn display_traces(
    traces: &[TfTrace<'_>],
    cache: &DisplayCache,
    wanted_reference: Option<TraceKey>,
    style: &CoherenceStyle,
) -> (Option<PhaseReference>, Vec<DisplayTrace>) {
    let reference = resolve_reference(traces, wanted_reference);
    let mut old = cache.traces.lock().unwrap_or_else(|e| e.into_inner());
    let mut kept = Vec::new();
    let shown = traces
        .iter()
        .map(|t| {
            let Some(data) = t.stored.filter(|d| columns_of_stored(t, d)) else {
                return display_trace(t, reference.as_ref(), style);
            };
            let shift = phase_shift(t, reference.as_ref());
            let hit = old
                .iter()
                .position(|(k, _)| k.matches(t, data, shift, style));
            let (key, mut d) = match hit {
                Some(i) => old.swap_remove(i),
                None => (
                    CacheKey {
                        data: Arc::clone(data),
                        freqs: t.freqs.to_vec(),
                        offset_db: t.offset_db,
                        polarity: t.polarity,
                        shift_s: shift.0,
                        relation: shift.1,
                        blank_below: t.blank_below,
                        style: *style,
                    },
                    display_trace(t, reference.as_ref(), style),
                ),
            };
            d.key = t.key;
            d.name.clone_from(&t.name);
            d.color = t.color;
            d.freshness = t.freshness;
            d.smoothing = t.smoothing;
            kept.push((key, d.clone()));
            d
        })
        .collect();
    *old = kept;
    (reference, shown)
}
