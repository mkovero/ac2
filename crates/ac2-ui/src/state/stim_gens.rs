//! The rig's generators as this app works them. The bar shows one generator (the focused
//! measurement's, else the selected one's, else this client's own ad-hoc one); Space and
//! Enter act on it alone, while the others play on and sit as chips. What was sent for a
//! generator and is not yet answered is kept per generator, so an answer for one never
//! moves another; the phase the bar's keys read ([`Stimulus::phase`]) is the shown one's,
//! and a generator the bar leaves keeps its own until it is shown again.

use std::collections::BTreeMap;

use ac2_proto::model::{GenKey, GenState};
use ac2_scene::stim_bar::OtherGen;

use super::*;
use crate::conn::GenRef;

/// One generator's requests on their way, while the bar shows another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KeyDue {
    pub(super) phase: StimPhase,
    pub(super) arms_due: u32,
    /// The generator revision of its newest answer: a mirror below it is older.
    pub(super) rev: Option<Rev>,
}

/// The generator the bar shows, and every other one with something on its way.
#[derive(Debug, Default)]
pub(crate) struct GenBook {
    pub(super) shown: GenRef,
    /// The shown generator's newest answer's revision: a mirror below it is older.
    pub(super) shown_rev: Option<Rev>,
    /// A mirror has shown the shown generator armed or playing since the bar took it: only
    /// then does one without it say the daemon ended it.
    pub(super) shown_seen: bool,
    pub(super) parked: BTreeMap<GenRef, KeyDue>,
}

/// A phase the daemon has not answered yet.
fn in_flight(p: StimPhase) -> bool {
    matches!(
        p,
        StimPhase::Arming | StimPhase::FireRequested | StimPhase::Stopping
    )
}

/// The phase the mirror's state of a generator says.
pub(super) fn mirrored_phase(s: Option<&GenState>) -> StimPhase {
    match s {
        Some(s) if s.firing => StimPhase::Firing,
        Some(s) if s.armed => StimPhase::Armed,
        _ => StimPhase::Idle,
    }
}

impl AppState {
    /// The generator the bar shows: a sweep's or dynamics run's set up or on its view, else
    /// the measurement whose stimulus the bar shows, else this client's own.
    pub(super) fn bar_gen(&self) -> GenRef {
        if let Some(p) = &self.rig.sweep.plan {
            return GenRef::meas(p.meas);
        }
        if let Some(p) = &self.rig.dynamics_run.plan {
            return GenRef::meas(p.meas);
        }
        if let Some(p) = &self.rig.steps_run.plan {
            return GenRef::meas(p.meas);
        }
        if self.sweep_view() {
            if let Some(m) = self.sweep_meas() {
                return GenRef::meas(m.id);
            }
        } else if self.layout.focus_kind() == PaneKind::Dynamics
            && let Some(m) = self.pane_meas(self.layout.focus)
        {
            return GenRef::meas(m.id);
        }
        match &self.rig.stimulus.bound {
            Some(b) => GenRef::meas(b.meas),
            None => GenRef::Own,
        }
    }

    /// This client's own generator's key: named by its lease, once known.
    pub(super) fn own_gen_key(&self) -> Option<GenKey> {
        let lease = self.rig.due.lease.lease.or_else(|| {
            let g = &self.daemon()?.generator;
            gen_mirror::own_lease(g, self.my_client_id()).map(|l| l.lease)
        })?;
        Some(GenKey::Adhoc { lease })
    }

    /// `r`'s key, once known.
    pub(super) fn gen_key(&self, r: GenRef) -> Option<GenKey> {
        match r {
            GenRef::Key(k) => Some(k),
            GenRef::Own => self.own_gen_key(),
        }
    }

    /// The mirror's state of generator `r`: `None` when neither armed nor firing.
    pub(super) fn gen_state(&self, r: GenRef) -> Option<&GenState> {
        let k = self.gen_key(r)?;
        self.daemon()?.generator.gen_of(k)
    }

    /// The generator the bar shows as the mirror has it.
    pub(super) fn shown_gen_state(&self) -> Option<&GenState> {
        self.gen_state(self.rig.due.gens.shown)
    }

    /// Measurement `meas`'s generator `(armed, firing)` as the mirror has it.
    pub(super) fn meas_gen(&self, meas: MeasId) -> (bool, bool) {
        self.gen_state(GenRef::meas(meas))
            .map_or((false, false), |s| (s.armed || s.firing, s.firing))
    }

    /// After every message: the bar's keys read the generator it shows now. One it leaves
    /// keeps what is on its way; one it comes to takes what it kept, else the mirror's.
    pub(super) fn follow_shown_gen(&mut self) {
        let to = self.bar_gen();
        let from = self.rig.due.gens.shown;
        if to == from {
            return;
        }
        let s = &mut self.rig.stimulus;
        let book = &mut self.rig.due.gens;
        if s.phase != StimPhase::Idle {
            book.parked.insert(
                from,
                KeyDue {
                    phase: s.phase,
                    arms_due: s.arms_due,
                    rev: book.shown_rev,
                },
            );
        }
        s.stopped_unmirrored = false;
        s.stop_rev = None;
        s.stop_transfers = false;
        s.stop_announced = false;
        book.shown = to;
        book.shown_seen = false;
        let kept = book.parked.remove(&to);
        let mirror_rev = self.daemon().map(|d| d.generator.rev);
        let mirrored = mirrored_phase(self.gen_state(to));
        let (phase, arms_due, rev) = match kept {
            // A fire the mirror shows done since is answered.
            Some(k)
                if (in_flight(k.phase)
                    && !(k.phase == StimPhase::FireRequested
                        && mirrored == StimPhase::Firing
                        && mirror_rev > k.rev))
                    || mirror_rev.is_none_or(|m| k.rev.is_some_and(|r| m < r)) =>
            {
                (k.phase, k.arms_due, k.rev)
            }
            _ => (mirrored, 0, mirror_rev),
        };
        let s = &mut self.rig.stimulus;
        s.phase = phase;
        s.arms_due = arms_due;
        if phase == StimPhase::Idle {
            s.sounding_since = None;
        }
        self.rig.due.gens.shown_rev = rev;
    }

    /// After every mirror: with nothing of this app's on its way, the shown generator is as
    /// the daemon has it, whoever armed, fired or stopped it. A run's phases are its own.
    pub(super) fn follow_shown_mirror(&mut self) {
        if self.shown_gen_state().is_some_and(|g| g.armed || g.firing) {
            self.rig.due.gens.shown_seen = true;
        }
        let s = &self.rig.stimulus;
        if in_flight(s.phase)
            || s.arms_due > 0
            || s.stopped_unmirrored
            || self.rig.sweep.run.is_some()
            || self.rig.dynamics_run.run.is_some()
            || self.rig.steps_run.run.is_some()
            || self.rig.sweep.releasing
        {
            return;
        }
        let Some(rev) = self.daemon().map(|d| d.generator.rev) else {
            return;
        };
        if self.rig.due.gens.shown_rev.is_some_and(|r| rev <= r) {
            return;
        }
        let shown = self.rig.due.gens.shown;
        let now = mirrored_phase(self.shown_gen_state());
        let was = self.rig.stimulus.phase;
        // A run set up is armed under its own settings: that it plays, whoever fired it, and
        // its end are followed.
        let planned = self.run_planned();
        let armed = now == StimPhase::Armed && was != StimPhase::Firing;
        let unseen = now == StimPhase::Idle && !self.rig.due.gens.shown_seen;
        if now == was || (planned && (armed || unseen)) {
            return;
        }
        if now == StimPhase::Idle && planned {
            self.disarmed_by_daemon();
            return;
        }
        if now == StimPhase::Idle {
            // This client's own ends only by the daemon (a lowered max, an expiry): said.
            // Another's may have been stopped by anyone; only a lowered max is said.
            let max = self
                .ceiling()
                .is_some_and(|c| self.rig.stimulus.level.0 > c.0);
            if shown == GenRef::Own || max {
                self.disarmed_by_daemon();
            } else {
                self.rig.stimulus_idle();
            }
            return;
        }
        self.rig.stimulus.phase = now;
    }

    /// The answer for generator `r`: the shown one's moves the bar; another's moves only
    /// what is kept for it.
    pub(super) fn stim_for(&mut self, r: GenRef, ev: StimEvent, out: &mut Vec<Request>) {
        self.stop_answered(Some(r), &ev);
        let run = matches!(
            ev,
            StimEvent::SweepStarted(_)
                | StimEvent::DynamicsStarted(_)
                | StimEvent::SweepStored { .. }
        );
        if r == self.rig.due.gens.shown || run {
            self.stim_event(ev, out);
            return;
        }
        if r == GenRef::Own {
            self.own_answered_aside(&ev);
        }
        // The bar has moved on; the panes of the measurement whose run was refused say so.
        if let (StimEvent::Failed { call, why, msg }, GenRef::Key(GenKey::Meas { meas })) = (&ev, r)
        {
            let arm = *call == StimCall::Arm
                && self
                    .rig
                    .due
                    .gens
                    .parked
                    .get(&r)
                    .is_some_and(|k| k.phase == StimPhase::Arming && k.arms_due <= 1);
            if arm || (run_refused::run_call(*call) && *why != StimRefusal::NoAnswer) {
                self.run_call_refused(meas, *why, msg);
            }
        }
        // Nobody answered: nothing is on its way any more, and it is as the mirror has it.
        if let StimEvent::Failed {
            call,
            why: StimRefusal::NoAnswer,
            msg,
        } = &ev
            && (*call == StimCall::Fire || run_refused::run_call(*call))
        {
            self.rig.due.gens.parked.remove(&r);
            if !self.gen_state(r).is_some_and(|s| s.firing) {
                self.not_confirmed(r, ac2_scene::stim_bar::fire_unconfirmed(msg));
            }
            return;
        }
        let book = &mut self.rig.due.gens;
        let Some(k) = book.parked.get_mut(&r) else {
            if let StimEvent::Failed { why, msg, .. } = &ev {
                self.stim_refused(*why, msg);
            }
            return;
        };
        match ev {
            StimEvent::Armed(g) => {
                k.arms_due = k.arms_due.saturating_sub(1);
                if k.arms_due == 0 && k.phase == StimPhase::Arming {
                    k.phase = StimPhase::Armed;
                }
                k.rev = k.rev.max(Some(g.rev));
            }
            StimEvent::Fired(g) => {
                if k.phase == StimPhase::FireRequested {
                    k.phase = StimPhase::Firing;
                }
                k.rev = k.rev.max(Some(g.rev));
            }
            StimEvent::Stopped(rev) => {
                if k.phase == StimPhase::Stopping {
                    book.parked.remove(&r);
                } else {
                    k.rev = k.rev.max(rev.map(|g| g.rev));
                }
            }
            StimEvent::Failed { call, why, msg } => {
                match call {
                    StimCall::Arm => {
                        k.arms_due = k.arms_due.saturating_sub(1);
                        if k.arms_due == 0 && k.phase == StimPhase::Arming {
                            book.parked.remove(&r);
                        }
                    }
                    StimCall::Fire if k.phase == StimPhase::FireRequested => {
                        k.phase = StimPhase::Armed;
                    }
                    StimCall::Stop if k.phase == StimPhase::Stopping => {
                        book.parked.remove(&r);
                    }
                    _ => {}
                }
                self.stim_refused(why, &msg);
            }
            _ => {}
        }
    }

    /// An answer of this client's own generator's while the bar shows another: its lease
    /// and its changes counted, as when shown.
    fn own_answered_aside(&mut self, ev: &StimEvent) {
        let me = self.my_client_id().cloned();
        let lease = &mut self.rig.due.lease;
        match ev {
            StimEvent::Armed(g) => {
                lease.lease = gen_mirror::own_lease(g, me.as_ref()).map(|l| l.lease);
                lease.know(g);
            }
            StimEvent::Fired(g) => {
                lease.know(g);
            }
            StimEvent::Set(g) => {
                lease.sets_in_flight = lease.sets_in_flight.saturating_sub(1);
                lease.know(g);
            }
            StimEvent::Failed {
                call: StimCall::Set,
                ..
            } => lease.sets_in_flight = lease.sets_in_flight.saturating_sub(1),
            _ => {}
        }
    }

    /// A stimulus call refused: said.
    pub(super) fn stim_refused(&mut self, why: StimRefusal, msg: &str) {
        self.fault(self.stim_refusal(why, msg));
    }

    /// Why a stimulus call was refused, an owned output by its name and its owner's.
    pub(super) fn stim_refusal(&self, why: StimRefusal, msg: &str) -> String {
        match why {
            StimRefusal::OutputOwned { output, owner } => {
                let labels = self.daemon().map(|s| s.outputs.clone()).unwrap_or_default();
                let label = format!(
                    "output {}",
                    ac2_scene::rig::stimulus_outputs(&[output], &labels).trim_start_matches("out ")
                );
                let name = match owner {
                    GenKey::Meas { meas } => Some(self.meas(meas).map_or_else(
                        || format!("measurement {}", meas.0),
                        |m| m.config.name.clone(),
                    )),
                    GenKey::Adhoc { .. } => None,
                };
                ac2_scene::stim_bar::output_owned(&label, name.as_deref())
            }
            _ => ac2_scene::stim_bar::refused(msg),
        }
    }

    /// A stop of every generator of the rig sent: each one kept waits for it too.
    pub(super) fn all_stopping(&mut self) {
        for k in self.rig.due.gens.parked.values_mut() {
            k.phase = StimPhase::Stopping;
            k.arms_due = 0;
        }
    }

    /// The stop of every generator of the rig answered: nothing kept waits any more.
    pub(super) fn all_stopped(&mut self) {
        self.rig.due.gens.parked.clear();
    }

    /// Every armed or playing generator of the rig shown but the one the bar shows, in the
    /// measurement list's order, ad-hoc ones last.
    pub fn other_gens(&self) -> Vec<OtherGen<'_>> {
        let Some(d) = self.daemon() else {
            return Vec::new();
        };
        let shown = self.gen_key(self.rig.due.gens.shown);
        let order = |k: &GenKey| match k {
            GenKey::Meas { meas } => d
                .measurements
                .iter()
                .position(|m| m.id == *meas)
                .unwrap_or(usize::MAX - 1),
            GenKey::Adhoc { .. } => usize::MAX,
        };
        let mut gens: Vec<&GenState> = d
            .generator
            .generators
            .iter()
            .filter(|g| (g.armed || g.firing) && Some(g.key) != shown)
            .collect();
        gens.sort_by_key(|g| order(&g.key));
        gens.into_iter()
            .map(|g| OtherGen {
                name: match g.key {
                    GenKey::Meas { meas } => d
                        .measurements
                        .iter()
                        .find(|m| m.id == meas)
                        .map(|m| m.config.name.as_str()),
                    GenKey::Adhoc { .. } => None,
                },
                key: g.key,
                firing: g.firing,
                level: gen_mirror::Mirrored::of(g, Some(d)).map_or(Dbfs(f64::NAN), |m| m.level),
            })
            .collect()
    }

    /// The outputs another generator than the shown one plays on, by its measurement's
    /// name (`None`: an ad-hoc generator).
    pub fn owned_outputs(&self) -> Vec<(u16, Option<String>)> {
        self.other_gens()
            .into_iter()
            .filter_map(|o| {
                let s = self.daemon()?.generator.gen_of(o.key)?;
                Some(
                    s.outputs
                        .iter()
                        .map(|r| (r.output, o.name.map(str::to_owned)))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect()
    }

    /// A chip clicked: its measurement shown, its pane focused when one is on screen, else
    /// its row chosen. An ad-hoc generator's chip has no measurement to show.
    pub(super) fn chip_clicked(&mut self, key: GenKey) {
        let GenKey::Meas { meas } = key else {
            return;
        };
        let pane = self
            .layout
            .panes()
            .into_iter()
            .find(|p| self.pane_meas(*p).is_some_and(|m| m.id == meas));
        match pane {
            Some(p) => self.focus_pane(p),
            None => {
                self.select_meas_row(meas);
                self.show_selected_row();
            }
        }
    }

    /// A chip's ■: that generator alone stops.
    pub(super) fn chip_stop(&mut self, key: GenKey, out: &mut Vec<Request>) {
        if !self.connected() {
            return;
        }
        let r = if Some(key) == self.own_gen_key() {
            GenRef::Own
        } else {
            GenRef::Key(key)
        };
        if let Some(k) = self.rig.due.gens.parked.get_mut(&r) {
            k.phase = StimPhase::Stopping;
            k.arms_due = 0;
        } else {
            self.rig.due.gens.parked.insert(
                r,
                KeyDue {
                    phase: StimPhase::Stopping,
                    arms_due: 0,
                    rev: None,
                },
            );
        }
        self.send_stop(Some(r), out);
    }
}
