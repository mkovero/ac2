//! The sweep traces the stimulus leaves: which ones a pane shows and compares.

use super::*;
use ac2_proto::model::TraceSource;

impl AppState {
    /// Sweep traces with their data, oldest first.
    pub fn sweep_traces(&self) -> Vec<(&TraceData, &GridDef)> {
        self.rig
            .traces
            .values()
            .filter(|(t, _)| t.meta.kind == TraceKind::Sweep && t.sweep.is_some())
            .map(|(t, g)| (t.as_ref(), g.as_ref()))
            .collect()
    }

    /// The runs of the group a sweep pane showing `shown` draws (its sweep measurement's),
    /// oldest first.
    fn group_sweeps(&self, shown: Option<&Measurement>) -> Vec<(&TraceData, &GridDef)> {
        let Some(group) = self.group_of_shown(shown) else {
            return Vec::new();
        };
        let ms = self.measurements();
        let mine = ac2_proto::model::TraceOwner::Meas { meas: group };
        self.sweep_traces()
            .into_iter()
            .filter(|(t, _)| ac2_scene::meas_list::group_of(&t.meta, &ms) == mine)
            .collect()
    }

    /// The run sweep pane `pane` shows, of its sweep measurement's group only: the selected
    /// trace when it is one of them, else the run of theirs selected last, else their
    /// newest. Never another measurement's run: that one is drawn only compared.
    pub fn pane_sweep(&self, pane: PaneId) -> Option<(&TraceData, &GridDef)> {
        self.sweep_shown_by(self.pane_meas(pane))
    }

    /// The run a sweep pane showing `shown` draws ([`Self::pane_sweep`]).
    fn sweep_shown_by(&self, shown: Option<&Measurement>) -> Option<(&TraceData, &GridDef)> {
        let runs = self.group_sweeps(shown);
        let find = |id: TraceId| runs.iter().find(|(t, _)| t.meta.id == id).copied();
        self.rig
            .selected_trace
            .and_then(find)
            .or_else(|| self.rig.sweep.shown.and_then(find))
            .or_else(|| runs.iter().max_by_key(|(t, _)| t.meta.id).copied())
    }

    /// The run "the sweep pane" shows, for what is about the kind rather than one pane (the
    /// sweep IR keys, Space's sweep): the focused sweep pane's, else the one focused last;
    /// with none on screen, what one would show.
    pub fn kind_sweep(&self) -> Option<(&TraceData, &GridDef)> {
        self.sweep_shown_by(self.kind_meas(PaneKind::Distortion))
    }

    /// The runs sweep pane `pane` draws behind its own, nearest first: the other levels of
    /// the run it shows (the same input's, newest first), each run entry, and the run each
    /// ticked sweep measurement's own sweep pane would draw. An imported run is no
    /// measurement's: it is not drawn until moved under one.
    pub fn compared_sweeps(&self, pane: PaneId) -> Vec<(&TraceData, &GridDef)> {
        if self.layout.kind(pane) != PaneKind::Distortion {
            return Vec::new();
        }
        let shown = self.pane_sweep(pane);
        let own = shown.map(|(t, _)| t.meta.id);
        let ms = self.measurements();
        let mut v: Vec<(&TraceData, &GridDef)> = shown
            .and_then(|(t, _)| run_and_input(&t.meta.source))
            .map(|key| {
                let mut levels: Vec<_> = self
                    .group_sweeps(self.pane_meas(pane))
                    .into_iter()
                    .filter(|(t, _)| {
                        Some(t.meta.id) != own && run_and_input(&t.meta.source) == Some(key)
                    })
                    .collect();
                levels.sort_by_key(|(t, _)| std::cmp::Reverse(t.meta.id));
                levels
            })
            .unwrap_or_default();
        for e in self.compared_into(pane) {
            let run = match e {
                ac2_proto::model::layout::EntryRef::Trace { trace } => self
                    .sweep_traces()
                    .into_iter()
                    .find(|(t, _)| t.meta.id == trace),
                ac2_proto::model::layout::EntryRef::Group { meas } => {
                    self.sweep_shown_by(self.meas(meas))
                }
                ac2_proto::model::layout::EntryRef::Live { .. } => None,
            };
            if let Some(r) = run
                && Some(r.0.meta.id) != own
                && ac2_scene::meas_list::group_of(&r.0.meta, &ms)
                    != ac2_proto::model::TraceOwner::Imported
                && !v.iter().any(|(t, _)| t.meta.id == r.0.meta.id)
            {
                v.push(r);
            }
        }
        v
    }

    /// V / Shift+V on the sweep pane: the next / previous stored sweep run, selected as a
    /// click on its row selects it (the sweep pane draws the selected run; the trace keys
    /// follow it; no other pane changes).
    pub(super) fn cycle_sweep(&mut self, d: i32) {
        let pane = self.layout.focus;
        let ids: Vec<TraceId> = self
            .group_sweeps(self.pane_meas(pane))
            .iter()
            .map(|(t, _)| t.meta.id)
            .collect();
        if ids.is_empty() {
            self.warn(ac2_scene::room::no_sweep_results(&self.new_sweep_key()));
            return;
        }
        let cur = self.pane_sweep(pane).map(|(t, _)| t.meta.id);
        let i = cur
            .and_then(|c| ids.iter().position(|x| *x == c))
            .unwrap_or(0) as i32;
        let id = ids[(i + d).rem_euclid(ids.len() as i32) as usize];
        self.select_trace(id);
        if let Some((t, _)) = self.pane_sweep(pane) {
            let name = trace_label(&t.meta);
            self.toast(format!("{name} selected"));
        }
    }
}

/// The measurement, run number and measured input of a sweep trace: the traces of one
/// run's levels share all three.
fn run_and_input(s: &TraceSource) -> Option<(MeasId, u32, u16)> {
    match s {
        TraceSource::Sweep {
            meas,
            number,
            measurement_input,
            ..
        } => Some((*meas, *number, *measurement_input)),
        _ => None,
    }
}
