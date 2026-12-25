//! The file names of traces already saved, so that a save works out only a changed trace's.
//!
//! A trace file is named by its content, and turning a store of long sweeps and spectra into
//! text takes seconds. The content is a function of the trace alone, so a trace that is the
//! same as when its file was named has that name still. Whether the file is there is not
//! remembered: a save looks for each one, as it does for a trace it has not seen before.

use std::collections::HashMap;

use ac2_proto::GridDef;
use ac2_proto::model::{DynamicsData, LevelStepsData, SweepData, TraceMeta, TransferIr};
use ac2_proto::units::TraceId;

use crate::columns::{Columns, StoredTrace};
use crate::shared::{Seen, Shared};

/// The file names of one save directory's traces, kept from save to save by whoever saves
/// there. Holds no trace arrays, so a deleted trace's memory is not kept.
#[derive(Debug, Default)]
pub struct TraceNames(HashMap<TraceId, Named>);

/// A trace as it was when its file was named.
#[derive(Debug)]
struct Named {
    file: String,
    facts: Facts,
    /// `facts` as JSON: `==` takes 0 and -0 for one number, and their texts differ.
    json: Vec<u8>,
    columns: Seen<Columns>,
    sweep: Option<Seen<SweepData>>,
    dynamics: Option<Seen<DynamicsData>>,
    ir: Option<Seen<TransferIr>>,
}

/// All of a trace that is not in shared arrays.
type Facts = (TraceMeta, GridDef, Option<Box<LevelStepsData>>);

fn seen<T>(v: Option<&Shared<T>>) -> Option<Seen<T>> {
    v.map(Shared::seen)
}

fn same<T>(was: Option<&Seen<T>>, is: Option<&Shared<T>>) -> bool {
    match (was, is) {
        (Some(w), Some(i)) => w.is(i),
        (None, None) => true,
        _ => false,
    }
}

impl TraceNames {
    /// The file `t` was saved as, when nothing of `t` changed since. A trace holding a NaN
    /// outside its arrays is never the same: it is written out again to be named.
    pub(super) fn of(&self, t: &StoredTrace) -> Option<&str> {
        let n = self.0.get(&t.meta.id)?;
        let (meta, grid, steps) = &n.facts;
        let unchanged = same(Some(&n.columns), Some(&t.columns))
            && same(n.sweep.as_ref(), t.sweep.as_ref())
            && same(n.dynamics.as_ref(), t.dynamics.as_ref())
            && same(n.ir.as_ref(), t.ir.as_ref())
            && *meta == t.meta
            && *grid == t.grid
            && *steps == t.level_steps
            && json(t).is_some_and(|j| j == n.json);
        unchanged.then_some(n.file.as_str())
    }

    /// `t` is saved as `file`.
    pub(super) fn put(&mut self, t: &StoredTrace, file: &str) {
        // Every field named, so that a new one is decided on here. The mic curves' points
        // are the manifest's, not the trace file's.
        let StoredTrace {
            meta,
            grid,
            columns,
            sweep,
            dynamics,
            level_steps,
            ir,
            mic_curve: _,
            crosstalk_mics: _,
        } = t;
        let Some(json) = json(t) else {
            self.0.remove(&meta.id);
            return;
        };
        self.0.insert(
            meta.id,
            Named {
                file: file.to_owned(),
                facts: (meta.clone(), grid.clone(), level_steps.clone()),
                json,
                columns: columns.seen(),
                sweep: seen(sweep.as_ref()),
                dynamics: seen(dynamics.as_ref()),
                ir: seen(ir.as_ref()),
            },
        );
    }

    /// Forgets the traces not among `traces`.
    pub(super) fn keep_only(&mut self, traces: &[StoredTrace]) {
        let ids: std::collections::HashSet<TraceId> = traces.iter().map(|t| t.meta.id).collect();
        self.0.retain(|id, _| ids.contains(id));
    }
}

fn json(t: &StoredTrace) -> Option<Vec<u8>> {
    serde_json::to_vec(&(&t.meta, &t.grid, &t.level_steps)).ok()
}
