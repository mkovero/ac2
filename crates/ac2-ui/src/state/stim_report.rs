//! The daemon's report as the answer to a fire or a run. What the daemon says it plays is the
//! truth; what this app asked for only fills the time until the daemon has said something
//! newer. So a fire is answered by its reply or by a state that shows the generator firing,
//! a run by its reply or by a state that lists it, whichever comes first, and a reply that
//! never comes leaves nothing but what the state shows.

use super::*;
use crate::conn::GenRef;

/// A run Enter asked for, until a reply or the daemon's state answers it: kept past the
/// call's last try, since the daemon may list the run later still.
#[derive(Clone, Copy, Debug)]
pub(super) struct RunAsked {
    meas: MeasId,
    /// The newest run of `meas` listed then: another one of this client's is the one asked
    /// for.
    before: Option<u32>,
}

/// Where a run this app follows stands in the daemon's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Listed {
    /// Its reply came before a state that lists it.
    NotYet,
    Yes,
}

/// Something asked of generator `of` that nobody answered, as the toast says it.
#[derive(Clone, Debug)]
pub(super) struct Unconfirmed {
    of: GenRef,
    text: String,
}

impl AppState {
    /// A run of `meas` goes out now.
    pub(super) fn run_asked(&mut self, meas: MeasId) {
        self.rig.run_asked = Some(RunAsked {
            meas,
            before: self.newest_run(meas),
        });
        self.rig.due.gens.asked_at = self.mirror_rev();
        self.confirmed();
    }

    /// Each run this app follows, with the run of its kind the daemon lists.
    fn followed_runs(&self) -> impl Iterator<Item = (u32, Option<(u32, MeasId)>)> {
        let (r, d) = (&self.rig, self.daemon());
        let sweep = d.and_then(|d| d.sweep.as_ref());
        let dynamics = d.and_then(|d| d.dynamics.as_ref());
        let steps = d.and_then(|d| d.level_steps.as_ref());
        let sweep = (r.sweep.run).map(|i| (i.0, sweep.map(|l| (l.id.0, l.meas))));
        let dynamics = (r.dynamics_run.run).map(|i| (i.0, dynamics.map(|l| (l.id.0, l.meas))));
        let steps = (r.steps_run.run).map(|i| (i.0, steps.map(|l| (l.id.0, l.meas))));
        [sweep, dynamics, steps].into_iter().flatten()
    }

    /// The run this app follows on the generator the bar shows.
    pub(super) fn followed_run(&self) -> Option<Listed> {
        let shown = self.rig.due.gens.shown;
        self.followed_runs().find_map(|(id, listed)| match listed {
            Some((l, meas)) if l == id => (shown == GenRef::meas(meas)).then_some(Listed::Yes),
            _ => Some(Listed::NotYet),
        })
    }

    /// A newer run took the place of one this app follows, whose end was never seen.
    pub(super) fn run_replaced(&self) -> bool {
        self.followed_runs()
            .any(|(id, listed)| listed.is_some_and(|(l, _)| l > id))
    }

    /// The run asked for has started.
    pub(super) fn run_answered(&mut self) {
        self.rig.run_asked = None;
        self.confirmed();
    }

    /// What was said of an unanswered call is past: its toast goes.
    pub(super) fn confirmed(&mut self) {
        if let Some(u) = self.rig.unconfirmed.take() {
            // Another rig's notice begins with its name.
            self.toasts.list.retain(|t| !t.text.ends_with(&u.text));
        }
    }

    /// The daemon's state moved on: what it shows done is answered.
    pub(super) fn follow_report(&mut self, out: &mut Vec<Request>) {
        self.run_listed(out);
        let of = self.rig.unconfirmed.as_ref().map(|u| u.of);
        if of.is_some_and(|g| self.gen_state(g).is_some_and(|s| s.firing)) {
            self.confirmed();
        }
    }

    /// The run asked for, once the daemon lists it: followed as if its reply had come. Under
    /// a stop on its way the stop decides.
    fn run_listed(&mut self, out: &mut Vec<Request>) {
        let Some(asked) = self.rig.run_asked else {
            return;
        };
        if self.rig.stimulus.phase == StimPhase::Stopping {
            return;
        }
        let new = |meas: MeasId, owner: &ClientId, id: u32| {
            meas == asked.meas && Some(owner) == self.my_client_id() && Some(id) != asked.before
        };
        let Some(d) = self.daemon() else {
            return;
        };
        let started = (d.sweep.as_ref())
            .filter(|r| new(r.meas, &r.owner, r.id.0))
            .map(|r| StimEvent::SweepStarted(Box::new(r.clone())))
            .or_else(|| {
                (d.dynamics.as_ref())
                    .filter(|r| new(r.meas, &r.owner, r.id.0))
                    .map(|r| StimEvent::DynamicsStarted(Box::new(r.clone())))
            })
            .or_else(|| {
                (d.level_steps.as_ref())
                    .filter(|r| new(r.meas, &r.owner, r.id.0))
                    .map(|r| StimEvent::LevelStepsStarted(Box::new(r.clone())))
            });
        if let Some(ev) = started {
            self.stim_event(ev, out);
        }
    }

    /// No answer came to a fire, a run or the settings sent before one: the generator is as
    /// the daemon's state has it, and only what that does not show is said.
    pub(super) fn stim_unanswered(&mut self, call: StimCall, msg: &str, out: &mut Vec<Request>) {
        // The state answered it before, or a stop has the generator now.
        if self.rig.stimulus.phase != StimPhase::FireRequested {
            return;
        }
        let of = self.rig.due.gens.shown;
        let meas = self.planned_meas();
        self.rig.stimulus.phase = StimPhase::Armed;
        self.rig.sweep.arm_after_stop = false;
        self.send_change_made_meanwhile(out);
        if call == StimCall::MeasUpdate {
            self.rig.run_asked = None;
        }
        self.follow_daemon(out);
        if self.rig.stimulus.phase == StimPhase::Firing {
            return;
        }
        let text = match (call, meas) {
            (StimCall::Fire, _) | (_, None) => ac2_scene::stim_bar::fire_unconfirmed(msg),
            (StimCall::MeasUpdate, Some(m)) => {
                let text = ac2_scene::stim_bar::run_settings_unconfirmed(msg);
                self.run_unconfirmed(m, text.clone());
                text
            }
            (_, Some(m)) => {
                let text = ac2_scene::stim_bar::run_unconfirmed(msg);
                self.run_unconfirmed(m, text.clone());
                text
            }
        };
        self.not_confirmed(of, text);
    }

    /// Says `text` of a call of generator `of` until the daemon's state answers it.
    pub(super) fn not_confirmed(&mut self, of: GenRef, text: String) {
        self.confirmed();
        self.fault(text.clone());
        self.rig.unconfirmed = Some(Unconfirmed { of, text });
    }

    /// A stop missed: the generator is as the daemon's state has it, unless that is older
    /// than the last answer. A run asked for and still playing is followed.
    pub(super) fn stop_missed(&mut self, out: &mut Vec<Request>) {
        let asked = self.rig.run_asked.take();
        let current = self.mirror_rev() >= self.rig.due.gens.shown_rev;
        let now = if current {
            stim_gens::mirrored_phase(self.shown_gen_state())
        } else {
            self.rig.due.gens.shown_said
        };
        if now == StimPhase::Idle {
            self.rig.stimulus_idle();
        } else {
            self.rig.stimulus.phase = now;
        }
        self.end_any_plan();
        if now == StimPhase::Firing {
            self.rig.run_asked = asked;
            self.run_listed(out);
        }
    }
}
