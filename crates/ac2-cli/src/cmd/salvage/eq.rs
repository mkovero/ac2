//! An old measurement's EQ what-if sets, made again on the measurement restored: each set's
//! realisation, Q reading, sections and bypass, and its "in the console" mark where the set
//! is as it was marked. The prediction a new set shows of the live curve is taken off again:
//! the old session's predictions are its math traces, restored with the others.

use std::collections::{HashMap, HashSet};

use ac2_client::Client;
use ac2_proto::Command;
use ac2_proto::model::{EqBody, EqEdit, EqSet, EqShape, Operand};
use ac2_proto::units::{EqSetId, MeasId, TraceId};

use super::super::meas::meas_call;

/// Old (measurement, set) → restored (measurement, set), and the old set's filter curve
/// (by the restored set's) for the traces that name it; `found`: the old sets found already
/// here rather than made by this run.
#[derive(Default)]
pub(super) struct EqIds {
    pub(super) sets: HashMap<(MeasId, EqSetId), (MeasId, EqSetId)>,
    pub(super) curves: HashMap<(MeasId, EqSetId), TraceId>,
    pub(super) found: HashSet<(MeasId, EqSetId)>,
}

/// Makes the sets `old` (of the old measurement `from`) again on `to`.
pub(super) async fn restore_sets(
    c: &Client,
    (from, to): (Option<MeasId>, MeasId),
    old: &[EqSet],
    trace_ids: &HashMap<TraceId, TraceId>,
    ids: &mut EqIds,
    notes: &mut Vec<String>,
) {
    // `to` is new: every set it holds is one made here.
    let mut made_here: Vec<EqSetId> = Vec::new();
    for s in old {
        let name = &s.body.name;
        let Some(body) = remap(&s.body, trace_ids) else {
            notes.push(format!(
                "EQ {name}: a section multiplies in a trace not restored: the set is not made \
                 again"
            ));
            continue;
        };
        let made = meas_call(
            c,
            Command::MeasEq {
                meas: to,
                edit: EqEdit::New {
                    name: Some(body.name.clone()),
                    realisation: Some(body.realisation),
                    peak_q: Some(body.peak_q),
                    sections: body.sections.clone(),
                },
            },
        )
        .await;
        let set = match made {
            Ok(m) => m.eq.iter().find(|n| !made_here.contains(&n.id)).cloned(),
            Err(e) => {
                notes.push(format!("EQ {name} not made again: {e}"));
                continue;
            }
        };
        let Some(set) = set else {
            notes.push(format!(
                "EQ {name} not made again: the daemon kept no new set"
            ));
            continue;
        };
        made_here.push(set.id);
        // Without the old measurement's id nothing of the old session can name the set.
        if let Some(from) = from {
            ids.sets.insert((from, s.id), (to, set.id));
            ids.curves.insert((from, s.id), set.trace);
        }
        let mut calls = vec![(
            "its new prediction taken off",
            EqEdit::Predict {
                set: set.id,
                curve: Operand::Meas { meas: to },
                on: false,
            },
        )];
        if !body.enabled {
            calls.push((
                "its bypass",
                EqEdit::Put {
                    set: set.id,
                    base: set.rev,
                    body: body.clone(),
                },
            ));
        }
        match &s.in_console {
            Some(snap) if snap.body == s.body => calls.push((
                "its console mark",
                EqEdit::Mark {
                    set: set.id,
                    clear: false,
                },
            )),
            Some(snap) => notes.push(format!(
                "EQ {name}: its console mark (as of edit {}) is not restored: the set was \
                 edited since; mark it again once the console holds it",
                snap.rev
            )),
            None => {}
        }
        for (what, edit) in calls {
            if let Err(e) = meas_call(c, Command::MeasEq { meas: to, edit }).await {
                notes.push(format!("EQ {name}: {what} not set: {e}"));
            }
        }
    }
}

/// `b` with the traces its sections multiply in by their restored ids; `None` when one was
/// not restored.
fn remap(b: &EqBody, trace_ids: &HashMap<TraceId, TraceId>) -> Option<EqBody> {
    let mut b = b.clone();
    for s in &mut b.sections {
        if let EqShape::Response { trace } = &mut s.shape {
            *trace = *trace_ids.get(trace)?;
        }
    }
    Some(b)
}
