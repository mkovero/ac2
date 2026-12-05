//! A salvage run twice: what a run before made is found by its settings (a measurement) or
//! its name under such a measurement (a trace), and is not made again.

use std::collections::HashMap;

use ac2_proto::model::{MeasConfig, Measurement, State, TraceOwner};
use ac2_proto::units::{MeasId, TraceId};

use super::report::{Item, What};
use super::{eq, read};

/// When an old measurement (`config`, its ids remapped) has the same settings as one `here`,
/// a salvage run before made it: not made again, and what names it or its EQ sets (these by
/// name) by old ids follows the one here. Says so in its row.
pub(super) fn already_here(
    m: &read::OldMeas,
    config: &MeasConfig,
    here: &[Measurement],
    (items, meas_ids, eq_ids): (&mut Vec<Item>, &mut HashMap<MeasId, MeasId>, &mut eq::EqIds),
) -> bool {
    let Some(same) = here.iter().find(|h| h.config == *config) else {
        return false;
    };
    if let Some(old) = m.old_id {
        meas_ids.insert(old, same.id);
        for s in &m.eq {
            if let Some(now) = same.eq.iter().find(|n| n.body.name == s.body.name) {
                eq_ids.sets.insert((old, s.id), (same.id, now.id));
                eq_ids.curves.insert((old, s.id), now.trace);
            }
        }
    }
    items.push(Item {
        what: What::Measurement,
        name: config.name.clone(),
        id: Some(same.id.0),
        restored: false,
        notes: vec![format!(
            "already here with the same settings as measurement {} (salvaged before?): not \
             made again, nothing of it set",
            same.id.0
        )],
    });
    true
}

/// The trace `here` an old trace `t` is, when a salvage run before imported it: of the
/// same name, under its measurement found already here.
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
    here.traces
        .iter()
        .find(|h| h.edit.name == t.name && h.edit.owner == TraceOwner::Meas { meas: now })
        .map(|h| h.id)
}
