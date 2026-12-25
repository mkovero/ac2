//! The stops this app sent while a run it follows was under way, and what the daemon's
//! answers say of who ended it: only a run this app's own user stopped leaves nothing in
//! its panes' heading.

use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{GenAction, GenKey, Generator};
use ac2_proto::units::{DynamicsId, LevelStepsId};

/// The daemon's words for a run ended by `gen.stop`, whoever sent it. Every other way to
/// stop a run (a lowered max level, a session load, a stimulus that never started) has its
/// own, and none of those is this app's stop.
const BY_GEN_STOP: &str = "the stimulus was stopped";

/// A run of the daemon's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunId {
    Sweep(SweepId),
    Dynamics(DynamicsId),
    Steps(LevelStepsId),
}

/// Who had stopped the run, by the answer to this app's stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Awaited,
    /// This stop did, as far as the daemon's last action says.
    Ours,
    /// Another client's was there first.
    Others,
    /// Refused or unanswered: it may have done nothing.
    Missed,
}

/// A stop this app sent.
#[derive(Clone, Debug)]
pub(super) struct OwnStop {
    /// The generator it names; `None`: every one of the rig.
    of: Option<GenRef>,
    /// The runs followed when it was sent: one that began after is not its.
    runs: Vec<RunId>,
    answer: Answer,
}

impl OwnStop {
    fn covers(&self, run: RunId, meas: MeasId) -> bool {
        self.runs.contains(&run) && self.of.is_none_or(|g| g == GenRef::meas(meas))
    }
}

/// Another client than `me` stopped measurement `meas`'s generator, or all of them, last.
fn stopped_by_another(g: &Generator, me: Option<&ClientId>, meas: Option<MeasId>) -> bool {
    g.last_action.as_ref().is_some_and(|a| {
        a.action == GenAction::Stop
            && a.client.is_some()
            && a.client.as_ref() != me
            && match a.r#gen {
                None => true,
                Some(k) => meas.is_some_and(|meas| k == GenKey::Meas { meas }),
            }
    })
}

impl AppState {
    /// Sends the stop of generator `of`, else of every one of the rig.
    pub(super) fn send_stop(&mut self, of: Option<GenRef>, out: &mut Vec<Request>) {
        self.rig.stimulus.arm_waits = None;
        let r = &self.rig;
        let runs = (r.sweep.run.map(RunId::Sweep).into_iter())
            .chain(r.dynamics_run.run.map(RunId::Dynamics))
            .chain(r.steps_run.run.map(RunId::Steps))
            .collect();
        if of.is_none() {
            self.all_stopping();
        }
        // The link drops the changes still to be sent: none is answered.
        if of.is_none_or(|g| g == GenRef::Own) {
            self.rig.due.lease.sets_in_flight = 0;
        }
        self.rig.own_stops.push(OwnStop {
            of,
            runs,
            answer: Answer::Awaited,
        });
        out.push(match of {
            Some(g) => Request::StimStopGen(g),
            None => Request::StimStop,
        });
    }

    /// A stop of this app's that ends generator `r` is on its way.
    pub(super) fn stop_awaited(&self, r: GenRef) -> bool {
        (self.rig.own_stops.iter())
            .any(|s| s.answer == Answer::Awaited && s.of.is_none_or(|g| g == r))
    }

    /// `ev` answers a stop of generator `of` (`None`: of every one), if it answers one at
    /// all: the link runs them in order, so the oldest still waiting.
    pub(super) fn stop_answered(&mut self, of: Option<GenRef>, ev: &StimEvent) {
        let me = self.my_client_id().cloned();
        let Some(i) =
            (self.rig.own_stops.iter()).position(|s| s.of == of && s.answer == Answer::Awaited)
        else {
            return;
        };
        let answer = match ev {
            StimEvent::Stopped(Some(g)) => {
                let meas = self.rig.own_stops[i]
                    .runs
                    .iter()
                    .find_map(|r| self.run_meas(*r));
                if stopped_by_another(g, me.as_ref(), meas) {
                    Answer::Others
                } else {
                    Answer::Ours
                }
            }
            StimEvent::Stopped(None)
            | StimEvent::Failed {
                call: StimCall::Stop,
                ..
            } => Answer::Missed,
            _ => return,
        };
        self.rig.own_stops[i].answer = answer;
        self.forget_past_stops();
    }

    /// The measurement `run` is of, while the daemon lists it.
    fn run_meas(&self, run: RunId) -> Option<MeasId> {
        let s = self.daemon()?;
        match run {
            RunId::Sweep(id) => s.sweep.as_ref().filter(|r| r.id == id).map(|r| r.meas),
            RunId::Dynamics(id) => s.dynamics.as_ref().filter(|r| r.id == id).map(|r| r.meas),
            RunId::Steps(id) => (s.level_steps.as_ref().filter(|r| r.id == id)).map(|r| r.meas),
        }
    }

    /// `run` of `meas` ended by `why`, which this app's own stop may be: the run to ask
    /// [`RigState::own_stop_ended`] of. Not when another client is seen to have stopped it.
    pub(super) fn maybe_own_stop(&self, run: RunId, meas: MeasId, why: &str) -> Option<RunId> {
        let another = self
            .daemon()
            .is_some_and(|s| stopped_by_another(&s.generator, self.my_client_id(), Some(meas)));
        (why == BY_GEN_STOP && !another).then_some(run)
    }

    /// Drops the answered stops no run followed or spoken of needs any more.
    pub(super) fn forget_past_stops(&mut self) {
        let r = &mut self.rig;
        let followed = [
            r.sweep.run.map(RunId::Sweep),
            r.dynamics_run.run.map(RunId::Dynamics),
            r.steps_run.run.map(RunId::Steps),
        ];
        let said = &r.run_refused;
        r.own_stops.retain(|s| {
            s.answer == Answer::Awaited
                || (s.runs.iter()).any(|run| {
                    followed.contains(&Some(*run))
                        || said.values().any(|x| x.maybe_own() == Some(*run))
                })
        });
    }
}

impl RigState {
    /// This app's own stop ended `run` of `meas`, or is not answered yet: the first that
    /// was not missed decides, as a later one found nothing left to stop.
    pub(super) fn own_stop_ended(&self, run: RunId, meas: MeasId) -> bool {
        (self.own_stops.iter())
            .find(|s| s.covers(run, meas) && s.answer != Answer::Missed)
            .is_some_and(|s| s.answer != Answer::Others)
    }

    /// The link the stops went on is gone, and with it their answers.
    pub(super) fn stops_unanswered(&mut self) {
        for s in &mut self.own_stops {
            if s.answer == Answer::Awaited {
                s.answer = Answer::Missed;
            }
        }
    }
}
