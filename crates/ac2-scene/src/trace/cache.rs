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
#[derive(Default)]
pub struct DisplayCache {
    traces: Mutex<Vec<(CacheKey, DisplayTrace)>>,
}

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
