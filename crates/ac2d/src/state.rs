//! The state store: one mirrored [`State`], one `rev` counter, serial commits, and the
//! bounded replay buffer behind `state.since` (Q5).
//!
//! Every commit is a [`Change`] carrying an entity's full new value; applying it here and on
//! a client is the same assignment, so a client that applies the events after a snapshot's
//! rev in order holds exactly this state.

use std::collections::VecDeque;
use std::time::Instant;

use ac2_proto::event::{Change, Event, Patch, StateSnapshot};
use ac2_proto::model::{
    Autosave, AutosaveState, Clocks, Generator, Rig, State, Stream, TimingState, TimingStatus,
    WorkingSession,
};
use ac2_proto::units::{DaemonIncarnation, Dbfs, Rev, StreamEpoch};

use crate::config::ReplayLimits;

/// Serial state store.
#[derive(Debug)]
pub(crate) struct Store {
    state: State,
    rev: Rev,
    replay: VecDeque<(Instant, Event)>,
    /// The newest rev whose event no client can take (over the event bound): a
    /// `state.since` from before it must take a snapshot, which holds its value.
    unreplayable: Rev,
    limits: ReplayLimits,
}

impl Store {
    /// Fresh state of a new incarnation: no stream, disarmed generator with no owner.
    pub(crate) fn new(ceiling: Dbfs, ceiling_bound: Dbfs, limits: ReplayLimits) -> Self {
        Self {
            state: State {
                stream: Stream {
                    epoch: StreamEpoch(0),
                    open: None,
                    stopped: None,
                },
                measurements: Vec::new(),
                delays: Vec::new(),
                delay_findings: Vec::new(),
                traces: Vec::new(),
                generator: Generator {
                    rev: Rev(0),
                    lease: None,
                    owner: None,
                    owner_local: false,
                    armed: false,
                    firing: false,
                    settings: None,
                    ceiling,
                    ceiling_not_stored: None,
                    ceiling_bound,
                    last_action: None,
                    played: None,
                    bin_lock: Vec::new(),
                },
                calibrations: Vec::new(),
                line_calibrations: Vec::new(),
                mics: Vec::new(),
                inputs: Vec::new(),
                pairs: Vec::new(),
                outputs: Vec::new(),
                spl_logs: Vec::new(),
                timing: TimingStatus {
                    epoch: 0,
                    state: TimingState::NoStimulus,
                    last_lock: None,
                    drift: None,
                    internal_reference: false,
                },
                // Replaced before the first rev ([`Self::with_clocks`]), so a fresh daemon is
                // at rev 0 with its clocks already stated.
                clocks: Clocks::default(),
                remote: Default::default(),
                sweep: None,
                dynamics: None,
                autosave: Autosave {
                    state: AutosaveState::Off,
                    saved_at: None,
                    log_failures: Vec::new(),
                    rig_logs_held: false,
                },
                recording: None,
                working: WorkingSession {
                    origin: None,
                    dirty: false,
                    saved_at: None,
                    recover: None,
                },
                rig: Rig::default(),
                plans: Vec::new(),
                walks: Vec::new(),
                walk_plans: Vec::new(),
                sim: None,
                sim_map: None,
                sim_fit: None,
                server: ac2_proto::model::ServerSummary {
                    status: ac2_proto::model::NetStatusKind::Off,
                    ctrl: None,
                    port: None,
                    fingerprint: None,
                },
            },
            rev: Rev(0),
            replay: VecDeque::new(),
            unreplayable: Rev(0),
            limits,
        }
    }

    /// The initial state carries the calibration store's contents (rev 0, no events).
    pub(crate) fn with_calibrations(mut self, c: crate::calstore::Contents) -> Self {
        self.state.calibrations = c.calibrations;
        self.state.line_calibrations = c.line_calibrations;
        self.state.mics = c.mics;
        self.state.inputs = c.inputs;
        self.state.pairs = c.pairs;
        self
    }

    /// The initial state carries the plan library (rev 0, no events).
    pub(crate) fn with_plans(mut self, plans: Vec<ac2_proto::model::PlanSpec>) -> Self {
        self.state.plans = plans;
        self
    }

    /// The initial state carries the rig settings' output labels (rev 0, no events).
    pub(crate) fn with_outputs(mut self, outputs: Vec<ac2_proto::model::OutputSetup>) -> Self {
        self.state.outputs = outputs;
        self
    }

    /// The initial rig entity, from the rig settings (rev 0, no events).
    pub(crate) fn with_rig(mut self, rig: Rig) -> Self {
        self.state.rig = rig;
        self
    }

    /// The initial paired rigs, from the rig settings (rev 0, no events).
    pub(crate) fn with_peers(mut self, peers: Vec<ac2_proto::model::RigPeer>) -> Self {
        self.state.remote.peers = peers;
        self
    }

    /// The initial network summary (rev 0, no events).
    pub(crate) fn with_server(mut self, server: ac2_proto::model::ServerSummary) -> Self {
        self.state.server = server;
        self
    }

    /// The clocks as read at start (rev 0, no events).
    pub(crate) fn with_clocks(mut self, clocks: Clocks) -> Self {
        self.state.clocks = clocks;
        self
    }

    /// The initial autosave status (rev 0, no events).
    pub(crate) fn with_autosave(mut self, autosave: Autosave) -> Self {
        self.state.autosave = autosave;
        self
    }

    pub(crate) fn rev(&self) -> Rev {
        self.rev
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// Applies `change`, bumps `rev` and records the event for replay. A measurement's
    /// `rev` and `edit_rev` are stamped here, before the event and the replay copy are made,
    /// so no command path can set them. `rev` is this commit's. `edit_rev` is this commit's
    /// rev when the measurement is new or its configuration differs from the stored one,
    /// else the stored token: a `meas.update` replaces the configuration and nothing else,
    /// so only a commit that changes the configuration can make one built before it
    /// overwrite what its maker never saw. A generator's `rev` and `lease` are stamped the
    /// same way ([`stamp_generator`]).
    pub(crate) fn commit(&mut self, mut change: Change, now: Instant) -> Event {
        self.rev = Rev(self.rev.0 + 1);
        if let Change::Generator(g) = &mut change {
            stamp_generator(&self.state.generator, g, self.rev);
        }
        if let Change::Measurement(Patch::Set(m)) = &mut change {
            let stored = self.state.measurements.iter().find(|o| o.id == m.id);
            m.edit_rev = match stored {
                Some(o) if o.config == m.config => o.edit_rev,
                _ => self.rev,
            };
            m.rev = self.rev;
        }
        apply(&mut self.state, &change);
        let ev = Event {
            rev: self.rev,
            change,
        };
        self.replay.push_back((now, ev.clone()));
        self.evict(now);
        ev
    }

    /// The event of the newest commit, `rev`, is over the event bound: no client can take it,
    /// so it is not replayed either, and a `state.since` spanning it answers
    /// `resync_required`.
    pub(crate) fn not_replayable(&mut self, rev: Rev) {
        self.replay.retain(|(_, e)| e.rev != rev);
        self.unreplayable = self.unreplayable.max(rev);
    }

    fn evict(&mut self, now: Instant) {
        while self.replay.len() > self.limits.events {
            self.replay.pop_front();
        }
        while self
            .replay
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > self.limits.age)
        {
            self.replay.pop_front();
        }
    }

    /// Events after `rev`, or `Err(oldest replayable rev)` when the gap has been evicted (or
    /// `rev` is not from this incarnation's history).
    pub(crate) fn since(&mut self, rev: Rev, now: Instant) -> Result<Vec<Event>, Rev> {
        self.evict(now);
        let oldest = self
            .replay
            .front()
            .map_or(Rev(self.rev.0 + 1), |(_, e)| e.rev)
            .max(Rev(self.unreplayable.0 + 1));
        if rev > self.rev || rev.0 + 1 < oldest.0 {
            return Err(oldest);
        }
        Ok(self
            .replay
            .iter()
            .filter(|(_, e)| e.rev > rev)
            .map(|(_, e)| e.clone())
            .collect())
    }

    pub(crate) fn snapshot(&self, incarnation: DaemonIncarnation) -> StateSnapshot {
        StateSnapshot {
            state: self.state.clone(),
            rev: self.rev,
            daemon_incarnation: incarnation,
            stream_epoch: self.state.stream.epoch,
        }
    }
}

/// Stamps a generator commit at `rev`: its `rev` moves only when what it plays or may play
/// (owner, lease, armed, firing, settings, the frequency played and its bin lock) changes,
/// so an audit or a ceiling alone leaves it; a holder without a lease id is a new lease,
/// named by this commit's rev; no holder, no lease. Stamped here so no command path can
/// set either.
fn stamp_generator(stored: &Generator, g: &mut Generator, rev: Rev) {
    if g.owner.is_none() {
        g.lease = None;
    } else if g.lease.is_none() {
        g.lease = Some(rev);
    }
    let same = stored.owner == g.owner
        && stored.lease == g.lease
        && stored.armed == g.armed
        && stored.firing == g.firing
        && stored.settings == g.settings
        && stored.played == g.played
        && stored.bin_lock == g.bin_lock;
    g.rev = if same { stored.rev } else { rev };
}

/// Replaces the entity with the same key, or appends it (ids are allocated increasing, so
/// keyed lists stay in creation order).
fn upsert<T: Clone, K: PartialEq>(v: &mut Vec<T>, patch: &Patch<T, K>, key: impl Fn(&T) -> K) {
    match patch {
        Patch::Set(x) => {
            let k = key(x);
            match v.iter().position(|e| key(e) == k) {
                Some(i) => v[i] = x.clone(),
                None => v.push(x.clone()),
            }
        }
        Patch::Deleted(k) => v.retain(|e| key(e) != *k),
    }
}

/// As [`upsert`], keeping `v` sorted by key: a measurement becomes a transfer after others
/// were made, so its delay is not always the newest key.
fn upsert_sorted<T: Clone, K: Ord>(v: &mut Vec<T>, patch: &Patch<T, K>, key: impl Fn(&T) -> K) {
    match patch {
        Patch::Set(x) => match v.binary_search_by_key(&key(x), &key) {
            Ok(i) => v[i] = x.clone(),
            Err(i) => v.insert(i, x.clone()),
        },
        Patch::Deleted(k) => v.retain(|e| key(e) != *k),
    }
}

/// Applies one change: plain assignment of the entity's new value.
pub(crate) fn apply(s: &mut State, c: &Change) {
    match c {
        Change::Stream(x) => s.stream = x.clone(),
        Change::Measurement(p) => upsert(&mut s.measurements, p, |m| m.id),
        Change::Delay(p) => upsert_sorted(&mut s.delays, p, |d| d.meas),
        Change::DelayFinding(p) => upsert_sorted(&mut s.delay_findings, p, |f| f.meas),
        Change::Trace(p) => upsert(&mut s.traces, p, |t| t.id),
        Change::Generator(g) => s.generator = g.clone(),
        Change::Calibration(p) => upsert(&mut s.calibrations, p, |c| c.key.clone()),
        Change::LineCalibration(p) => upsert(&mut s.line_calibrations, p, |c| c.key.clone()),
        Change::Mic(p) => upsert(&mut s.mics, p, |m| m.name.clone()),
        Change::Inputs(i) => {
            s.inputs = i.inputs.clone();
            s.pairs = i.pairs.clone();
        }
        Change::Outputs(o) => s.outputs = o.clone(),
        Change::SplLog(p) => upsert(&mut s.spl_logs, p, |l| l.meas),
        Change::Timing(t) => s.timing = *t,
        Change::Clocks(c) => s.clocks = c.clone(),
        Change::Remote(r) => s.remote = r.clone(),
        Change::Sweep(r) => s.sweep = Some(r.clone()),
        Change::Dynamics(r) => s.dynamics = Some(r.clone()),
        Change::Autosave(a) => s.autosave = a.clone(),
        Change::Recording(r) => s.recording = Some(r.clone()),
        Change::Working(w) => s.working = w.clone(),
        Change::Rig(r) => s.rig = r.clone(),
        Change::Plan(p) => upsert(&mut s.plans, p, |p| p.name.clone()),
        Change::Walk(p) => upsert(&mut s.walks, p, |w| w.id),
        Change::WalkPlan(p) => upsert(&mut s.walk_plans, p, |p| p.name.clone()),
        Change::Sim(r) => s.sim = Some(r.clone()),
        Change::SimMap(r) => s.sim_map = r.clone(),
        Change::SimFit(f) => s.sim_fit.clone_from(f),
        Change::Server(v) => s.server.clone_from(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn store(events: usize) -> Store {
        Store::new(
            Dbfs(-10.0),
            Dbfs(-10.0),
            ReplayLimits {
                events,
                age: Duration::from_secs(60),
            },
        )
    }

    fn bump(s: &mut Store, now: Instant) -> Event {
        let mut g = s.state().generator.clone();
        g.armed = !g.armed;
        s.commit(Change::Generator(g), now)
    }

    #[test]
    fn since_replays_and_expires() {
        let t0 = Instant::now();
        let mut s = store(4);
        for _ in 0..3 {
            bump(&mut s, t0);
        }
        assert_eq!(s.since(Rev(0), t0).expect("replayable").len(), 3);
        assert_eq!(s.since(Rev(3), t0).expect("replayable").len(), 0);
        for _ in 0..3 {
            bump(&mut s, t0);
        }
        // Six commits, four kept: revs 3..=6; since(2) still works, since(1) does not.
        assert_eq!(s.since(Rev(2), t0).expect("replayable").len(), 4);
        assert_eq!(s.since(Rev(1), t0), Err(Rev(3)));
        assert_eq!(s.since(Rev(99), t0), Err(Rev(3)));
        // Age eviction.
        let later = t0 + Duration::from_secs(61);
        assert_eq!(s.since(Rev(5), later), Err(Rev(7)));
        assert_eq!(s.since(Rev(6), later).expect("current").len(), 0);
    }

    /// An event over the bound is not replayed: a `state.since` from before it takes a
    /// snapshot, one from it on replays what came after.
    #[test]
    fn an_unreplayable_rev_bars_a_since_across_it() {
        let t0 = Instant::now();
        let mut s = store(16);
        for _ in 0..3 {
            bump(&mut s, t0);
        }
        let big = bump(&mut s, t0);
        s.not_replayable(big.rev);
        bump(&mut s, t0);
        assert_eq!(s.since(Rev(2), t0), Err(Rev(5)));
        assert_eq!(s.since(Rev(3), t0), Err(Rev(5)));
        let after: Vec<_> = s
            .since(Rev(4), t0)
            .expect("replayable")
            .iter()
            .map(|e| e.rev)
            .collect();
        assert_eq!(after, vec![Rev(5)]);
    }

    #[test]
    fn events_reproduce_state() {
        let t0 = Instant::now();
        let mut s = store(100);
        let base = s.state().clone();
        let mut evs = Vec::new();
        for _ in 0..5 {
            evs.push(bump(&mut s, t0));
        }
        let mut mirror = base;
        for e in &evs {
            apply(&mut mirror, &e.change);
        }
        assert_eq!(&mirror, s.state());
    }
}
