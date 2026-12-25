//! Who owns what (`docs/design/measurement-tree.md`): every stored trace and every math
//! trace is listed under a measurement or in the imported group. The daemon keeps that
//! true — an owner always exists and is never a math trace — and `meas.delete` says what
//! becomes of what a measurement owns.

use ac2_proto::event::{Change, Patch};
use ac2_proto::model::layout::{EntryRef, PaneContent, RigRef};
use ac2_proto::model::{
    CurveRef, MeasConfig, MeasKind, Measurement, Operand, OwnedTraces, TraceOwner, TraceSource,
};
use ac2_proto::units::{MeasId, Rev, TraceId, WalkId};
use ac2_proto::{ProtoError, ReplyBody};

use super::Control;
use crate::util::{invalid, missing, refused};

/// Whether `new` is `old` with only a math trace's owner changed.
pub(super) fn owner_only(old: &MeasConfig, new: &MeasConfig) -> bool {
    match (&old.kind, &new.kind) {
        (MeasKind::Math { config: a }, MeasKind::Math { config: b }) => {
            let mut b = b.clone();
            b.owner = a.owner;
            old.name == new.name && *a == b
        }
        _ => false,
    }
}

impl Control {
    /// Refuses an owner that is not an existing measurement other than a math trace.
    pub(super) fn check_owner(&self, owner: TraceOwner) -> Result<(), ProtoError> {
        let Some(meas) = owner.meas() else {
            return Ok(());
        };
        let m = self
            .store
            .state()
            .measurements
            .iter()
            .find(|m| m.id == meas);
        match m.map(|m| &m.config.kind) {
            None => Err(missing(format!("no measurement {meas} to file it under"))),
            Some(MeasKind::Math { .. }) => Err(invalid(format!(
                "measurement {meas} is a math trace: math owns no traces"
            ))),
            Some(_) => Ok(()),
        }
    }

    /// A math trace's owner must be a measurement that can own it; and a measurement that
    /// owns stored traces or math traces cannot become a math trace (math owns nothing).
    pub(super) fn check_meas_owner(
        &self,
        own: Option<MeasId>,
        kind: &MeasKind,
    ) -> Result<(), ProtoError> {
        let MeasKind::Math { config } = kind else {
            return Ok(());
        };
        if own.is_some() && config.owner.meas() == own {
            return Err(invalid(
                "a math trace is listed under a measurement, not under itself",
            ));
        }
        self.check_owner(config.owner)?;
        if let Some(own) = own {
            let (traces, maths) = self.owned(own);
            if !traces.is_empty() || !maths.is_empty() {
                return Err(refused(format!(
                    "measurement {own} owns {} stored trace(s) and {} math trace(s): move them \
                     first (a math trace owns nothing)",
                    traces.len(),
                    maths.len()
                )));
            }
        }
        Ok(())
    }

    /// The stored traces and math traces `meas` owns.
    pub(super) fn owned(&self, meas: MeasId) -> (Vec<TraceId>, Vec<MeasId>) {
        let owner = TraceOwner::Meas { meas };
        let st = self.store.state();
        let traces = st
            .traces
            .iter()
            .filter(|t| t.edit.owner == owner)
            .map(|t| t.id)
            .collect();
        let maths = st
            .measurements
            .iter()
            .filter(
                |m| matches!(&m.config.kind, MeasKind::Math { config } if config.owner == owner),
            )
            .map(|m| m.id)
            .collect();
        (traces, maths)
    }

    /// The number of measurement `meas`'s next sweep, dynamics or level-steps run: past every run it
    /// has made (a stored run raises it, a deleted one never lowers it) and the number a
    /// loaded session had reached.
    pub(super) fn next_run_number(&self, meas: MeasId) -> u32 {
        self.next_run.get(&meas).copied().unwrap_or(1)
    }

    /// `meas`'s next run is numbered `n` or higher.
    pub(super) fn raise_next_run(&mut self, meas: MeasId, n: u32) {
        let e = self.next_run.entry(meas).or_insert(1);
        *e = (*e).max(n);
    }

    /// Called with every change before it is committed: a stored run moves its
    /// measurement's run counter past it; a deleted measurement's counter goes with it.
    pub(super) fn runs_committing(&mut self, change: &Change) {
        match change {
            Change::Trace(Patch::Set(t)) => {
                if let TraceSource::Sweep { meas, number, .. }
                | TraceSource::Dynamics { meas, number, .. }
                | TraceSource::LevelSteps { meas, number, .. } = &t.source
                {
                    self.raise_next_run(*meas, number.saturating_add(1));
                }
            }
            Change::Measurement(Patch::Deleted(id)) => {
                self.next_run.remove(id);
            }
            _ => {}
        }
    }

    /// After the commit of `change`: a deleted measurement's live curve or a deleted trace is
    /// no longer what any measurement's phase is referred to. Left named, the reference would
    /// resolve to nothing and the pane would quietly fall back to another curve while it
    /// still reads as referred; an id given out again would name a curve nobody chose. Each
    /// such measurement is committed with no reference, as `meas.phase_reference` would, so
    /// every client hears it. Returns the rev of the last change committed, if any.
    pub(super) fn drop_phase_references(&mut self, change: &Change) -> Option<Rev> {
        let gone = match change {
            Change::Measurement(Patch::Deleted(meas)) => CurveRef::Live { meas: *meas },
            Change::Trace(Patch::Deleted(trace)) => CurveRef::Trace { trace: *trace },
            _ => return None,
        };
        let naming: Vec<Measurement> = self
            .store
            .state()
            .measurements
            .iter()
            .filter(|m| m.phase_reference == Some(gone))
            .cloned()
            .collect();
        let mut rev = None;
        for mut m in naming {
            m.phase_reference = None;
            rev = Some(self.commit(Change::Measurement(Patch::Set(m))));
        }
        rev
    }

    /// `meas.delete`: the measurement goes; what it owns is kept under the imported group or
    /// deleted with it. Everything is checked first, so a refusal changes nothing.
    pub(super) fn meas_delete(
        &mut self,
        client: &crate::route::Peer,
        meas: MeasId,
        what: OwnedTraces,
    ) -> Result<ReplyBody, ProtoError> {
        let name = self.meas(meas)?.config.name.clone();
        if self.sweep.as_ref().is_some_and(|s| s.run.meas == meas)
            || self.dynamics.as_ref().is_some_and(|d| d.run.meas == meas)
            || self
                .level_steps
                .as_ref()
                .is_some_and(|d| d.run.meas == meas)
        {
            return Err(refused(format!(
                "a run of {name} is playing; stop it first"
            )));
        }
        let (traces, maths) = self.owned(meas);
        // Its EQ curves and predictions exist only with its sets: they always go.
        let (eq_traces, eq_maths) = self.eq_owned(meas);
        let traces: Vec<TraceId> = traces
            .into_iter()
            .filter(|t| !eq_traces.contains(t))
            .collect();
        let maths: Vec<MeasId> = maths
            .into_iter()
            .filter(|m| !eq_maths.contains(m))
            .collect();
        let (gone_traces, gone_maths): (Vec<TraceId>, Vec<MeasId>) = match what {
            OwnedTraces::Keep => (eq_traces.clone(), eq_maths.clone()),
            OwnedTraces::Delete => (
                traces.iter().chain(&eq_traces).copied().collect(),
                maths.iter().chain(&eq_maths).copied().collect(),
            ),
        };
        self.check_walk_meas_delete(meas, &gone_traces)?;
        for &m in &gone_maths {
            self.check_walk_meas_delete(m, &[])?;
        }
        // A math trace that stays must not lose an operand.
        let staying = self.store.state().measurements.iter().filter(|m| {
            m.id != meas
                && !gone_maths.contains(&m.id)
                && matches!(m.config.kind, MeasKind::Math { .. })
        });
        for m in staying {
            let MeasKind::Math { config } = &m.config.kind else {
                continue;
            };
            let lost = config.expr.operands().into_iter().find(|o| match o {
                Operand::Meas { meas: x } => *x == meas,
                Operand::Trace { trace } => gone_traces.contains(trace),
                Operand::Eq { meas: x, .. } => *x == meas,
            });
            if let Some(o) = lost {
                let what = match o {
                    Operand::Meas { .. } => name.clone(),
                    Operand::Trace { .. } | Operand::Eq { .. } => self.operand_name(o),
                };
                return Err(refused(format!(
                    "{what} is an operand of the math trace {}; edit it there first",
                    m.config.name
                )));
            }
        }

        // Nothing is left for its generator to play.
        self.stop_meas_gen(meas, Some(client));
        for id in &eq_maths {
            self.remove_meas(*id);
        }
        for id in &eq_traces {
            self.traces.remove(*id);
            self.commit(Change::Trace(Patch::Deleted(*id)));
        }
        match what {
            OwnedTraces::Keep => {
                for id in &traces {
                    if let Some(mut t) = self
                        .store
                        .state()
                        .traces
                        .iter()
                        .find(|t| t.id == *id)
                        .cloned()
                    {
                        t.edit.owner = TraceOwner::Imported;
                        // The imported group has one set of slots: a slot another of its
                        // traces holds is not taken from it.
                        let held = self.store.state().traces.iter().any(|o| {
                            o.id != t.id
                                && o.slot_holder() == t.slot_holder()
                                && o.edit.slot.is_some()
                                && o.edit.slot == t.edit.slot
                        });
                        if held {
                            t.edit.slot = None;
                        }
                        self.commit(Change::Trace(Patch::Set(t)));
                    }
                }
                for id in &maths {
                    if let Some(mut m) = self
                        .store
                        .state()
                        .measurements
                        .iter()
                        .find(|m| m.id == *id)
                        .cloned()
                        && let MeasKind::Math { config } = &mut m.config.kind
                    {
                        config.owner = TraceOwner::Imported;
                        self.commit(Change::Measurement(Patch::Set(m)));
                    }
                }
            }
            OwnedTraces::Delete => {
                // The math traces first: they may compute from the traces.
                for id in &maths {
                    self.remove_meas(*id);
                }
                for id in &traces {
                    self.traces.remove(*id);
                    self.commit(Change::Trace(Patch::Deleted(*id)));
                }
            }
        }
        tracing::info!(
            "measurement {meas} deleted; {} stored trace(s) and {} math trace(s) {}",
            traces.len(),
            maths.len(),
            match what {
                OwnedTraces::Keep => "moved to the imported group",
                OwnedTraces::Delete => "deleted with it",
            }
        );
        let rev = self.remove_meas(meas);
        let rev = self.prune_layouts().unwrap_or(rev);
        Ok(ReplyBody::Ack { rev })
    }

    /// The measurement whose group draws `what` of this rig, if a group draws it: a live
    /// curve its own measurement's (a math trace's, its owner's), a stored trace the
    /// measurement it is filed under.
    pub(super) fn drawn_by_group(&self, what: EntryRef) -> Option<MeasId> {
        let st = self.store.state();
        match what {
            EntryRef::Group { .. } => None,
            EntryRef::Live { meas } => {
                let m = st.measurements.iter().find(|m| m.id == meas)?;
                match &m.config.kind {
                    MeasKind::Math { config } => config.owner.meas(),
                    _ => Some(meas),
                }
            }
            EntryRef::Trace { trace } => {
                st.traces.iter().find(|t| t.id == trace)?.edit.owner.meas()
            }
        }
    }

    /// Drops from every stored layout (rig meters' too) the references of this rig to
    /// measurements, traces and walks that are gone; a graph pane left with no entry, or a
    /// meter or walk pane whose source went, holds nothing. Never against a client's view:
    /// another rig's references are that rig's to prune. The rev of the last change, if any.
    pub(super) fn prune_layouts(&mut self) -> Option<ac2_proto::units::Rev> {
        let st = self.store.state();
        let meas = |id: MeasId| st.measurements.iter().any(|o| o.id == id);
        let trace = |id: TraceId| st.traces.iter().any(|t| t.id == id);
        let walk = |id: WalkId| st.walks.iter().any(|w| w.id == id);
        let changed: Vec<Measurement> = st
            .measurements
            .iter()
            .filter_map(|m| {
                let mut l = m.layout.clone()?;
                let mut pruned = false;
                for c in l.contents_mut() {
                    let gone = match c {
                        PaneContent::Curves { entries } => {
                            let before = entries.len();
                            entries.retain(|e| {
                                e.rig != RigRef::ThisRig
                                    || match e.what {
                                        EntryRef::Group { meas: id }
                                        | EntryRef::Live { meas: id } => meas(id),
                                        EntryRef::Trace { trace: id } => trace(id),
                                    }
                            });
                            pruned |= entries.len() != before;
                            entries.is_empty()
                        }
                        PaneContent::Meter {
                            rig: RigRef::ThisRig,
                            meas: id,
                        } => !meas(*id),
                        PaneContent::Walk {
                            rig: RigRef::ThisRig,
                            walk: id,
                        } => !walk(*id),
                        _ => false,
                    };
                    if gone {
                        *c = PaneContent::Nothing;
                        pruned = true;
                    }
                }
                pruned.then(|| {
                    let mut m = m.clone();
                    m.layout = Some(l);
                    m
                })
            })
            .collect();
        let mut rev = None;
        for m in changed {
            rev = Some(self.commit(Change::Measurement(Patch::Set(m))));
        }
        rev
    }

    /// Stops measurement `id`'s job, drops what it published and its log, and deletes it.
    pub(super) fn remove_meas(&mut self, id: MeasId) -> ac2_proto::units::Rev {
        self.stop_job(id);
        self.s
            .outbox
            .clear(&ac2_proto::Subscription::Meas(id).prefix());
        // Its stage bins and its holds stand beside its streams.
        self.s.outbox.clear(format!("bins/{}/", id.0).as_bytes());
        self.s.outbox.clear(format!("hold/{}/", id.0).as_bytes());
        self.kept.unframed(id);
        self.drop_spl_log(id);
        self.drop_delay(id);
        self.commit(Change::Measurement(Patch::Deleted(id)))
    }
}
