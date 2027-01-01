//! Transfer functions between rigs on the control thread (`docs/design/remote-inputs.md`
//! §3.3–§3.4): each one's clock gate follows the relation with its remote rig, and what its
//! job reports (a stop, a relock, a slip, the drift, late and gap cues) becomes its entry in the
//! `remote` entity.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ac2_proto::ProtoError;
use ac2_proto::event::{Change, Patch};
use ac2_proto::model::{
    Anchor, CantTellReason, Clocks, CrossRigTransfer, CrossTfState, DelayOutcome, DelaySlip,
    GapsSeen, MeasKind, Measurement, NotLockedReason, PeerRelation, Relock, RelockOutcome,
    RemoteInput, RemoteInputStatus, RemoteSide, SampleClock, StopWhy, TraceMeta, TraceSource,
    remote_slot,
};
use ac2_proto::units::{MeasId, RigId, Seconds, StreamEpoch, TraceId, WallNs};

use super::runs::{RunKind, UnderWay};
use super::{Control, DelaySource};
use crate::conv;
use crate::jobs::JobCmd;
use crate::jobs::cross_rig::{ClockGate, CrossEvent, GATE_LAG_S};
use crate::util::{invalid, refused, remote_label, wall_ns};

/// How long a settled relock and a slip are said on the pane.
const SHOWN_FOR: Duration = Duration::from_secs(60);
/// The span of a rig's own clock line when it states none: a minute of paired reads.
const OWN_LINE_S: f64 = 60.0;

/// A transfer function between this rig and `rig`, as the control thread follows it.
#[derive(Debug)]
pub(super) struct CrossTf {
    rig: RigId,
    side: RemoteSide,
    /// Its remote input's slot.
    slot: u16,
    /// The gate last sent to its job.
    sent: Option<ClockGate>,
    state: CrossTfState,
    /// How its remote input is placed, or was last.
    anchor: Option<Anchor>,
    /// The placing ([`InputReport::placed`](crate::remote::InputReport::placed)) its gate was
    /// last judged on.
    placed: Option<u32>,
    /// It averaged since its job started: a later return to agreement is a relock.
    ran: bool,
    /// Since when and first why it is stopped, after it ran.
    stopped: Option<(Instant, StopWhy)>,
    relock: Option<Relock>,
    /// When the relock settled (tracked again), for how long it is said.
    settled: Option<Instant>,
    slip: Option<(DelaySlip, Instant)>,
    drift: Option<f64>,
    late: bool,
    /// Its remote input's gaps over the last minute of its job's audio.
    gaps: Option<GapsSeen>,
}

/// What the gate is judged from beside the relation.
#[derive(Debug, Clone, Copy)]
pub(super) struct GateBasis {
    /// How the remote input is placed; `None` before it is.
    pub(super) anchor: Option<Anchor>,
    /// Under *not locked* on a rig's own clock: the span of that rig's clock line, s.
    pub(super) own_line_s: Option<f64>,
    /// How far the job's audio can run past the end of the evidence, s: the relation's
    /// report and publish, and the link offset the joined audio is held back by.
    pub(super) lag_s: f64,
    /// For an engaged rig: how far back its placement is not vouched for, s, frozen at the
    /// stop; every stop reaches back by it in place of the reason's own span.
    pub(super) unvouched_s: Option<f64>,
}

/// Whether `rel` runs a cross-rig transfer function placed by `anchor`.
pub(super) fn runs(rel: &PeerRelation, anchor: Option<Anchor>) -> bool {
    match rel {
        PeerRelation::Agree => anchor == Some(Anchor::SystemTime),
        // One clock keeps the samples' spacing whatever placed the first of them: on
        // arrival the pair is off by a constant the link put there, which a delay found
        // across the rigs carries, and which no average smears.
        PeerRelation::SharedClock => anchor.is_some(),
        PeerRelation::Tracked => true,
        _ => false,
    }
}

impl UnderWay {
    /// The rigs whose clocks fail it now and had not before: of its inputs among the stream's
    /// remote ones (`open`), those that do not average (`inputs`), `rel` the relation to
    /// their rig.
    fn lost(
        self,
        open: &[RemoteInput],
        inputs: &[RemoteInputStatus],
        rel: &dyn Fn(RigId) -> Option<PeerRelation>,
    ) -> Vec<RigId> {
        let mut lost = Vec::new();
        for slot in self.inputs.iter().filter_map(|ch| remote_slot(*ch)) {
            let Some(r) = open.iter().find(|r| r.slot == slot) else {
                continue;
            };
            let averages = inputs.iter().any(|i| i.slot == slot && i.averages);
            if !averages
                && (!self.recorded || rel(r.rig).is_some_and(|x| tells_of_recorded(&x)))
                && !self.clocks_lost.contains(&r.rig)
                && !lost.contains(&r.rig)
            {
                lost.push(r.rig);
            }
        }
        lost
    }
}

/// Whether `rel`, which runs nothing, says so of audio recorded whole before it was judged.
/// No link, no audio and another nominal rate are of what comes now, and measuring is the
/// state of audio placed anew: a recording it had reached would have failed on the break.
fn tells_of_recorded(rel: &PeerRelation) -> bool {
    match rel {
        PeerRelation::CantTell { reason } => {
            !matches!(reason, CantTellReason::NoAudio | CantTellReason::LinkDown)
        }
        PeerRelation::NotLocked { reason } => !matches!(reason, NotLockedReason::OtherRate { .. }),
        // The others run placed audio: not running, theirs is being placed anew.
        PeerRelation::Measuring
        | PeerRelation::SharedClock
        | PeerRelation::Agree
        | PeerRelation::Tracked => false,
    }
}

/// The gate a relation sets: only agreement on audio placed by capture time averages. The
/// window reaches from the job's newest audio back to the start of the evidence that
/// failed, so the job holds the result from before it.
pub(super) fn gate_of(rel: &PeerRelation, basis: &GateBasis) -> ClockGate {
    let stop = |why, span_s: f64| ClockGate::Stop {
        why,
        window_s: basis.unvouched_s.unwrap_or(span_s) + basis.lag_s,
    };
    match rel {
        // Placed on arrival the delay includes the network's transit and the link offset,
        // which no relation between the clocks covers. The joiner moves the input to system
        // time as soon as it can, and the relation measures again from there. Tracked: the
        // input resampled onto this rig's clock from capture stamps on system time.
        PeerRelation::SharedClock if runs(rel, basis.anchor) => ClockGate::RunStated,
        _ if runs(rel, basis.anchor) => ClockGate::Run,
        PeerRelation::Agree | PeerRelation::Measuring | PeerRelation::Tracked => {
            stop(StopWhy::Measuring, 0.0)
        }
        // Stated, no clock is judged: only the placing is awaited.
        PeerRelation::SharedClock => stop(StopWhy::Placing, 0.0),
        PeerRelation::NotLocked { reason } => stop(
            StopWhy::NotLocked,
            match reason {
                NotLockedReason::CrossRate { over, .. } => over.0,
                NotLockedReason::OwnClock { .. } => basis.own_line_s.unwrap_or(OWN_LINE_S),
                // Never from the audio-fed relation: the joined feed refuses another rate
                // per input before any window is fitted.
                NotLockedReason::OtherRate { .. } => 0.0,
            },
        ),
        PeerRelation::CantTell { .. } => stop(StopWhy::CantTell, 0.0),
    }
}

/// How much deeper than the frozen cutoff a stop's reach must want to go before a new gate
/// is sent, s: the figure grows with the clock by itself, and jitter of the order of a
/// report period must not send a gate a tick.
const REFREEZE_S: f64 = 1.0;

/// A stop's reach as frozen: the instant it was taken and how far back it reached then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FrozenReach {
    at: Instant,
    reach_s: f64,
}

/// How far back a stop of engaged `rig` reaches at `now`, `unvouched` its servo's figure now.
/// The cutoff instant is frozen at the transition into a stop (cleared when it runs again):
/// the figure grows with the clock, so the same cutoff is asked for and the gate stays equal
/// from report to report. A failure during the stop that reaches further back than the frozen
/// cutoff (a re-acquire after a shallow stop) re-freezes it, so the held result precedes it.
pub(super) fn frozen_reach(
    frozen: &mut BTreeMap<RigId, FrozenReach>,
    rig: RigId,
    unvouched: Option<f64>,
    running: bool,
    now: Instant,
) -> Option<f64> {
    match unvouched {
        Some(u) if !running => {
            let fresh = FrozenReach {
                at: now,
                reach_s: u,
            };
            let f = frozen.entry(rig).or_insert(fresh);
            let back = u - now.saturating_duration_since(f.at).as_secs_f64();
            if back > f.reach_s + REFREEZE_S {
                *f = fresh;
            }
            Some(f.reach_s)
        }
        _ => {
            frozen.remove(&rig);
            unvouched
        }
    }
}

/// The span of a rig's own clock line, s, as its clocks state it.
fn line_span(c: &Clocks) -> Option<f64> {
    match c.capture.as_ref()?.rate {
        SampleClock::Measured { span, .. } => Some(span.0),
        _ => None,
    }
}

/// Which side of `kind` is remote, on which rig and in which slot, when it is a transfer
/// function between this rig and one other: both channels on one remote rig share its clock
/// and are not one.
pub(super) fn cross_side(
    kind: &MeasKind,
    inputs: &[RemoteInput],
) -> Option<(RigId, RemoteSide, u16)> {
    let MeasKind::Transfer { config } = kind else {
        return None;
    };
    let input = |ch: u16| {
        let slot = remote_slot(ch)?;
        inputs
            .iter()
            .find(|r| r.slot == slot)
            .map(|r| (r.rig, slot))
    };
    match (
        input(config.reference_input),
        input(config.measurement_input),
    ) {
        (Some((r, s)), None) => Some((r, RemoteSide::Reference, s)),
        (None, Some((r, s))) => Some((r, RemoteSide::Measurement, s)),
        _ => None,
    }
}

/// Where a measurement's delay stands, for what a relock does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DelayMode {
    /// Tracking is off.
    Fixed,
    /// Tracking is on.
    Tracking,
    /// An ambiguous finding awaits the operator's pick: tracking is paused and says nothing
    /// until it is answered.
    AwaitingPick,
}

impl CrossTf {
    pub(super) fn new(rig: RigId, side: RemoteSide, slot: u16) -> Self {
        Self {
            rig,
            side,
            slot,
            sent: None,
            state: CrossTfState::Stopped {
                why: StopWhy::Measuring,
                held: false,
            },
            anchor: None,
            placed: None,
            ran: false,
            stopped: None,
            relock: None,
            settled: None,
            slip: None,
            drift: None,
            late: false,
            gaps: None,
        }
    }

    /// The clocks set `gate` at `now`; the gate to send when it changed. `delay`: what a
    /// relock waits for.
    pub(super) fn judge(
        &mut self,
        gate: ClockGate,
        delay: DelayMode,
        now: Instant,
    ) -> Option<ClockGate> {
        if self.sent == Some(gate) {
            return None;
        }
        self.sent = Some(gate);
        match gate {
            ClockGate::Run | ClockGate::RunStated => {
                if self.ran
                    && let Some((since, from)) = self.stopped.take()
                {
                    self.relock = Some(Relock {
                        after: Seconds(now.duration_since(since).as_secs_f64()),
                        from,
                        outcome: match delay {
                            DelayMode::AwaitingPick => RelockOutcome::Ambiguous,
                            DelayMode::Tracking => RelockOutcome::Tracking,
                            DelayMode::Fixed => RelockOutcome::FindAgain,
                        },
                    });
                    self.settled = None;
                }
                self.ran = true;
                self.stopped = None;
                self.state = CrossTfState::Running;
            }
            ClockGate::Stop { why, .. } => {
                let held = matches!(self.state, CrossTfState::Stopped { held: true, .. });
                if self.ran && self.stopped.is_none() {
                    self.stopped = Some((now, why));
                }
                self.state = CrossTfState::Stopped { why, held };
            }
        }
        Some(gate)
    }

    /// Its input's audio was placed for the `placed`th time under relation `rel`: whether it
    /// must stop and start over for it. Of measured clocks a placing starts the measuring
    /// again, which stops it; of a stated pair nothing else does, while the audio may lie
    /// elsewhere than where its delay was found.
    pub(super) fn placed_anew(&mut self, placed: Option<u32>, rel: &PeerRelation) -> bool {
        let Some(n) = placed else { return false };
        let before = self.placed.replace(n);
        *rel == PeerRelation::SharedClock
            && self.state == CrossTfState::Running
            && before.is_some_and(|b| b != n)
    }

    /// What its job reported; `fs` the stream rate.
    pub(super) fn event(&mut self, e: &CrossEvent, fs: f64, now: Instant) {
        match e {
            CrossEvent::Stopped { held } => {
                if let CrossTfState::Stopped { why, .. } = self.state {
                    self.state = CrossTfState::Stopped { why, held: *held };
                }
            }
            CrossEvent::Relocked { was, now: arrival } => {
                if let Some(r) = &mut self.relock {
                    r.outcome = RelockOutcome::Tracked {
                        delay: Seconds(arrival / fs),
                        was: Seconds(was / fs),
                    };
                    self.settled = Some(now);
                }
            }
            CrossEvent::RelockAmbiguous(_) => {
                if let Some(r) = &mut self.relock {
                    r.outcome = RelockOutcome::Ambiguous;
                }
            }
            CrossEvent::FindAgain => {
                if let Some(r) = &mut self.relock {
                    r.outcome = RelockOutcome::FindAgain;
                }
            }
            CrossEvent::Slipped { by } => {
                self.slip = Some((
                    DelaySlip {
                        by: Seconds(*by as f64 / fs),
                    },
                    now,
                ));
            }
            CrossEvent::Drift(d) => self.drift = *d,
            CrossEvent::Late(on) => self.late = *on,
            CrossEvent::Gaps(g) => {
                self.gaps = g.map(|(spans, frames)| GapsSeen {
                    spans,
                    missing: Seconds(frames as f64 / fs),
                });
            }
        }
    }

    /// The operator answered: a pick or a find settles a relock that waited for one.
    pub(super) fn resolved(&mut self) {
        if self.relock.is_some_and(|r| {
            matches!(
                r.outcome,
                RelockOutcome::Ambiguous | RelockOutcome::FindAgain
            )
        }) {
            self.relock = None;
        }
    }

    /// A find ran: only one that found the delay answers a relock waiting for it; one
    /// without an estimate leaves the delay as unknown as before, and an ambiguous one now
    /// waits for the operator's pick.
    pub(super) fn found(&mut self, outcome: &DelayOutcome) {
        match outcome {
            DelayOutcome::Accepted { .. } => self.resolved(),
            DelayOutcome::Ambiguous { .. } => {
                if let Some(r) = &mut self.relock
                    && r.outcome == RelockOutcome::FindAgain
                {
                    r.outcome = RelockOutcome::Ambiguous;
                }
            }
            DelayOutcome::NoEstimate { .. } => {}
        }
    }

    /// Its entry at `now`: a settled relock and a slip are said for a minute.
    pub(super) fn entry(&mut self, meas: MeasId, now: Instant) -> CrossRigTransfer {
        if self
            .settled
            .is_some_and(|t| now.duration_since(t) >= SHOWN_FOR)
        {
            self.relock = None;
            self.settled = None;
        }
        if self
            .slip
            .is_some_and(|(_, t)| now.duration_since(t) >= SHOWN_FOR)
        {
            self.slip = None;
        }
        CrossRigTransfer {
            meas,
            rig: self.rig,
            side: self.side,
            state: self.state,
            anchor: self.anchor,
            relock: self.relock,
            slip: self.slip.map(|(s, _)| s),
            gaps: self.gaps,
            delay_drift: self.drift.map(Seconds),
            late: self.late,
        }
    }
}

impl Control {
    /// Follows `m` as a transfer function between rigs when it is one, and tells its job
    /// how the clocks stand.
    pub(super) fn cross_start(&mut self, m: &Measurement) {
        let inputs = self
            .stream
            .as_ref()
            .map(|rt| rt.open.config.remote_inputs.clone())
            .unwrap_or_default();
        match cross_side(&m.config.kind, &inputs) {
            Some((rig, side, slot)) => {
                self.remote
                    .cross
                    .insert(m.id, CrossTf::new(rig, side, slot));
                self.remote_publish();
            }
            None => self.cross_stop(m.id),
        }
    }

    pub(super) fn cross_stop(&mut self, id: MeasId) {
        if self.remote.cross.remove(&id).is_some() {
            self.remote_publish();
        }
    }

    /// Sends each cross-rig job the gate its rig's relation sets, where it changed.
    /// `inputs`: the remote inputs as the joiner placed them; `link_offset`: the one in force.
    pub(super) fn cross_sync(
        &mut self,
        inputs: &[RemoteInputStatus],
        link_offset: Option<Seconds>,
    ) {
        let now = Instant::now();
        let mut sends = Vec::new();
        let delays: BTreeMap<MeasId, DelayMode> = self
            .store
            .state()
            .measurements
            .iter()
            .map(|m| {
                let mode = match self.delay_of(m.id) {
                    Some(d) if d.awaiting_pick => DelayMode::AwaitingPick,
                    Some(d) if d.tracking => DelayMode::Tracking,
                    _ => DelayMode::Fixed,
                };
                (m.id, mode)
            })
            .collect();
        let ours = self.store.state().clocks.clone();
        let lag_s = GATE_LAG_S + link_offset.map_or(0.0, |o| o.0);
        let epoch = self.stream.as_ref().map(|rt| rt.epoch);
        let unvouched: BTreeMap<RigId, f64> = self
            .remote
            .cross
            .values()
            .filter_map(|x| {
                let s = self.remote.servo_of(x.rig, epoch).filter(|s| s.engaged)?;
                Some((x.rig, s.unvouched_s))
            })
            .collect();
        for (id, x) in &mut self.remote.cross {
            let rel = self
                .remote
                .watches
                .get(&x.rig)
                .map(|w| w.clock.relation)
                .unwrap_or(PeerRelation::CantTell {
                    reason: CantTellReason::NoAudio,
                });
            let own_line_s = match rel {
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OwnClock { rig, .. },
                } if rig == self.s.rig_id => line_span(&ours),
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OwnClock { rig, .. },
                } => self
                    .remote
                    .sources
                    .get(&rig)
                    .and_then(|s| line_span(&s.clocks)),
                _ => None,
            };
            let anchor = inputs
                .iter()
                .find(|i| i.slot == x.slot)
                .and_then(|i| i.anchor);
            let unvouched_s = frozen_reach(
                &mut self.remote.unvouched_frozen,
                x.rig,
                unvouched.get(&x.rig).copied(),
                runs(&rel, anchor),
                now,
            );
            let basis = GateBasis {
                anchor,
                own_line_s,
                lag_s,
                unvouched_s,
            };
            x.anchor = anchor.or(x.anchor);
            let d = delays.get(id).copied().unwrap_or(DelayMode::Fixed);
            let placed = self
                .remote
                .joined
                .as_ref()
                .filter(|j| Some(j.epoch) == epoch)
                .and_then(|j| j.inputs.iter().find(|i| i.slot == x.slot))
                .filter(|i| i.anchor.is_some())
                .map(|i| i.placed);
            if x.placed_anew(placed, &rel) {
                let stop = ClockGate::Stop {
                    why: StopWhy::Placing,
                    window_s: lag_s,
                };
                sends.extend(x.judge(stop, d, now).map(|g| (*id, g)));
            }
            if let Some(g) = x.judge(gate_of(&rel, &basis), d, now) {
                sends.push((*id, g));
            }
        }
        for (id, g) in sends {
            if let Some(j) = self.jobs.get(&id) {
                j.send(JobCmd::Clocks(g));
            }
        }
    }

    /// Marks each run under way whose remote audio no longer averages: it was let start on
    /// clocks that held ([`Self::clock_placed`]), and what it records after they stopped is
    /// placed by nothing. Kept through the analysis, whose evidence windows reach back over
    /// the audio just recorded; audio that goes missing then is no longer the run's
    /// ([`tells_of_recorded`]).
    pub(super) fn runs_sync(&mut self, inputs: &[RemoteInputStatus]) {
        let Some(run) = self.run_under_way() else {
            return;
        };
        let kind = run.kind;
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let rel = |rig| self.remote.watches.get(&rig).map(|w| w.clock.relation);
        let lost = run.lost(&rt.open.config.remote_inputs, inputs, &rel);
        if lost.is_empty() {
            return;
        }
        let said = |run: &str| {
            for rig in &lost {
                tracing::warn!(
                    "{run}: the clocks between this rig and {rig} did not hold through it"
                );
            }
        };
        let change = match kind {
            RunKind::Sweep => self.sweep.as_mut().map(|a| {
                a.run.clocks_lost.extend(&lost);
                said(&a.run.name);
                Change::Sweep(a.run.clone())
            }),
            RunKind::Dynamics => self.dynamics.as_mut().map(|a| {
                a.run.clocks_lost.extend(&lost);
                said(&a.run.name);
                Change::Dynamics(a.run.clone())
            }),
            RunKind::LevelSteps => self.level_steps.as_mut().map(|a| {
                a.run.clocks_lost.extend(&lost);
                said(&a.run.name);
                Change::LevelSteps(a.run.clone())
            }),
        };
        if let Some(c) = change {
            self.commit(c);
        }
        if kind == RunKind::Sweep {
            self.mark_stored_levels();
        }
    }

    /// The levels a sweep stored before its clocks were lost are of that run too, and played
    /// over the same clocks: whether they had already left is not known.
    fn mark_stored_levels(&mut self) {
        let Some(a) = self.sweep.as_ref() else {
            return;
        };
        let (lost, crosstalk) = (&a.run.clocks_lost, &a.run.crosstalk_inputs);
        let stored: Vec<TraceId> = a.stored.iter().flat_map(|(_, t)| t).copied().collect();
        let traces = self.store.state().traces.iter();
        let marked: Vec<TraceMeta> = traces
            .filter(|t| stored.contains(&t.id))
            .filter_map(|t| {
                let TraceSource::Sweep {
                    measurement_input, ..
                } = t.source
                else {
                    return None;
                };
                let inputs = [&[measurement_input], &crosstalk[..]].concat();
                let clocks_lost = self.clocks_lost_on(lost, &inputs);
                (clocks_lost != t.clocks_lost).then(|| TraceMeta {
                    clocks_lost,
                    ..t.clone()
                })
            })
            .collect();
        for t in marked {
            self.commit(Change::Trace(Patch::Set(t)));
        }
    }

    /// The rigs among `lost` that `inputs` are on, by name: what a trace recorded from them
    /// keeps ([`TraceMeta::clocks_lost`]). The table of remote inputs outlives the stream,
    /// so a run whose stream closed under it still names them.
    pub(super) fn clocks_lost_on(&self, lost: &[RigId], inputs: &[u16]) -> Vec<String> {
        let mut names: Vec<String> = self
            .remote_inputs
            .iter()
            .filter(|r| lost.contains(&r.rig) && inputs.contains(&r.stream_channel()))
            .map(|r| r.rig_name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The remote inputs among `inputs`, each with its name, once every one is placed on this
    /// rig's clock as a transfer across the rigs needs it to run ([`runs`]): a run sets the
    /// remote audio against this rig's reference sample by sample, so audio placed on
    /// arrival, or across clocks that drift apart, would move or smear what it measures.
    pub(super) fn clock_placed(&self, inputs: &[u16]) -> Result<Vec<(u16, String)>, ProtoError> {
        let mut placed = Vec::new();
        for &ch in inputs {
            let Some(r) = self.remote_input(ch) else {
                continue;
            };
            let name = remote_label(r);
            let anchor = self
                .store
                .state()
                .remote
                .inputs
                .iter()
                .find(|i| i.slot == r.slot)
                .and_then(|i| i.anchor);
            let rel = self.remote.watches.get(&r.rig).map(|w| w.clock.relation);
            if !rel.is_some_and(|rel| runs(&rel, anchor)) {
                return Err(refused(format!(
                    "remote input {name} is not placed by the clock yet"
                )));
            }
            placed.push((ch, name));
        }
        Ok(placed)
    }

    /// The cross-rig entries of the `remote` entity.
    pub(super) fn cross_entries(&mut self) -> Vec<CrossRigTransfer> {
        let now = Instant::now();
        self.remote
            .cross
            .iter_mut()
            .map(|(id, x)| x.entry(*id, now))
            .collect()
    }

    /// The operator set the delay or ran a find on `meas`.
    pub(super) fn cross_resolved(&mut self, meas: MeasId) {
        if let Some(x) = self.remote.cross.get_mut(&meas) {
            x.resolved();
        }
    }

    /// A find on `meas` came back with `outcome`.
    pub(super) fn cross_found(&mut self, meas: MeasId, outcome: &DelayOutcome) {
        if let Some(x) = self.remote.cross.get_mut(&meas) {
            x.found(outcome);
        }
    }

    /// A cross-rig job reports.
    pub(super) fn cross_event(&mut self, meas: MeasId, epoch: StreamEpoch, e: CrossEvent) {
        let Some(fs) = self
            .stream
            .as_ref()
            .filter(|rt| rt.epoch == epoch)
            .map(|rt| f64::from(rt.sample_rate))
        else {
            return;
        };
        match &e {
            CrossEvent::Slipped { by } => {
                if let Err(err) = self.slip_delay(meas, *by, fs) {
                    tracing::warn!("delay not moved with the slip: {}", err.msg);
                }
            }
            CrossEvent::RelockAmbiguous(r) => {
                let f = conv::delay_finding(meas, r, fs, WallNs(wall_ns()));
                if let Some(mut d) = self.delay_of(meas).cloned() {
                    // The job paused tracking: the operator picks, as after a find (1c).
                    d.awaiting_pick = matches!(f.outcome, DelayOutcome::Ambiguous { .. });
                    self.commit(Change::Delay(Patch::Set(d)));
                    self.commit_finding(f);
                }
            }
            _ => {}
        }
        if let Some(x) = self.remote.cross.get_mut(&meas) {
            x.event(&e, fs, Instant::now());
        }
        self.remote_publish();
    }

    /// Moves the delay of `meas` by a slip of `by` samples, keeping the operator's offset.
    fn slip_delay(&mut self, meas: MeasId, by: i64, fs: f64) -> Result<(), ProtoError> {
        let d = self.transfer_delay(meas)?;
        let to = (d.applied_samples + by as f64) / fs;
        if !to.is_finite() {
            return Err(invalid("no delay"));
        }
        self.set_delay(meas, Seconds(to), DelaySource::Slip)
            .map(|_| ())
    }
}

#[cfg(test)]
#[path = "cross_rig_tests.rs"]
mod tests;
