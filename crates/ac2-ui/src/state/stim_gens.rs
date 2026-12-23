//! The rig's generators as this app works them. The bar shows one generator
//! ([`AppState::bar_gen`]) and names it; Space and Enter act on it alone, while the others play on and sit as chips. What was sent for a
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
    /// The phase that answer left it in, for as long as the mirror is older.
    pub(super) shown_said: StimPhase,
    /// The mirror's revision when the last fire or run went out.
    pub(super) asked_at: Option<Rev>,
    pub(super) parked: BTreeMap<GenRef, KeyDue>,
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
    /// The one decision of which generator the bar shows, and so of what it names and what
    /// Space, Enter and the stops act on: the run's set up, else that of the measurement the
    /// focused view works on, else this client's own.
    pub(super) fn bar_gen(&self) -> GenRef {
        if let Some((meas, _)) = self.plan_meas() {
            return GenRef::meas(meas);
        }
        let run_view = self.layout.focus_kind() == PaneKind::Dynamics || self.steps_focused();
        let m = if self.sweep_view() {
            self.sweep_meas()
        } else if run_view {
            self.acted_meas()
        } else {
            self.stim_target()
        };
        m.map_or(GenRef::Own, |m| GenRef::meas(m.id))
    }

    /// The measurement of the run set up, by the name it was set up under.
    fn plan_meas(&self) -> Option<(MeasId, &str)> {
        let r = &self.rig;
        let sweep = r.sweep.plan.as_ref().map(|p| (p.meas, p.name.as_str()));
        let dynamics = r.dynamics_run.plan.as_ref();
        let steps = r.steps_run.plan.as_ref();
        sweep
            .or_else(|| dynamics.map(|p| (p.meas, p.name.as_str())))
            .or_else(|| steps.map(|p| (p.meas, p.name.as_str())))
    }

    /// The measurement whose generator the bar shows; `None` for this client's own, or for
    /// one deleted since its run was set up.
    pub(super) fn bar_meas(&self) -> Option<&Measurement> {
        match self.bar_gen() {
            GenRef::Key(GenKey::Meas { meas }) => self.meas(meas),
            _ => None,
        }
    }

    /// The source the bar names: whose generator [`Self::bar_gen`] is.
    pub(super) fn stim_source(&self) -> ac2_scene::stim_bar::BarSource<'_> {
        use ac2_scene::stim_bar::BarSource;
        match (self.bar_meas(), self.plan_meas()) {
            (Some(m), _) => {
                let name = m.config.name.as_str();
                if !m.config.kind.takes_stimulus() {
                    BarSource::Run(name)
                } else if self.rig.stimulus.meas_owned() {
                    BarSource::Meas(name)
                } else {
                    BarSource::Unset(name)
                }
            }
            (None, Some((_, name))) => BarSource::Gone(name),
            (None, None) => BarSource::Rig,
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
        let mirror = self.mirror_rev();
        let s = &mut self.rig.stimulus;
        let book = &mut self.rig.due.gens;
        if s.phase != StimPhase::Idle || mirror < book.shown_rev {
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
        self.rig.sweep.releasing = false;
        book.shown = to;
        let kept = book.parked.remove(&to);
        let mirrored = mirrored_phase(self.gen_state(to));
        let k = kept.unwrap_or(KeyDue {
            // A stop of every generator on its way stops this one too.
            phase: if mirrored != StimPhase::Idle && self.stop_awaited(to) {
                StimPhase::Stopping
            } else {
                mirrored
            },
            arms_due: 0,
            rev: mirror,
        });
        let s = &mut self.rig.stimulus;
        s.phase = k.phase;
        s.arms_due = k.arms_due;
        if k.phase == StimPhase::Idle {
            s.sounding_since = None;
        }
        self.rig.due.gens.shown_rev = k.rev;
        self.rig.due.gens.shown_said = k.phase;
    }

    /// The revision of the mirror's generators.
    pub(super) fn mirror_rev(&self) -> Option<Rev> {
        self.daemon().map(|d| d.generator.rev)
    }

    /// A request of this app's for generator `r`, which stands at `k`, is on its way: until
    /// it ends, no state of the daemon's from before it may move `r`.
    fn outstanding(&self, r: GenRef, k: &KeyDue) -> bool {
        // A state newer than the last answer showing it firing answers a fire or a run.
        let fired = || self.mirror_rev() > k.rev && self.gen_state(r).is_some_and(|s| s.firing);
        k.arms_due > 0
            || match k.phase {
                StimPhase::FireRequested => !fired(),
                StimPhase::Stopping => self.stop_awaited(r),
                _ => false,
            }
    }

    /// The one rule of what this app says plays: with no request of its own outstanding for
    /// a generator, that is what the daemon's newest state says of it, whoever armed, fired
    /// or stopped it. Run on every state and after every message, so on every end of a
    /// request; it sends nothing but a change the operator made while a fire was on its way.
    pub(super) fn follow_daemon(&mut self, out: &mut Vec<Request>) {
        let mirror = self.mirror_rev();
        let mut parked = std::mem::take(&mut self.rig.due.gens.parked);
        parked.retain(|r, k| mirror < k.rev || self.outstanding(*r, k));
        self.rig.due.gens.parked = parked;
        let s = &self.rig.stimulus;
        let shown = self.rig.due.gens.shown;
        let k = KeyDue {
            phase: s.phase,
            arms_due: s.arms_due,
            rev: self.rig.due.gens.shown_rev,
        };
        if mirror.is_none()
            || mirror < k.rev
            || s.stopped_unmirrored
            || self.outstanding(shown, &k)
            || self.followed_run() == Some(stim_report::Listed::NotYet)
        {
            return;
        }
        let was = k.phase;
        let now = mirrored_phase(self.shown_gen_state());
        if now == was {
            return;
        }
        if now != StimPhase::Idle {
            self.rig.stimulus.phase = now;
            if was == StimPhase::FireRequested {
                self.send_change_made_meanwhile(out);
            }
            return;
        }
        // This client's own, or its run set up, ends only by the daemon (a lowered max, an
        // expiry): said. Another's may have been stopped by anyone; only a lowered max is
        // said. A run's end is its own to say.
        let max = self
            .ceiling()
            .is_some_and(|c| self.rig.stimulus.level.0 > c.0);
        if self.followed_run().is_none() && (self.run_planned() || shown == GenRef::Own || max) {
            self.disarmed_by_daemon();
        } else {
            self.rig.stimulus_idle();
        }
    }

    /// The daemon said the shown generator is not armed: a mirror that shows it so is older
    /// than its word.
    pub(super) fn mirror_outdated(&mut self) {
        let next = self.mirror_rev().map(|r| Rev(r.0 + 1));
        let book = &mut self.rig.due.gens;
        book.shown_rev = book.shown_rev.max(next);
        book.shown_said = StimPhase::Idle;
    }

    /// The answer for generator `r`: the shown one's moves the bar; another's moves only
    /// what is kept for it.
    pub(super) fn stim_for(&mut self, r: GenRef, ev: StimEvent, out: &mut Vec<Request>) {
        self.stop_answered(Some(r), &ev);
        let run = matches!(
            ev,
            StimEvent::SweepStarted(_)
                | StimEvent::DynamicsStarted(_)
                | StimEvent::LevelStepsStarted(_)
                | StimEvent::SweepStored { .. }
        );
        if run && r != self.rig.due.gens.shown {
            self.rig.due.gens.parked.remove(&r);
        }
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
            // One the daemon's state answered waits no more, whatever plays now.
            let kept = self.rig.due.gens.parked.get(&r);
            if kept.is_some_and(|k| k.phase == StimPhase::FireRequested) {
                self.rig.due.gens.parked.remove(&r);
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
                    k.phase = StimPhase::Idle;
                }
                k.rev = k.rev.max(rev.map(|g| g.rev));
            }
            StimEvent::Failed { call, why, msg } => {
                match call {
                    StimCall::Arm => {
                        k.arms_due = k.arms_due.saturating_sub(1);
                        if k.arms_due == 0 && k.phase == StimPhase::Arming {
                            book.parked.remove(&r);
                        }
                    }
                    c if k.phase == StimPhase::FireRequested
                        && (c == StimCall::Fire || run_refused::run_call(c)) =>
                    {
                        k.phase = StimPhase::Armed;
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

    /// The stop of every generator of the rig answered at `rev`, or the lease lost: nothing
    /// kept waits any more.
    pub(super) fn all_stopped(&mut self, rev: Option<Rev>) {
        for k in self.rig.due.gens.parked.values_mut() {
            k.phase = StimPhase::Idle;
            k.arms_due = 0;
            k.rev = k.rev.max(rev);
        }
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
        self.stop_aside(r, out);
    }

    /// Generator `r`, not the one the bar shows, alone stops.
    pub(super) fn stop_aside(&mut self, r: GenRef, out: &mut Vec<Request>) {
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
