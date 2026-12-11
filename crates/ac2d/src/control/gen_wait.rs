//! Waiting for fades: an arm whose outputs are still fading out of another generator waits
//! for the fade and is then taken (or refused), with the control loop answering meanwhile;
//! a session load waits for every generator's fade before the old measurements go.
//!
//! A slot's outputs stay its own until the callback has taken its new routes, which it does
//! only once the slot is silent (`crate::stream::Fading`). Each wait is bounded: twice the
//! fade, plus two device periods, since the callback reports a slot's state once per block.
//! An arm still waiting at the bound is taken: the callback's owner table keeps its slot
//! off the outputs until the old slot's fade has ended, so a slow device costs no overlap
//! and no step. Only a callback that rendered nothing since the wait began (a stalled
//! device, on which no fade can end) has the slots waited on cut, so they resume silent and
//! the outputs go on alone to their next owner; the cut steps every output of those slots.
use std::time::{Duration, Instant};

use ac2_proto::model::{ArmWhat, GenKey};
use ac2_proto::units::{LeaseToken, Rev};
use ac2_proto::{ProtoError, ReplyBody};

use super::gen_arm::Armed;
use super::{Control, PendingReply};
use crate::util::refused;

/// How often the loop looks at the fades while an output is fading or an arm waits: well
/// inside a fade, so a waiting arm is taken soon after its outputs are free.
const FADE_LOOK: Duration = Duration::from_millis(5);

/// A `gen.arm` waiting for its outputs' fade.
pub(super) struct WaitingArm {
    pub(super) reply: PendingReply,
    pub(super) token: LeaseToken,
    pub(super) what: ArmWhat,
    /// The generator it arms, the lease it was sent under and the outputs it claims, as
    /// when it began to wait.
    pub(super) key: GenKey,
    pub(super) lease: Rev,
    pub(super) outputs: Vec<u16>,
    /// Its bound: it is taken then, its outputs fading or not.
    pub(super) until: Instant,
    /// The frames the callback had rendered when it began to wait: the same at the bound
    /// means the device stood still all along.
    pub(super) frames: u64,
}

impl Control {
    /// `gen.arm` from `reply`'s client: answered now, or held to wait for a fade.
    pub(super) fn arm_or_wait(
        &mut self,
        reply: PendingReply,
        token: LeaseToken,
        what: ArmWhat,
        now: Instant,
    ) {
        // Arms already waiting go first: an output whose fade has just ended is theirs, not
        // this one's, which would otherwise settle it and take it ahead of them.
        self.fades_tick(now);
        self.check_muted();
        match self.gen_arm(&reply.client, token, what.clone(), true) {
            Ok(Armed::Now(body)) => {
                self.answer(&reply.route, &reply.client, reply.id, Ok(*body), now)
            }
            Ok(Armed::Waits {
                key,
                lease,
                outputs,
            }) => {
                let (bound, frames) = self.stream.as_ref().map_or((Duration::ZERO, 0), |rt| {
                    (rt.fade_bound(), rt.gen_handle.frames_rendered())
                });
                self.pending.arms.push(WaitingArm {
                    reply,
                    token,
                    what,
                    key,
                    lease,
                    outputs,
                    until: now + bound,
                    frames,
                });
            }
            Err(e) => self.answer(&reply.route, &reply.client, reply.id, Err(e), now),
        }
    }

    /// Lets go of the outputs whose fades ended, and takes every waiting arm whose outputs
    /// are free or whose bound passed (refused if it can no longer be armed).
    pub(super) fn fades_tick(&mut self, now: Instant) {
        if let Some(rt) = self.stream.as_mut() {
            rt.settle();
        }
        if self.pending.arms.is_empty() {
            return;
        }
        for a in std::mem::take(&mut self.pending.arms) {
            let fading = self.fading_claim(a.key, &a.outputs).is_some();
            if fading && now < a.until {
                self.pending.arms.push(a);
                continue;
            }
            // Taken now: as a fire, never while a detection's burst plays, which the arm
            // would otherwise cut long after it was sent.
            let r = if self.pending.detecting.is_some() {
                Err(refused(
                    "a loopback detection began while the arm waited for a fade: arm once it \
                     is done",
                ))
            } else {
                match self
                    .still_operator(&a.reply.client, "gen.arm")
                    .and_then(|()| {
                        self.check_muted();
                        self.gen_arm(&a.reply.client, a.token, a.what.clone(), !fading)
                    }) {
                    Ok(Armed::Now(body)) => {
                        if fading {
                            self.cut_if_stalled(&a);
                        }
                        Ok(*body)
                    }
                    // Another generator let go of an output meanwhile: on waiting, within
                    // the same bound.
                    Ok(Armed::Waits {
                        key,
                        lease,
                        outputs,
                    }) => {
                        self.pending.arms.push(WaitingArm {
                            key,
                            lease,
                            outputs,
                            ..a
                        });
                        continue;
                    }
                    Err(e) => Err(e),
                }
            };
            self.answer_arm(a, r, now);
        }
    }

    /// Arm `a`, taken at its bound on outputs still fading: the slots it waited on cut if
    /// the callback rendered nothing since `a` began to wait. A stalled device never keeps
    /// the operator from arming, and its old slots must not finish their fades over the new
    /// generator's start when it resumes; a device that runs, however late, finishes them.
    fn cut_if_stalled(&mut self, a: &WaitingArm) {
        let Some(rt) = self.stream.as_mut() else {
            return;
        };
        if rt.gen_handle.frames_rendered() == a.frames {
            rt.cut_fading(&a.outputs);
        }
    }

    /// When the loop must look at the fades next, if anything fades or waits.
    pub(super) fn fades_due(&self, now: Instant) -> Option<Instant> {
        let fading = self
            .stream
            .as_ref()
            .is_some_and(|rt| !rt.fading().is_empty());
        let until = self.pending.arms.iter().map(|a| a.until).min();
        (fading || until.is_some()).then(|| {
            let look = now + FADE_LOOK;
            until.map_or(look, |u| u.min(look))
        })
    }

    /// Every waiting arm of lease `lease` (every one: `None`) refused, saying `why`.
    pub(super) fn refuse_waiting_arms(&mut self, lease: Option<Rev>, why: &str) {
        let now = Instant::now();
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending.arms)
            .into_iter()
            .partition(|a| lease.is_none_or(|l| a.lease == l));
        self.pending.arms = keep;
        for a in gone {
            let r = Err(refused(format!(
                "the arm waited for an output's fade and was refused: {why}"
            )));
            self.answer_arm(a, r, now);
        }
    }

    fn answer_arm(&mut self, a: WaitingArm, r: Result<ReplyBody, ProtoError>, now: Instant) {
        let p = a.reply;
        self.answer(&p.route, &p.client, p.id, r, now);
    }

    /// Waits for every slot's fade-out to end, at most the bound, before what follows (a
    /// session load) takes the measurements their generators played: no slot of an old
    /// generator still sounds when the new ones exist. Past the bound the slots are cut if
    /// the callback rendered nothing meanwhile; a device that runs finishes their fades.
    pub(super) fn await_fades(&mut self) {
        let blocked = Instant::now();
        let Some(rt) = self.stream.as_mut() else {
            return;
        };
        let until = blocked + rt.fade_bound();
        let frames = rt.gen_handle.frames_rendered();
        loop {
            rt.settle();
            if rt.fading().is_empty() {
                break;
            }
            if Instant::now() >= until {
                if rt.gen_handle.frames_rendered() != frames {
                    break;
                }
                let all: Vec<u16> = rt
                    .fading()
                    .iter()
                    .flat_map(|f| f.outputs.iter().copied())
                    .collect();
                rt.cut_fading(&all);
                break;
            }
            // A fade is tens of milliseconds: the loop stands still for it, as it does for
            // the stream's close that follows.
            std::thread::sleep(Duration::from_millis(1));
        }
        self.excuse_blocked(blocked);
    }
}
