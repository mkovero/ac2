//! A session load against the open stream's inputs from other rigs. A load never changes
//! the open audio I/O; only opening or reopening it does. A session names another rig's
//! input by its slot in the stream it was saved from (`REMOTE_BASE + slot`) and keeps that
//! stream's table of slots, so each slot it names is looked up by rig and input in the
//! open stream's table: found, every reference to it moves to the slot that input has
//! there. Not found (or never in the saved table, so its rig is not known), it moves to a
//! slot no input of the stream and no other measurement holds: it reads nothing, as a
//! local input the stream does not capture, and never the input that now sits in its old
//! slot.
//!
//! An input moved to such a slot because the stream lacked it is remembered with the working
//! session: saved with it again under its rig and input, and placed on that input's slot,
//! every reference moving along, once audio I/O opens with it.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use ac2_proto::ProtoError;
use ac2_proto::event::{Change, Patch};
use ac2_proto::model::layout::{DynamicsSide, PaneContent, RigRef};
use ac2_proto::model::{
    MeasKind, MeasScope, PaneLayout, REMOTE_BASE, RemoteInput, TraceSource, remote_slot,
};
use ac2_proto::units::Rev;
use ac2_traces::session::Session as SessionData;

use super::Control;
use crate::util::invalid;

impl Control {
    /// Moves `data`'s remote input references onto the open stream's slots (module docs).
    /// With no stream open (nor one stopped and being reopened) nothing moves: the stream
    /// that opens next decides what a slot is. The inputs of the saved table the stream
    /// lacks, on the slots they moved to.
    pub(super) fn place_remote_inputs(
        &self,
        data: &mut SessionData,
    ) -> Result<Vec<RemoteInput>, ProtoError> {
        let open = match (&self.stream, self.recovery_config()) {
            (Some(rt), _) => &rt.open.config.remote_inputs,
            (None, Some(c)) => &c.remote_inputs,
            (None, None) => return Ok(Vec::new()),
        };
        // The rig meters stay through a load, and so do the slots they name.
        let mut held = BTreeSet::new();
        for m in &self.store.state().measurements {
            if m.config.scope == MeasScope::Rig {
                let mut kind = m.config.kind.clone();
                kind_channels(&mut kind, &mut |c| held.extend(remote_slot(*c)));
            }
        }
        let mut named = BTreeSet::new();
        each_channel(data, &mut |c| named.extend(remote_slot(*c)));
        let map = slot_map(&data.remote_inputs, open, &named, &held)?;
        let unplaced = data
            .remote_inputs
            .iter()
            .filter(|x| {
                !open
                    .iter()
                    .any(|o| o.rig == x.rig && o.channel == x.channel)
            })
            .filter_map(|x| {
                map.get(&x.slot)
                    .map(|&slot| RemoteInput { slot, ..x.clone() })
            })
            .collect();
        each_channel(data, &mut |c| {
            if let Some(to) = remote_slot(*c).and_then(|s| map.get(&s)) {
                *c = REMOTE_BASE + to;
            }
        });
        data.remote_inputs = open.clone();
        Ok(unplaced)
    }

    /// The remote input table a session is saved with: the open stream's, and each input
    /// remembered from a load on a slot the stream does not use.
    pub(super) fn remote_table(&self) -> Vec<RemoteInput> {
        let mut t = self
            .stream
            .as_ref()
            .map(|rt| rt.open.config.remote_inputs.clone())
            .unwrap_or_default();
        let extra: Vec<RemoteInput> = self
            .unplaced_inputs
            .iter()
            .filter(|u| !t.iter().any(|o| o.slot == u.slot))
            .cloned()
            .collect();
        t.extend(extra);
        t
    }

    /// Audio I/O just opened: each remembered input it has takes its slot there, every
    /// reference the working state holds to it moving along, so its measurements read it.
    pub(super) fn place_remembered_inputs(&mut self) {
        let Some(rt) = &self.stream else {
            return;
        };
        let open = &rt.open.config.remote_inputs;
        let mut map = BTreeMap::new();
        self.unplaced_inputs.retain(|u| {
            match open
                .iter()
                .find(|o| o.rig == u.rig && o.channel == u.channel)
            {
                Some(o) => {
                    map.insert(u.slot, o.slot);
                    false
                }
                None => true,
            }
        });
        if map.is_empty() {
            return;
        }
        tracing::info!(
            "{} remote input(s) the loaded session named are in the stream now",
            map.len()
        );
        self.move_live_slots(&map);
    }

    /// Moves every reference of the working state to a slot `map` names onto the slot it
    /// maps to: measurements and their panes, stored traces and walks.
    fn move_live_slots(&mut self, map: &BTreeMap<u16, u16>) {
        let changed = Cell::new(false);
        let mut mv = |c: &mut u16| {
            if let Some(to) = remote_slot(*c).and_then(|s| map.get(&s)) {
                *c = REMOTE_BASE + to;
                changed.set(true);
            }
        };
        for mut m in self.store.state().measurements.clone() {
            kind_channels(&mut m.config.kind, &mut mv);
            let config = changed.replace(false);
            if let Some(l) = &mut m.layout {
                layout_channels(l, &mut mv);
            }
            if config {
                // Its job reads another input: frames of the old one are not its.
                m.config_rev = Rev(self.store.rev().0 + 1);
            }
            if changed.replace(false) || config {
                self.commit(Change::Measurement(Patch::Set(m)));
            }
        }
        for mut t in self.store.state().traces.clone() {
            if let TraceSource::Sweep {
                reference_input,
                measurement_input,
                ..
            } = &mut t.source
            {
                mv(reference_input);
                mv(measurement_input);
            }
            let id = t.id;
            if changed.replace(false) {
                self.commit(Change::Trace(Patch::Set(t)));
            }
            if let Some(d) = self.traces.dynamics(id) {
                let mut d = d.clone();
                mv(&mut d.info.reference_input);
                for i in &mut d.inputs {
                    mv(&mut i.input);
                }
                if changed.replace(false) {
                    self.traces.set_dynamics(id, Some(Box::new(d)));
                }
            }
        }
        for mut w in self.store.state().walks.clone() {
            for m in &mut w.mics {
                mv(&mut m.input);
            }
            for p in &mut w.points {
                mv(&mut p.mic.input);
            }
            if changed.replace(false) {
                self.commit(Change::Walk(Patch::Set(w)));
            }
        }
    }
}

/// Where each slot in `named` moves: to the open stream's slot of the same rig's same
/// input; else past every slot the open stream has, the rig meters hold (`held`) and this
/// map gives, so that no two references that were apart come together.
fn slot_map(
    saved: &[RemoteInput],
    open: &[RemoteInput],
    named: &BTreeSet<u16>,
    held: &BTreeSet<u16>,
) -> Result<BTreeMap<u16, u16>, ProtoError> {
    let mut map = BTreeMap::new();
    let mut lost = Vec::new();
    for &s in named {
        let found = saved.iter().find(|x| x.slot == s).and_then(|x| {
            open.iter()
                .find(|o| o.rig == x.rig && o.channel == x.channel)
        });
        match found {
            Some(o) => {
                map.insert(s, o.slot);
            }
            None => lost.push(s),
        }
    }
    let top = open
        .iter()
        .map(|o| o.slot)
        .chain(held.iter().copied())
        .chain(map.values().copied())
        .max();
    let mut next = top.map_or(Some(0), |t| t.checked_add(1));
    for s in lost {
        let n = next
            .filter(|&n| n < REMOTE_BASE)
            .ok_or_else(|| invalid("every remote input slot of the stream is taken"))?;
        map.insert(s, n);
        next = n.checked_add(1);
    }
    Ok(map)
}

/// Calls `f` on every stream channel `data` names: measurements, their panes, SPL logs,
/// stored traces and walks.
fn each_channel(data: &mut SessionData, f: &mut dyn FnMut(&mut u16)) {
    for m in &mut data.measurements {
        kind_channels(&mut m.config.kind, f);
        if let Some(l) = &mut m.layout {
            layout_channels(l, f);
        }
    }
    for l in &mut data.spl_logs {
        f(&mut l.info.input);
    }
    for t in &mut data.traces {
        if let TraceSource::Sweep {
            reference_input,
            measurement_input,
            ..
        } = &mut t.meta.source
        {
            f(reference_input);
            f(measurement_input);
        }
        if let Some(d) = &mut t.dynamics {
            f(&mut d.info.reference_input);
            for i in &mut d.inputs {
                f(&mut i.input);
            }
        }
    }
    for w in &mut data.walks {
        for m in &mut w.mics {
            f(&mut m.input);
        }
        for p in &mut w.points {
            f(&mut p.mic.input);
        }
    }
}

fn kind_channels(kind: &mut MeasKind, f: &mut dyn FnMut(&mut u16)) {
    match kind {
        MeasKind::Spectrum { config } => f(&mut config.input),
        MeasKind::Rta { config } => f(&mut config.input),
        MeasKind::Spl { config } => f(&mut config.input),
        MeasKind::Transfer { config } => {
            f(&mut config.reference_input);
            f(&mut config.measurement_input);
        }
        MeasKind::Sweep { config } => {
            f(&mut config.reference_input);
            config.measurement_inputs.iter_mut().for_each(&mut *f);
        }
        MeasKind::Dynamics { config } => {
            f(&mut config.reference_input);
            config.measurement_inputs.iter_mut().for_each(&mut *f);
        }
        MeasKind::Math { .. } => {}
    }
}

/// A pane's inputs of this rig; another rig's inputs are that rig's channels.
fn layout_channels(l: &mut PaneLayout, f: &mut dyn FnMut(&mut u16)) {
    for p in l.panes_mut() {
        match &mut p.content {
            PaneContent::Inputs {
                rig: RigRef::ThisRig,
                inputs,
            } => inputs.iter_mut().for_each(&mut *f),
            PaneContent::Pair {
                rig: RigRef::ThisRig,
                left,
                right,
            } => {
                f(left);
                f(right);
            }
            _ => {}
        }
        for side in [&mut p.dynamics.a, &mut p.dynamics.b] {
            if let DynamicsSide::Curve {
                rig: RigRef::ThisRig,
                input,
                ..
            } = side
            {
                f(input);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::units::RigId;

    fn input(slot: u16, rig: u64, channel: u16) -> RemoteInput {
        RemoteInput {
            slot,
            rig: RigId(rig),
            rig_name: format!("rig{rig}"),
            channel,
        }
    }

    #[test]
    fn a_found_input_takes_its_open_slot_a_lost_one_a_free_slot() {
        let saved = [input(0, 2, 4), input(1, 2, 5), input(2, 3, 0)];
        let open = [input(0, 2, 0), input(1, 2, 4)];
        let named: BTreeSet<u16> = [0, 1, 2, 7].into();
        let held: BTreeSet<u16> = [4].into();
        let map = slot_map(&saved, &open, &named, &held).expect("slots");
        // rigB in 5 (saved slot 0) is in slot 1 now; the others are not in the stream and
        // go past slot 4 (a rig meter's), never onto slot 0 or 1.
        assert_eq!(map, [(0, 1), (1, 5), (2, 6), (7, 7)].into());
    }

    #[test]
    fn nothing_open_and_nothing_named_moves_nothing() {
        let map = slot_map(&[input(0, 2, 4)], &[], &BTreeSet::new(), &BTreeSet::new());
        assert!(map.expect("slots").is_empty());
    }
}
