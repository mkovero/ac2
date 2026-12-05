//! A salvage run twice: what a run before made is found and not made again. A measurement
//! is one a run before made only when everything a run sets on it that an operator would
//! notice is the same: settings, offset, delay and the names of its EQ sets (a measurement
//! the operator made again by hand under the same settings differs in one of them, or holds
//! nothing the old one did). A trace is one a run before imported only when it was imported
//! from the very file, whose name carries a hash of its content.

use std::collections::{BTreeSet, HashMap};

use ac2_proto::model::{MeasConfig, Measurement, State, TraceOwner, TraceSource};
use ac2_proto::units::{MeasId, TraceId};

use super::report::{Item, What};
use super::{eq, read};

/// Delays within this read the same: the daemon keeps a delay to a millionth of a sample,
/// and the manifest's JSON keeps it whole, so one a run before set reads back within far
/// less than this; a delay the operator set or found again differs by more.
const SAME_DELAY_S: f64 = 1e-6;

/// When an old measurement (`config`, its ids remapped) is one `here` a salvage run before
/// made, it is not made again, and what names it or its EQ sets (these by name) by old ids
/// follows the one here. Says so in its row, with what of the old one was not applied.
pub(super) fn already_here(
    m: &read::OldMeas,
    config: &MeasConfig,
    here: &State,
    (items, meas_ids, eq_ids): (&mut Vec<Item>, &mut HashMap<MeasId, MeasId>, &mut eq::EqIds),
) -> bool {
    let Some(same) = here
        .measurements
        .iter()
        .find(|h| differs(m, config, h, here).is_some_and(|d| d.is_empty()))
    else {
        return false;
    };
    if let Some(old) = m.old_id {
        meas_ids.insert(old, same.id);
        for s in &m.eq {
            if let Some(now) = same.eq.iter().find(|n| n.body.name == s.body.name) {
                eq_ids.sets.insert((old, s.id), (same.id, now.id));
                eq_ids.curves.insert((old, s.id), now.trace);
                eq_ids.found.insert((old, s.id));
            }
        }
    }
    let differs: Vec<&str> = [
        (m.colour.is_some() && m.colour != same.colour, "colour"),
        (m.layout.is_some() && m.layout != same.layout, "pane layout"),
        (m.curves.polarity != same.polarity, "polarity"),
        (
            m.curves.coherence_mask != same.coherence_mask,
            "coherence mask",
        ),
        (m.curves.visible != same.visible, "shown or hidden"),
        (m.running && !same.running, "running"),
    ]
    .into_iter()
    .filter_map(|(d, what)| d.then_some(what))
    .collect();
    let mut note = format!(
        "already here as measurement {} with the same settings, offset, delay and EQ sets \
         (salvaged before?): not made again",
        same.id.0
    );
    if !differs.is_empty() {
        note.push_str("; not applied from the old one: ");
        note.push_str(&differs.join(", "));
    }
    items.push(Item {
        what: What::Measurement,
        name: config.name.clone(),
        id: Some(same.id.0),
        restored: false,
        notes: vec![note],
    });
    true
}

/// When an old measurement (`config`) is made again beside one here of the same settings
/// that a run before did not make: what of it differs, for the new one's row.
pub(super) fn beside(m: &read::OldMeas, config: &MeasConfig, here: &State) -> Option<String> {
    here.measurements.iter().find_map(|h| {
        let d = differs(m, config, h, here)?;
        Some(format!(
            "made beside measurement {} of the same settings (differs in: {})",
            h.id.0,
            d.join(", ")
        ))
    })
}

/// What of a run's measurement `h` differs from the old one (offset, delay, EQ sets);
/// `None` when the settings do.
fn differs(
    m: &read::OldMeas,
    config: &MeasConfig,
    h: &Measurement,
    here: &State,
) -> Option<Vec<&'static str>> {
    if h.config != *config {
        return None;
    }
    let old_delay = m.delay.as_ref().map_or(0.0, |d| d.applied.0);
    let here_delay = here
        .delays
        .iter()
        .find(|d| d.meas == h.id)
        .map_or(0.0, |d| d.applied.0);
    let old_sets: BTreeSet<&str> = m.eq.iter().map(|s| s.body.name.as_str()).collect();
    let here_sets: BTreeSet<&str> = h.eq.iter().map(|s| s.body.name.as_str()).collect();
    Some(
        [
            (h.offset != m.curves.offset, "offset"),
            ((old_delay - here_delay).abs() >= SAME_DELAY_S, "delay"),
            (old_sets != here_sets, "EQ sets"),
        ]
        .into_iter()
        .filter_map(|(d, what)| d.then_some(what))
        .collect(),
    )
}

/// The trace `here` an old trace `t` is, when a salvage run before imported it: imported
/// from the same file (named by its content's hash) under its measurement found already
/// here, under the same name.
pub(super) fn trace_here(
    t: &read::OldTrace,
    meas_ids: &HashMap<MeasId, MeasId>,
    here: &State,
) -> Option<TraceId> {
    let TraceOwner::Meas { meas } = t.owner else {
        return None;
    };
    let now = *meas_ids.get(&meas)?;
    here.measurements.iter().find(|m| m.id == now)?;
    // The daemon keeps an upload's file name, not the folder it came from. Only a name a
    // session write gave (`<id>-<16 hex>.csv`, the hex a hash of the content) says what the
    // file holds; any other name is imported.
    let file = std::path::Path::new(&t.file).file_name()?.to_str()?;
    let (id, hash) = file.strip_suffix(".csv")?.split_once('-')?;
    let hashed = !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit());
    if !hashed {
        return None;
    }
    here.traces
        .iter()
        .find(|h| {
            h.edit.name == t.name
                && h.edit.owner == TraceOwner::Meas { meas: now }
                && matches!(
                    &h.source,
                    TraceSource::Imported { file_name, .. } if file_name == file
                )
        })
        .map(|h| h.id)
}
