//! Waiting for fades: a `gen.arm` whose outputs only still fade out of a generator that
//! left them waits for the fade and is then taken (or refused), the control loop answering
//! everything else meanwhile; a session load waits for every generator's fade before the
//! old measurements go.
//!
//! Each wait is bounded: twice the fade, plus two device periods, since the callback takes
//! a slot's routing only at a block's start and reports its state once per block. An arm
//! still waiting at the bound is refused. A callback that rendered nothing since the wait
//! began (a device standing still, on which no fade can end) has the slots waited on cut
//! first, so they resume silent and the outputs go to their next owner with no old fade
//! finishing over its start. A device that runs, however late, finishes its fades: its
//! slots are never cut.
use std::time::{Duration, Instant};

use ac2_audio::{FADE_SECONDS, Slot};
use ac2_proto::model::{ArmWhat, GenKey};
use ac2_proto::units::{LeaseToken, Rev};
use ac2_proto::{ProtoError, ReplyBody};

use super::file_jobs::FileDone;
use super::{Control, PendingReply};
use crate::util::refused;

/// How often the loop looks at the fades while an arm or a load waits: well inside a fade,
/// so the wait ends soon after the outputs are free.
pub(super) const FADE_LOOK: Duration = Duration::from_millis(5);

/// What a `gen.arm` answered: now, or once the outputs it names have faded out of the
/// generator that left them.
pub(super) enum Armed {
    Now(Box<ReplyBody>),
    /// Only fades stand in its way: generator `key`, under `lease`, claiming `outputs`.
    Waits {
        key: GenKey,
        lease: Rev,
        outputs: Vec<u16>,
    },
}

/// A `gen.arm` waiting for its outputs' fade.
pub(super) struct WaitingArm {
    reply: PendingReply,
    token: LeaseToken,
    what: ArmWhat,
    key: GenKey,
    lease: Rev,
    outputs: Vec<u16>,
    began: Instant,
    /// The frames the callback had rendered when it began to wait: the same at the bound
    /// means the device stood still all along.
    frames: u64,
    /// The loopback detection running when it began to wait, its burst cut by this arm:
    /// only one begun later refuses it.
    detection: Option<u64>,
}

/// A `file.load`, `file.new` or `file.recover` read and waiting for the generators it
/// stopped to fade out: then it replaces the session as if it had just been read.
pub(super) struct WaitingLoad {
    token: u64,
    done: FileDone,
    began: Instant,
    frames: u64,
}

/// What ended a waiting arm before it was taken.
#[derive(Clone, Copy)]
pub(super) enum WaitEnd {
    StopAll,
    /// The lease it was sent under ended; the words say how.
    Lease(&'static str),
    SessionLoad,
    StreamClosed,
    Detection,
    /// `gen.stop` named its generator.
    Stopped,
}

impl WaitEnd {
    fn refusal(self) -> ProtoError {
        let cause = match self {
            Self::StopAll => "every generator was stopped (gen.stop)",
            Self::Lease(why) => why,
            Self::SessionLoad => "a session was loaded",
            Self::StreamClosed => "the audio stream closed",
            Self::Detection => "a loopback detection began",
            Self::Stopped => "its generator was stopped (gen.stop)",
        };
        refused(format!(
            "{cause} while this arm waited for its outputs to fade: nothing was armed"
        ))
    }
}

impl Control {
    /// How long a wait for a fade may last on the open stream: two fades and two device
    /// periods (one to take the stop, one to report the silence).
    pub(super) fn fade_bound(&self) -> Duration {
        let period = self.stream.as_ref().map_or(0.0, |rt| {
            f64::from(rt.open.buffer_frames) / f64::from(rt.sample_rate.max(1))
        });
        Duration::from_secs_f64(2.0 * FADE_SECONDS + 2.0 * period)
    }

    fn frames_rendered(&self) -> u64 {
        self.stream
            .as_ref()
            .map_or(0, |rt| rt.gen_handle.frames_rendered())
    }

    /// `gen.arm` from `reply`'s client: answered now, or held to wait for a fade.
    pub(super) fn arm_or_wait(
        &mut self,
        reply: PendingReply,
        token: LeaseToken,
        what: ArmWhat,
        now: Instant,
    ) {
        // Arms already waiting go first: an output whose fade has just ended is theirs.
        self.fades_tick(now);
        let recording = self.recording_token();
        let r = self.gen_arm(&reply.client, token, what.clone());
        self.warn_recording_ended(recording);
        match r {
            Ok(Armed::Now(body)) => {
                self.answer(&reply.route, &reply.client, reply.id, Ok(*body), now);
            }
            Ok(Armed::Waits {
                key,
                lease,
                outputs,
            }) => {
                let frames = self.frames_rendered();
                let detection = self.pending.detecting.as_ref().map(|d| d.token);
                self.pending.arms.push(WaitingArm {
                    reply,
                    token,
                    what,
                    key,
                    lease,
                    outputs,
                    began: now,
                    frames,
                    detection,
                });
            }
            Err(e) => self.answer(&reply.route, &reply.client, reply.id, Err(e), now),
        }
    }

    /// Lets go of the outputs whose fades ended, and takes each waiting arm, in the order
    /// they came, whose outputs are free (refused if it can no longer be armed) or whose
    /// bound passed.
    pub(super) fn fades_tick(&mut self, now: Instant) {
        self.settle_fades();
        if let Some(d) = self.pending.detecting.as_ref().map(|d| d.token) {
            // Taken now it would cut a burst begun after it was sent; the burst it cut as
            // it came is ending.
            self.end_waits_by(|a| a.detection != Some(d), WaitEnd::Detection);
        }
        if self.pending.arms.is_empty() {
            return;
        }
        let bound = self.fade_bound();
        for a in std::mem::take(&mut self.pending.arms) {
            let own = self.generator.voice(a.key).map(|v| v.slot);
            let blocked = match self.claim_block(&a.outputs, own) {
                // Taken: as on arrival, it is answered by what it finds now.
                Err(_) | Ok(None) => None,
                Ok(Some(b)) => Some(b),
            };
            let Some((output, owner)) = blocked else {
                self.take_arm(a, now);
                continue;
            };
            if now.saturating_duration_since(a.began) < bound {
                self.pending.arms.push(a);
                continue;
            }
            self.at_bound(a, output, owner, now);
        }
    }

    /// Waiting arm `a`, its outputs free: armed (or refused) as if it had just come.
    fn take_arm(&mut self, a: WaitingArm, now: Instant) {
        let r = self
            .still_operator(&a.reply.client, "gen.arm")
            .and_then(|()| {
                let recording = self.recording_token();
                let r = self.gen_arm(&a.reply.client, a.token, a.what.clone());
                self.warn_recording_ended(recording);
                r
            });
        match r {
            Ok(Armed::Now(body)) => self.answer_arm(a, Ok(*body), now),
            // Another generator let go of an output meanwhile: on waiting, within the same
            // bound.
            Ok(Armed::Waits {
                key,
                lease,
                outputs,
            }) => self.pending.arms.push(WaitingArm {
                key,
                lease,
                outputs,
                ..a
            }),
            Err(e) => self.answer_arm(a, Err(e), now),
        }
    }

    /// Waiting arm `a` at its bound, `output` still fading out of `owner`: refused. A
    /// device that stood still all along has the slots it waited on cut first, so the
    /// next arm of those outputs plays alone once it resumes.
    fn at_bound(&mut self, a: WaitingArm, output: u16, owner: GenKey, now: Instant) {
        if self.frames_rendered() == a.frames {
            self.cut_left(Some(&a.outputs));
        }
        tracing::info!(
            "an arm of output {} refused: its fade did not end within {} ms",
            output + 1,
            self.fade_bound().as_millis()
        );
        let e = self.fading_err(output, owner);
        self.answer_arm(a, Err(e), now);
    }

    fn answer_arm(&mut self, a: WaitingArm, r: Result<ReplyBody, ProtoError>, now: Instant) {
        let p = a.reply;
        self.answer(&p.route, &p.client, p.id, r, now);
    }

    /// Refuses every waiting arm `which` picks by the lease it was sent under, naming what
    /// ended it.
    pub(super) fn end_waits(&mut self, which: impl Fn(Rev) -> bool, end: WaitEnd) {
        self.end_waits_by(|a| which(a.lease), end);
    }

    /// Refuses every waiting arm of a generator in `keys`: a stop that names it is the
    /// operator's last word on it.
    pub(super) fn end_gen_waits(&mut self, keys: &[GenKey]) {
        self.end_waits_by(|a| keys.contains(&a.key), WaitEnd::Stopped);
    }

    fn end_waits_by(&mut self, which: impl Fn(&WaitingArm) -> bool, end: WaitEnd) {
        if self.pending.arms.is_empty() {
            return;
        }
        let now = Instant::now();
        let (gone, kept) = std::mem::take(&mut self.pending.arms)
            .into_iter()
            .partition(|a| which(a));
        self.pending.arms = kept;
        for a in gone {
            self.answer_arm(a, Err(end.refusal()), now);
        }
    }

    /// Worker `token`'s session read, held while the generators the load stops fade out;
    /// handed back when there is nothing to wait for. They are stopped here, so the loop
    /// serves everything else while they fade.
    pub(super) fn load_waits(&mut self, token: u64, done: FileDone) -> Option<FileDone> {
        let Some((client, role, pending)) = self.file_jobs.replacing(token, &done) else {
            return Some(done);
        };
        // A load that will be refused stops nothing: it is answered now.
        let commits = self.load_would_commit(client, role, pending, &done);
        let client = client.clone();
        if !commits || !(self.generator_active() || self.any_fading_claim()) {
            return Some(done);
        }
        // The load deletes every trace: a level-steps run it ends stores none.
        self.discard_level_steps("a session was loaded");
        self.abort_runs(
            ac2_proto::model::SweepFailure::Stopped,
            "a session was loaded",
        );
        self.stop_everything(Some(&client));
        self.end_waits(|_| true, WaitEnd::SessionLoad);
        let now = Instant::now();
        let frames = self.frames_rendered();
        self.pending.load = Some(WaitingLoad {
            token,
            done,
            began: now,
            frames,
        });
        None
    }

    /// Carries on the waiting load once nothing sounds and every left output is free, or
    /// at the bound: a device that stood still has its slots cut first; one that runs
    /// late fades them as the stream closes for the new session.
    pub(super) fn load_tick(&mut self, now: Instant) {
        let Some((began, frames)) = self.pending.load.as_ref().map(|l| (l.began, l.frames)) else {
            return;
        };
        self.settle_fades();
        let quiet = !self.any_slot_sounding() && !self.any_fading_claim();
        if !quiet && now.saturating_duration_since(began) < self.fade_bound() {
            return;
        }
        if !quiet && self.frames_rendered() == frames {
            self.cut_left(None);
        }
        let l = self.pending.load.take().expect("checked above");
        self.file_done_now(l.token, l.done);
    }

    /// `Some` (output, the generator whose fade it waits for) when one of `outputs` is named
    /// by an arm already waiting, of another generator than the one on `own`: the output is
    /// that arm's once the fade ends, so a later claimant waits behind it or is refused.
    pub(super) fn waited_on(&self, outputs: &[u16], own: Option<Slot>) -> Option<(u16, GenKey)> {
        let me = own.and_then(|s| {
            self.generator
                .voices
                .iter()
                .find(|v| v.slot == s)
                .map(|v| v.key)
                .or_else(|| self.out.slots.get(&s).map(|o| o.key))
        });
        self.pending
            .arms
            .iter()
            .filter(|a| Some(a.key) != me)
            .find_map(|a| {
                let output = *outputs.iter().find(|x| a.outputs.contains(x))?;
                let its = self
                    .generator
                    .voice(a.key)
                    .map(|v| v.slot)
                    .or_else(|| self.left_slot_of(a.key));
                let owner = match self.left_fade(&a.outputs, its) {
                    Ok(Some((_, k))) => k,
                    _ => a.key,
                };
                Some((output, owner))
            })
    }

    /// When the loop must look at the fades next: while an arm or a load waits.
    pub(super) fn fades_due(&self, now: Instant) -> Option<Instant> {
        (!self.pending.arms.is_empty() || self.pending.load.is_some()).then(|| now + FADE_LOOK)
    }
}
