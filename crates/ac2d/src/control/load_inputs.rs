//! The working session's table of other rigs' inputs, and a session load against the open
//! stream's. A load changes the open audio I/O only by the output sources its measurements
//! read ([`Control::load_output_sources`]); nothing leaves the stream at a load. A
//! session names another rig's input by a slot (`REMOTE_BASE + slot`) and keeps a table of
//! slot to rig and input. The working session holds that table whether or not a stream is
//! open, and a save writes it: a slot is only a number, the rig and input are what a
//! measurement reads.
//!
//! At a load over an open stream each slot the session names is looked up by rig and input
//! in the stream's table: found, every reference to it moves to the slot that input has
//! there. Not found (or never in the saved table, so its rig is not known), it moves to a
//! slot no input of the stream and no other measurement holds: it reads nothing, as a local
//! input the stream does not capture, and never the input that now sits in its old slot. At a
//! load with no stream open the slots stay as saved, and the whole table is kept.
//!
//! Each time audio I/O opens, every input of the table it has takes its slot there, every
//! reference moving along; one it lacks whose slot it gives another input moves to a slot
//! nothing holds, so its measurements never read that input nor take that input's
//! measurements along when they move. The table is then the stream's whole table and every
//! input of the table before that it lacks. An input leaves the table only at a load over
//! an open stream, when nothing the session names is on it, and at a new session.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use ac2_proto::event::{Change, Patch};
use ac2_proto::model::layout::{DynamicsSide, PaneContent, RigRef};
use ac2_proto::model::{
    ClockRelation, MeasKind, MeasScope, PaneLayout, REMOTE_BASE, RemoteInput, TraceSource,
    output_source, remote_slot,
};
use ac2_proto::units::Rev;
use ac2_proto::{ProtoError, SourceNotCaptured, Warning};
use ac2_scene::meter::output_source_name;
use ac2_traces::session::Session as SessionData;

use super::Control;
use crate::util::invalid;

impl Control {
    /// Moves `data`'s remote input references onto the open stream's slots (module docs) and
    /// returns the working session's table after the load: the stream's, and the inputs it
    /// lacks on the slots they moved to. With no stream open (nor one stopped and being
    /// reopened) the stream that opens next decides what a slot is, so the saved table is
    /// kept whole; only an input or reference on a slot a rig meter holds moves, past every
    /// slot the table and the session name, so the meter is not taken along when that
    /// input is placed and no two inputs of the table share a slot.
    pub(super) fn place_remote_inputs(
        &self,
        data: &mut SessionData,
    ) -> Result<Vec<RemoteInput>, ProtoError> {
        let open = match (&self.stream, self.recovery_config()) {
            (Some(rt), _) => Some(&rt.open.config.remote_inputs),
            (None, Some(c)) => Some(&c.remote_inputs),
            (None, None) => None,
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
        let table = match open {
            Some(open) => {
                let map = slot_map(&data.remote_inputs, open, &named, &held)?;
                let mut table = open.clone();
                table.extend(
                    data.remote_inputs
                        .iter()
                        .filter(|x| {
                            !open
                                .iter()
                                .any(|o| o.rig == x.rig && o.channel == x.channel)
                        })
                        .filter_map(|x| {
                            map.get(&x.slot)
                                .map(|&slot| RemoteInput { slot, ..x.clone() })
                        }),
                );
                move_channels(data, &map);
                table
            }
            None => {
                let mut taken: BTreeSet<u16> = named.union(&held).copied().collect();
                taken.extend(data.remote_inputs.iter().map(|x| x.slot));
                let clash = taken.intersection(&held).copied().collect();
                let map = slot_map(&data.remote_inputs, &[], &clash, &taken)?;
                move_channels(data, &map);
                data.remote_inputs
                    .iter()
                    .map(|x| RemoteInput {
                        slot: map.get(&x.slot).copied().unwrap_or(x.slot),
                        ..x.clone()
                    })
                    .collect()
            }
        };
        data.remote_inputs.clone_from(&table);
        Ok(table)
    }

    /// The outputs of this rig (zero-based) that `data`'s measurements read as sources
    /// (`OUT_BASE + n`) and the stream does not take yet: the load's reopen appends them, as
    /// `stream.edit` would, or, with the audio stopped, the configuration it is being
    /// reopened with. One the stream has no output for, the loopback's output (its loopback
    /// input captures it), any on a replay (a recording plays no outputs), and any when its
    /// inputs and outputs run on separate callbacks (an output column needs the capture's
    /// sample index, which only one callback gives) stays out: its measurement reads
    /// nothing, and the log says why. With no stream, none: the stream opened next decides
    /// its sources. Beside them, a warning for each output left out, for the load's reply;
    /// one added is said only once the stream opens with it.
    pub(super) fn load_output_sources(&self, data: &SessionData) -> (Vec<u16>, Vec<Warning>) {
        let open = match (&self.stream, self.recovery_open()) {
            (Some(rt), _) => &rt.open,
            (None, Some(o)) => o,
            (None, None) => return (Vec::new(), Vec::new()),
        };
        let cfg = &open.config;
        let mut wanted = BTreeSet::new();
        for m in &data.measurements {
            let mut kind = m.config.kind.clone();
            kind_channels(&mut kind, &mut |c| wanted.extend(output_source(*c)));
        }
        let have = crate::stream::output_sources(cfg);
        let mut add = Vec::new();
        let mut notes = Vec::new();
        for n in wanted.into_iter().filter(|n| !have.contains(n)) {
            let name = output_source_name(n);
            let (why, words) = if open.replay.is_some() {
                (SourceNotCaptured::Replay, "a recording plays no outputs")
            } else if n >= cfg.output_channels {
                (
                    SourceNotCaptured::NotAnOutput,
                    "it is not an output of the stream",
                )
            } else if cfg.loopback.is_some_and(|l| l.output == n) {
                (
                    SourceNotCaptured::LoopbackOutput,
                    "it is the loopback output",
                )
            } else if open.clock != ClockRelation::SingleCallback {
                (
                    SourceNotCaptured::SeparateClocks,
                    "the device's inputs and outputs run on separate callbacks",
                )
            } else {
                add.push(n);
                continue;
            };
            tracing::warn!("session load: {name} is not captured: {words}");
            notes.push(Warning::OutputSourceNotCaptured { output: n, why });
        }
        (add, notes)
    }

    /// The remote input table a session is saved with: the working session's.
    pub(super) fn remote_table(&self) -> Vec<RemoteInput> {
        self.remote_inputs.clone()
    }

    /// Audio I/O just opened: each input of the working session's table it has takes its
    /// slot there, every reference the working state holds to it moving along, so its
    /// measurements read it. One it lacks whose slot it gives another input moves to a slot
    /// nothing holds and stays in the table: its measurements must read nothing, never that
    /// input, and the measurements made on that input must not follow it when it appears
    /// later.
    pub(super) fn place_remembered_inputs(&mut self) {
        let Some(rt) = &self.stream else {
            return;
        };
        let open = rt.open.config.remote_inputs.clone();
        let mut map = BTreeMap::new();
        let mut parked = Vec::new();
        for u in std::mem::take(&mut self.remote_inputs) {
            match open
                .iter()
                .find(|o| o.rig == u.rig && o.channel == u.channel)
            {
                Some(o) if o.slot != u.slot => {
                    map.insert(u.slot, o.slot);
                }
                Some(_) => {}
                None => parked.push(u),
            }
        }
        let placed = map.len();
        if parked.iter().any(|u| open.iter().any(|o| o.slot == u.slot)) {
            // The whole map is known before anything moves, so a slot freed by one move and
            // taken by another never carries both inputs' references.
            let mut used = self.live_slots();
            used.extend(open.iter().map(|o| o.slot));
            used.extend(parked.iter().map(|u| u.slot));
            used.extend(map.values().copied());
            for u in &mut parked {
                if !open.iter().any(|o| o.slot == u.slot) {
                    continue;
                }
                let Some(n) = fresh_slot(&used) else {
                    tracing::warn!(
                        "no free remote input slot to move {} input {} off slot {}",
                        u.rig_name,
                        u32::from(u.channel) + 1,
                        u.slot
                    );
                    continue;
                };
                used.insert(n);
                map.insert(u.slot, n);
                u.slot = n;
            }
        }
        let before = std::mem::replace(&mut self.remote_inputs, open);
        self.remote_inputs.extend(parked);
        if self.remote_inputs != before {
            // A table change moves no reference by itself: the autosave must still keep
            // which input each slot is.
            self.autosave_changed();
        }
        if map.is_empty() {
            return;
        }
        if placed > 0 {
            tracing::info!(
                "{placed} remote input(s) of the working session moved to their slot in the stream"
            );
        }
        if map.len() > placed {
            tracing::info!(
                "{} remote input(s) the stream lacks moved off a slot it gives another input",
                map.len() - placed
            );
        }
        self.move_live_slots(&map);
    }

    /// Every remote input slot a reference of the working state names: measurements and
    /// their panes, stored traces and walks; the same references [`Self::move_live_slots`]
    /// moves. An SPL log names its meter's input, so the meter covers it.
    fn live_slots(&self) -> BTreeSet<u16> {
        let mut used = BTreeSet::new();
        let mut add = |c: &mut u16| used.extend(remote_slot(*c));
        let st = self.store.state();
        for m in &st.measurements {
            let mut m = m.clone();
            kind_channels(&mut m.config.kind, &mut add);
            if let Some(l) = &mut m.layout {
                layout_channels(l, &mut add);
            }
        }
        for t in &st.traces {
            if let TraceSource::Sweep {
                reference_input,
                measurement_input,
                ..
            } = &t.source
            {
                add(&mut reference_input.clone());
                add(&mut measurement_input.clone());
            }
            if let Some(d) = self.traces.dynamics(t.id) {
                add(&mut d.info.reference_input.clone());
                for i in &d.inputs {
                    add(&mut i.input.clone());
                }
            }
            if let Some(d) = self.traces.level_steps(t.id) {
                add(&mut d.info.reference_input.clone());
                for i in &d.inputs {
                    add(&mut i.input.clone());
                }
            }
        }
        for w in &st.walks {
            for m in &w.mics {
                add(&mut m.input.clone());
            }
            for p in &w.points {
                add(&mut p.mic.input.clone());
            }
        }
        used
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
            if let Some(d) = self.traces.level_steps(id) {
                let mut d = d.clone();
                mv(&mut d.info.reference_input);
                for i in &mut d.inputs {
                    mv(&mut i.input);
                }
                if changed.replace(false) {
                    self.traces.set_level_steps(id, Some(Box::new(d)));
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

/// A slot not in `used`: past every slot in it, else the lowest free one.
fn fresh_slot(used: &BTreeSet<u16>) -> Option<u16> {
    let top = used.last().map_or(0, |&t| t.saturating_add(1));
    (top..REMOTE_BASE)
        .chain(0..top.min(REMOTE_BASE))
        .find(|s| !used.contains(s))
}

/// Moves every reference of `data` to a slot `map` names onto the slot it maps to.
fn move_channels(data: &mut SessionData, map: &BTreeMap<u16, u16>) {
    each_channel(data, &mut |c| {
        if let Some(to) = remote_slot(*c).and_then(|s| map.get(&s)) {
            *c = REMOTE_BASE + to;
        }
    });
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
        if let Some(d) = &mut t.level_steps {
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
        MeasKind::LevelSteps { config } => {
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
