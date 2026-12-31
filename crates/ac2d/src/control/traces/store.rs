//! What the stored traces hold beside their metadata, by trace id.

use std::collections::BTreeMap;

use ac2_core::mic_curve::Correction;
use ac2_proto::GridDef;
use ac2_proto::model::{DynamicsData, LevelStepsData, SweepData, TraceMicCurve, TransferIr};
use ac2_proto::units::TraceId;
use ac2_traces::columns::Columns;
use ac2_traces::shared::Shared;

/// Columns and grids of the stored traces, by id.
#[derive(Debug, Default)]
pub(crate) struct TraceStore {
    pub(super) data: BTreeMap<TraceId, (GridDef, Shared<Columns>)>,
    /// Distortion and IR of sweep traces.
    pub(super) sweeps: BTreeMap<TraceId, Shared<SweepData>>,
    /// The IR transfer traces were captured with.
    pub(super) irs: BTreeMap<TraceId, Shared<TransferIr>>,
    /// Mic curves applied after capture.
    pub(super) mic_curves: BTreeMap<TraceId, Correction>,
    /// Mic curves of sweep traces' crosstalk inputs, for a trace that has one.
    pub(super) crosstalk_mics: BTreeMap<TraceId, Vec<Option<Correction>>>,
    /// Step tables and envelopes of dynamics traces.
    pub(super) dynamics: BTreeMap<TraceId, Shared<DynamicsData>>,
    /// Tables of level-steps traces.
    pub(super) level_steps: BTreeMap<TraceId, Box<LevelStepsData>>,
    next_id: u32,
}

impl TraceStore {
    pub(crate) fn alloc(&mut self) -> TraceId {
        self.next_id = self.next_id.max(1);
        let id = TraceId(self.next_id);
        self.next_id += 1;
        id
    }

    pub(crate) fn insert(
        &mut self,
        id: TraceId,
        grid: GridDef,
        columns: Shared<Columns>,
        sweep: Option<Shared<SweepData>>,
        ir: Option<Shared<TransferIr>>,
        mic_curve: Option<Correction>,
    ) {
        self.next_id = self.next_id.max(id.0.saturating_add(1));
        self.data.insert(id, (grid, columns));
        match sweep {
            Some(s) => {
                self.sweeps.insert(id, s);
            }
            None => {
                self.sweeps.remove(&id);
            }
        }
        match ir {
            Some(i) => {
                self.irs.insert(id, i);
            }
            None => {
                self.irs.remove(&id);
            }
        }
        self.set_mic_curve(id, mic_curve);
    }

    pub(crate) fn set_mic_curve(&mut self, id: TraceId, c: Option<Correction>) {
        match c {
            Some(c) => {
                self.mic_curves.insert(id, c);
            }
            None => {
                self.mic_curves.remove(&id);
            }
        }
    }

    /// The mic curve of each of a sweep trace's crosstalk inputs, in the sweep's order.
    pub(crate) fn set_crosstalk_mics(&mut self, id: TraceId, mics: Vec<Option<Correction>>) {
        if mics.iter().any(Option::is_some) {
            self.crosstalk_mics.insert(id, mics);
        } else {
            self.crosstalk_mics.remove(&id);
        }
    }

    /// Puts a mic curve on the crosstalk input at `at` of a sweep trace, or takes it off. The
    /// sweep is replaced, not written in: whoever holds it (a save under way) keeps what it
    /// had, and the next save sees another one.
    pub(crate) fn put_crosstalk_mic(
        &mut self,
        id: TraceId,
        at: usize,
        put: Option<(Box<TraceMicCurve>, Correction)>,
    ) {
        let Some(s) = self.sweeps.get_mut(&id) else {
            return;
        };
        let mut new = SweepData::clone(s);
        let (named, k) = put.unzip();
        new.crosstalk[at].mic_curve = named;
        let mut mics = self.crosstalk_mics.remove(&id).unwrap_or_default();
        mics.resize(new.crosstalk.len(), None);
        mics[at] = k;
        *s = new.into();
        self.set_crosstalk_mics(id, mics);
    }

    /// A dynamics trace's step table and envelopes, set after its columns.
    pub(crate) fn set_dynamics(&mut self, id: TraceId, d: Option<impl Into<Shared<DynamicsData>>>) {
        match d {
            Some(d) => {
                self.dynamics.insert(id, d.into());
            }
            None => {
                self.dynamics.remove(&id);
            }
        }
    }

    /// A level-steps trace's table, set after its columns.
    pub(crate) fn set_level_steps(&mut self, id: TraceId, d: Option<Box<LevelStepsData>>) {
        match d {
            Some(d) => {
                self.level_steps.insert(id, d);
            }
            None => {
                self.level_steps.remove(&id);
            }
        }
    }

    pub(crate) fn remove(&mut self, id: TraceId) {
        self.data.remove(&id);
        self.dynamics.remove(&id);
        self.level_steps.remove(&id);
        self.sweeps.remove(&id);
        self.irs.remove(&id);
        self.mic_curves.remove(&id);
        self.crosstalk_mics.remove(&id);
    }

    pub(crate) fn clear(&mut self) {
        self.data.clear();
        self.dynamics.clear();
        self.level_steps.clear();
        self.sweeps.clear();
        self.irs.clear();
        self.mic_curves.clear();
        self.crosstalk_mics.clear();
    }

    pub(crate) fn get(&self, id: TraceId) -> Option<&(GridDef, Shared<Columns>)> {
        self.data.get(&id)
    }

    /// A level-steps trace's table.
    pub(crate) fn level_steps(&self, id: TraceId) -> Option<&LevelStepsData> {
        self.level_steps.get(&id).map(|d| &**d)
    }

    /// A dynamics trace's step table and envelopes.
    pub(crate) fn dynamics(&self, id: TraceId) -> Option<&DynamicsData> {
        self.dynamics.get(&id).map(|d| &**d)
    }

    /// A sweep trace's distortion, impulse response and room parameters.
    pub(crate) fn sweep(&self, id: TraceId) -> Option<&SweepData> {
        self.sweeps.get(&id).map(|s| &**s)
    }
}
