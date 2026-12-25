//! Mirrored daemon state (Q5) as a pure state machine.
//!
//! [`Mirror`] consumes keepalives, events and the replies to `state.snapshot` /
//! `state.since`, and says which request it needs next ([`Need`]). It never performs I/O, so
//! every path of the sync procedure is testable without sockets; the client's sync task
//! (`client.rs`) feeds it and executes its needs.
//!
//! Procedure (docs/design/q2-q5-q6-protocol.md):
//! 1. `evt` and `ka` are subscribed before anything else; events are buffered.
//! 2. The first `ka` proves the subscription live → snapshot (rev R).
//! 3. Buffered events with rev > R are applied in order, then live ones.
//! 4. An event with rev > last + 1 → `state.since(last)`; `resync_required` → snapshot.
//! 5. A `ka` of another incarnation → drop everything and resync from step 2.
//! 6. `ka.rev` ahead of the last applied rev for more than 1 s → `state.since` (catches a
//!    missed final patch).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_proto::frame::{DaemonHealth, GenSummary, KaMeta};
use ac2_proto::model::{AutosaveState, ClientRole, State, TimingState};
use ac2_proto::units::{ClientId, DaemonIncarnation, Rev, StreamEpoch};
use ac2_proto::{Change, Event, FrameStamp, Patch, StateSnapshot};

/// No `ka` for this long: the daemon is not responding.
pub const KA_TIMEOUT: Duration = Duration::from_millis(1500);
/// `ka.rev` ahead of the applied rev for this long: fetch the missed events.
pub const REV_AHEAD_GRACE: Duration = Duration::from_secs(1);
/// Window of the clock-offset estimate.
pub const CLOCK_WINDOW: Duration = Duration::from_secs(10);
/// Least time between two identical sync requests after a failure.
pub const RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// What the mirror needs from the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// `state.snapshot`.
    Snapshot,
    /// `state.since(rev)`.
    Since(Rev),
    /// The daemon restarted: `hello` again (new client id, new dedup scope), then snapshot.
    Rehello,
}

/// Where the procedure is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Subscribed; waiting for the first `ka`.
    AwaitKa,
    /// A snapshot is needed (or in flight).
    NeedSnapshot,
    /// Mirroring.
    Live,
}

/// Clock offset `daemon − local`, estimated from keepalives.
///
/// Each `ka` gives `daemon_wall_ns − local_receive_ns = θ − d`, where θ is the true offset
/// and d ≥ 0 the delivery delay (queueing, scheduling). Every sample is therefore a lower
/// bound on θ, and the tightest one — the largest sample, i.e. the least-delayed `ka` — over
/// the window is the estimate; queueing only ever lowers samples and so never moves it.
#[derive(Debug, Clone, Default)]
pub struct ClockEstimator {
    samples: VecDeque<(Instant, i128)>,
}

impl ClockEstimator {
    /// Adds one keepalive sample.
    pub fn add(&mut self, at: Instant, daemon_wall_ns: u64, local_wall_ns: i128) {
        self.samples
            .push_back((at, i128::from(daemon_wall_ns) - local_wall_ns));
        while let Some((t, _)) = self.samples.front() {
            if at.saturating_duration_since(*t) > CLOCK_WINDOW {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// Estimated `daemon − local` offset, ns.
    pub fn offset_ns(&self) -> Option<i128> {
        self.samples.iter().map(|(_, s)| *s).max()
    }
}

/// Published view of the mirror.
#[derive(Debug, Clone)]
pub struct MirrorView {
    /// Procedure phase.
    pub phase: Phase,
    /// Incarnation of the daemon the state belongs to.
    pub incarnation: Option<DaemonIncarnation>,
    /// Newest stream epoch seen (ka, snapshot or stream event).
    pub stream_epoch: Option<StreamEpoch>,
    /// Last applied rev.
    pub rev: Rev,
    /// Mirrored state; `None` until the first snapshot (and after an incarnation change).
    pub state: Option<Arc<State>>,
    /// The daemon started and is still reading its stored session: `state` is `None`, and a
    /// snapshot is asked for until it holds the session.
    pub restoring: bool,
    /// When the last `ka` arrived.
    pub last_ka: Option<Instant>,
    /// When this connection was made. The daemon's silence is counted from here until the
    /// first keepalive, so a fresh connection gets the same grace as a running one.
    pub connected: Instant,
    /// Generator summary from the last `ka`.
    pub generator: Option<GenSummary>,
    /// Timing state from the last `ka`.
    pub timing: Option<TimingState>,
    /// The daemon's host and audio health from the last `ka`.
    pub health: Option<DaemonHealth>,
    /// `ka.rev` of the last `ka`.
    pub ka_rev: Option<Rev>,
    /// Clock offset `daemon − local`, ns.
    pub clock_offset_ns: Option<i128>,
    /// Snapshots taken.
    pub snapshots: u64,
    /// `state.since` requests made (gaps and missed final patches).
    pub since_requests: u64,
    /// Daemon restarts seen.
    pub incarnation_changes: u64,
    /// The identity the daemon bound to this connection, from the `welcome` of the
    /// incarnation shown; `None` while a restarted daemon has not answered `hello` yet. A
    /// restarted daemon binds a new identity, so "owned by me" must be judged with this,
    /// never with an id kept from an earlier connect.
    pub client_id: Option<ClientId>,
    /// What this connection may do, from the same `welcome` as `client_id`; `None` with it.
    pub role: Option<ClientRole>,
}

impl MirrorView {
    /// The state is mirrored and current as far as the client knows.
    pub fn synced(&self) -> bool {
        self.phase == Phase::Live && self.state.is_some()
    }

    /// A keepalive arrived within [`KA_TIMEOUT`] of `now`.
    pub fn responding(&self, now: Instant) -> bool {
        self.last_ka
            .is_some_and(|t| now.saturating_duration_since(t) < KA_TIMEOUT)
    }

    /// How long the daemon has been silent: since the last keepalive, or since the
    /// connection was made if none has arrived yet.
    pub fn silent_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_ka.unwrap_or(self.connected))
    }
}

/// The sync state machine.
#[derive(Debug)]
pub struct Mirror {
    enabled: bool,
    phase: Phase,
    incarnation: Option<DaemonIncarnation>,
    epoch: Option<StreamEpoch>,
    rev: Rev,
    state: Option<Arc<State>>,
    restoring: bool,
    /// Events not yet applicable (before the snapshot, or after a gap), by rev.
    pending: BTreeMap<Rev, Event>,
    ahead_since: Option<Instant>,
    last_request: Option<(Need, Instant)>,
    last_ka: Option<Instant>,
    connected: Instant,
    ka: Option<KaMeta>,
    clock: ClockEstimator,
    snapshots: u64,
    since_requests: u64,
    incarnation_changes: u64,
}

impl Mirror {
    /// A mirror. With `enabled = false` only keepalives are tracked (liveness, clock,
    /// incarnation); no snapshot is ever requested.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            phase: Phase::AwaitKa,
            incarnation: None,
            epoch: None,
            rev: Rev(0),
            state: None,
            restoring: false,
            pending: BTreeMap::new(),
            ahead_since: None,
            last_request: None,
            last_ka: None,
            connected: Instant::now(),
            ka: None,
            clock: ClockEstimator::default(),
            snapshots: 0,
            since_requests: 0,
            incarnation_changes: 0,
        }
    }

    /// Current view.
    pub fn view(&self) -> MirrorView {
        MirrorView {
            phase: self.phase,
            incarnation: self.incarnation,
            stream_epoch: self.epoch,
            rev: self.rev,
            state: self.state.clone(),
            restoring: self.restoring,
            last_ka: self.last_ka,
            connected: self.connected,
            generator: self.ka.as_ref().map(|k| k.generator.clone()),
            timing: self.ka.as_ref().map(|k| k.timing),
            health: self.ka.as_ref().map(|k| k.health.clone()),
            ka_rev: self.ka.as_ref().map(|k| k.rev),
            clock_offset_ns: self.clock.offset_ns(),
            snapshots: self.snapshots,
            since_requests: self.since_requests,
            incarnation_changes: self.incarnation_changes,
            client_id: None,
            role: None,
        }
    }

    fn bump_epoch(&mut self, e: StreamEpoch) {
        if self.epoch.is_none_or(|cur| e > cur) {
            self.epoch = Some(e);
        }
    }

    fn request(&mut self, need: Need, now: Instant) -> Option<Need> {
        if matches!(need, Need::Since(_)) {
            self.since_requests += 1;
        }
        self.last_request = Some((need, now));
        Some(need)
    }

    /// The daemon answered a request: as alive as a keepalive says. A snapshot fetched as a
    /// transfer holds the sync task from its keepalives for as long as the link takes.
    pub fn on_answer(&mut self, now: Instant) {
        self.last_ka = Some(now);
    }

    /// A keepalive arrived.
    pub fn on_ka(
        &mut self,
        stamp: &FrameStamp,
        meta: KaMeta,
        now: Instant,
        local_wall_ns: i128,
    ) -> Option<Need> {
        self.clock.add(now, meta.daemon_wall_ns.0, local_wall_ns);
        self.last_ka = Some(now);
        let ka_rev = meta.rev;
        self.ka = Some(meta);
        if self.incarnation != Some(stamp.daemon_incarnation) {
            let restarted = self.incarnation.is_some();
            self.incarnation = Some(stamp.daemon_incarnation);
            self.epoch = Some(stamp.stream_epoch);
            self.state = None;
            self.restoring = false;
            self.rev = Rev(0);
            self.pending.clear();
            self.ahead_since = None;
            if restarted {
                self.incarnation_changes += 1;
            }
            if !self.enabled {
                return None;
            }
            self.phase = Phase::NeedSnapshot;
            let need = if restarted {
                Need::Rehello
            } else {
                Need::Snapshot
            };
            return self.request(need, now);
        }
        self.bump_epoch(stamp.stream_epoch);
        if !self.enabled {
            return None;
        }
        match self.phase {
            Phase::AwaitKa => {
                self.phase = Phase::NeedSnapshot;
                self.request(Need::Snapshot, now)
            }
            Phase::NeedSnapshot => self.retry(now),
            Phase::Live => {
                if ka_rev > self.rev {
                    let since = *self.ahead_since.get_or_insert(now);
                    if now.saturating_duration_since(since) > REV_AHEAD_GRACE {
                        self.ahead_since = Some(now);
                        return self.request(Need::Since(self.rev), now);
                    }
                } else {
                    self.ahead_since = None;
                }
                None
            }
        }
    }

    /// An event arrived on `evt`.
    pub fn on_event(&mut self, ev: Event, now: Instant) -> Option<Need> {
        if !self.enabled {
            return None;
        }
        if self.phase != Phase::Live {
            self.pending.insert(ev.rev, ev);
            return None;
        }
        if ev.rev <= self.rev {
            return None;
        }
        self.pending.insert(ev.rev, ev);
        self.apply_pending(now)
    }

    /// The reply to `state.snapshot`.
    pub fn on_snapshot(&mut self, snap: StateSnapshot, now: Instant) -> Option<Need> {
        if !self.enabled {
            return None;
        }
        if self
            .incarnation
            .is_some_and(|i| i != snap.daemon_incarnation)
        {
            // Taken from another incarnation than the keepalives say: the daemon restarted
            // between the two; the next `ka` decides.
            self.phase = Phase::NeedSnapshot;
            return None;
        }
        self.incarnation = Some(snap.daemon_incarnation);
        self.restoring = snap.state.autosave.state == AutosaveState::Restoring;
        if self.restoring {
            // Not the session, so never shown as one: asked for again until it is.
            self.state = None;
            self.phase = Phase::NeedSnapshot;
            self.last_request = Some((Need::Snapshot, now));
            return None;
        }
        self.bump_epoch(snap.stream_epoch);
        self.bump_epoch(snap.state.stream.epoch);
        self.rev = snap.rev;
        self.state = Some(Arc::new(snap.state));
        self.phase = Phase::Live;
        self.snapshots += 1;
        self.ahead_since = None;
        self.last_request = None;
        let r = self.rev;
        self.pending.retain(|rev, _| *rev > r);
        self.apply_pending(now)
    }

    /// The events of a `state.since` reply.
    pub fn on_since(&mut self, events: Vec<Event>, now: Instant) -> Option<Need> {
        if !self.enabled || self.phase != Phase::Live {
            return None;
        }
        for ev in events {
            if ev.rev > self.rev {
                self.pending.insert(ev.rev, ev);
            }
        }
        self.last_request = None;
        self.apply_pending(now)
    }

    /// `state.since` answered `resync_required`.
    pub fn on_resync_required(&mut self, now: Instant) -> Option<Need> {
        if !self.enabled {
            return None;
        }
        self.phase = Phase::NeedSnapshot;
        self.request(Need::Snapshot, now)
    }

    /// Whether [`Mirror::on_tick`] can do anything now or soon: a snapshot or `since` is
    /// outstanding, or a keepalive announced a rev not applied yet. While mirroring with
    /// nothing outstanding the tick has nothing to check, and the sync task can sleep until
    /// the next message.
    pub fn needs_tick(&self) -> bool {
        if !self.enabled {
            return false;
        }
        match self.phase {
            Phase::AwaitKa => false,
            Phase::NeedSnapshot => true,
            Phase::Live => {
                !self.pending.is_empty() || self.ka.as_ref().is_some_and(|k| k.rev > self.rev)
            }
        }
    }

    /// Periodic check: retries failed requests, and the 1 s missed-patch rule.
    pub fn on_tick(&mut self, now: Instant) -> Option<Need> {
        if !self.enabled {
            return None;
        }
        match self.phase {
            Phase::AwaitKa => None,
            Phase::NeedSnapshot => self.retry(now),
            Phase::Live => {
                if !self.pending.is_empty() {
                    return self.retry_need(Need::Since(self.rev), now);
                }
                let ka_rev = self.ka.as_ref().map(|k| k.rev)?;
                if ka_rev > self.rev
                    && self
                        .ahead_since
                        .is_some_and(|s| now.saturating_duration_since(s) > REV_AHEAD_GRACE)
                {
                    self.ahead_since = Some(now);
                    return self.request(Need::Since(self.rev), now);
                }
                None
            }
        }
    }

    /// A requested call failed (timeout, transport); it is retried on a later tick.
    pub fn on_request_failed(&mut self, now: Instant) {
        if let Some((n, _)) = self.last_request {
            self.last_request = Some((n, now));
        }
    }

    fn retry(&mut self, now: Instant) -> Option<Need> {
        self.retry_need(Need::Snapshot, now)
    }

    fn retry_need(&mut self, need: Need, now: Instant) -> Option<Need> {
        match self.last_request {
            Some((_, t)) if now.saturating_duration_since(t) < RETRY_INTERVAL => None,
            _ => self.request(need, now),
        }
    }

    fn apply_pending(&mut self, now: Instant) -> Option<Need> {
        while let Some(entry) = self.pending.first_entry() {
            let rev = *entry.key();
            if rev <= self.rev {
                entry.remove();
            } else if rev.0 == self.rev.0 + 1 {
                let ev = entry.remove();
                self.apply(ev);
            } else {
                // Gap: rev > last + 1.
                return self.retry_need(Need::Since(self.rev), now);
            }
        }
        if self.ka.as_ref().is_some_and(|k| k.rev <= self.rev) {
            self.ahead_since = None;
        }
        None
    }

    fn apply(&mut self, ev: Event) {
        self.rev = ev.rev;
        if let Change::Stream(s) = &ev.change {
            self.bump_epoch(s.epoch);
        }
        if let Some(state) = self.state.as_mut() {
            apply_change(Arc::make_mut(state), ev.change);
        }
    }
}

fn upsert<T, K: PartialEq>(v: &mut Vec<T>, patch: Patch<T, K>, key: impl Fn(&T) -> K) {
    match patch {
        Patch::Set(x) => {
            let k = key(&x);
            match v.iter_mut().find(|e| key(e) == k) {
                Some(slot) => *slot = x,
                None => v.push(x),
            }
        }
        Patch::Deleted(k) => v.retain(|e| key(e) != k),
    }
}

/// As [`upsert`], keeping `v` sorted by key: a measurement becomes a transfer after others
/// were made, so its delay is not always the newest key.
fn upsert_sorted<T, K: Ord>(v: &mut Vec<T>, patch: Patch<T, K>, key: impl Fn(&T) -> K) {
    match patch {
        Patch::Set(x) => match v.binary_search_by_key(&key(&x), &key) {
            Ok(i) => v[i] = x,
            Err(i) => v.insert(i, x),
        },
        Patch::Deleted(k) => v.retain(|e| key(e) != k),
    }
}

/// Applies one change to a state: assignment of the entity's full new value.
pub fn apply_change(s: &mut State, c: Change) {
    match c {
        Change::Stream(x) => s.stream = x,
        Change::Measurement(p) => upsert(&mut s.measurements, p, |m| m.id),
        Change::Delay(p) => upsert_sorted(&mut s.delays, p, |d| d.meas),
        Change::DelayFinding(p) => upsert_sorted(&mut s.delay_findings, p, |f| f.meas),
        Change::Trace(p) => upsert(&mut s.traces, p, |t| t.id),
        Change::Generator(g) => s.generator = g,
        Change::Calibration(p) => upsert(&mut s.calibrations, p, |c| c.key.clone()),
        Change::LineCalibration(p) => upsert(&mut s.line_calibrations, p, |c| c.key.clone()),
        Change::Mic(p) => upsert(&mut s.mics, p, |m| m.name.clone()),
        Change::Inputs(i) => {
            s.inputs = i.inputs.clone();
            s.pairs = i.pairs.clone();
        }
        Change::Outputs(o) => s.outputs = o.clone(),
        Change::SplLog(p) => upsert(&mut s.spl_logs, p, |l| l.meas),
        Change::Timing(t) => s.timing = t,
        Change::Clocks(c) => s.clocks = c,
        Change::Remote(r) => s.remote = r,
        Change::Sweep(r) => s.sweep = Some(r),
        Change::Dynamics(r) => s.dynamics = Some(r),
        Change::LevelSteps(r) => s.level_steps = Some(r),
        Change::Autosave(a) => s.autosave = a,
        Change::Working(w) => s.working = w,
        Change::Recording(r) => s.recording = Some(r),
        Change::Rig(r) => s.rig = r,
        Change::Plan(p) => upsert(&mut s.plans, p, |p| p.name.clone()),
        Change::Walk(p) => upsert(&mut s.walks, p, |w| w.id),
        Change::WalkPlan(p) => upsert(&mut s.walk_plans, p, |p| p.name.clone()),
        Change::Sim(r) => s.sim = Some(r),
        Change::SimMap(r) => s.sim_map = r,
        Change::SimFit(f) => s.sim_fit = f,
        Change::Server(v) => s.server = v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::Measurement;
    use ac2_proto::samples;
    use ac2_proto::units::{MeasId, WallNs};

    fn ka(inc: u64, rev: u64) -> (FrameStamp, KaMeta) {
        let mut stamp = samples::stamp(None);
        stamp.daemon_incarnation = DaemonIncarnation(inc);
        let meta = KaMeta {
            rev: Rev(rev),
            daemon_wall_ns: WallNs(1_000),
            timing: TimingState::NoStimulus,
            generator: GenSummary {
                armed: false,
                firing: false,
            },
            health: DaemonHealth {
                host: "rig".into(),
                cpu: None,
                memory: None,
                audio: None,
            },
        };
        (stamp, meta)
    }

    fn snap(inc: u64, rev: u64) -> StateSnapshot {
        StateSnapshot {
            state: samples::state(),
            rev: Rev(rev),
            daemon_incarnation: DaemonIncarnation(inc),
            stream_epoch: StreamEpoch(2),
        }
    }

    fn meas_ev(rev: u64, id: u32) -> Event {
        let mut m: Measurement = samples::state().measurements[0].clone();
        m.id = MeasId(id);
        Event {
            rev: Rev(rev),
            change: Change::Measurement(Patch::Set(m)),
        }
    }

    #[test]
    fn buffered_events_after_snapshot_and_gap() {
        let t0 = Instant::now();
        let mut m = Mirror::new(true);
        assert_eq!(m.on_event(meas_ev(10, 7), t0), None);
        let (s, k) = ka(1, 10);
        assert_eq!(m.on_ka(&s, k, t0, 0), Some(Need::Snapshot));
        assert_eq!(m.on_event(meas_ev(11, 8), t0), None);
        // Snapshot at 10: event 10 is already in it, 11 applies.
        assert_eq!(m.on_snapshot(snap(1, 10), t0), None);
        let v = m.view();
        assert!(v.synced());
        assert_eq!(v.rev, Rev(11));
        let st = v.state.unwrap_or_else(|| panic!("state"));
        assert!(st.measurements.iter().any(|x| x.id == MeasId(8)));
        assert!(!st.measurements.iter().any(|x| x.id == MeasId(7)));
        // Gap: 13 arrives, 12 missing.
        assert_eq!(m.on_event(meas_ev(13, 9), t0), Some(Need::Since(Rev(11))));
        assert_eq!(m.on_since(vec![meas_ev(12, 10), meas_ev(13, 9)], t0), None);
        assert_eq!(m.view().rev, Rev(13));
    }

    #[test]
    fn missed_final_patch_and_restart() {
        let t0 = Instant::now();
        let mut m = Mirror::new(true);
        let (s, k) = ka(1, 5);
        assert_eq!(m.on_ka(&s, k, t0, 0), Some(Need::Snapshot));
        assert_eq!(m.on_snapshot(snap(1, 5), t0), None);
        let (s, k) = ka(1, 6);
        assert_eq!(m.on_ka(&s, k, t0, 0), None);
        let t1 = t0 + Duration::from_millis(1100);
        let (s, k) = ka(1, 6);
        assert_eq!(m.on_ka(&s, k, t1, 0), Some(Need::Since(Rev(5))));
        // Restart: new incarnation drops the state.
        let (s, k) = ka(2, 1);
        assert_eq!(m.on_ka(&s, k, t1, 0), Some(Need::Rehello));
        assert!(m.view().state.is_none());
        assert_eq!(m.view().incarnation_changes, 1);
        assert_eq!(m.on_resync_required(t1), Some(Need::Snapshot));
    }

    #[test]
    fn ticks_only_while_something_is_outstanding() {
        let t0 = Instant::now();
        let mut m = Mirror::new(true);
        assert!(!m.needs_tick(), "waiting for the first ka");
        let (s, k) = ka(1, 5);
        assert_eq!(m.on_ka(&s, k, t0, 0), Some(Need::Snapshot));
        assert!(m.needs_tick(), "snapshot outstanding");
        assert_eq!(m.on_snapshot(snap(1, 5), t0), None);
        assert!(!m.needs_tick(), "mirroring, nothing outstanding");
        let (s, k) = ka(1, 6);
        assert_eq!(m.on_ka(&s, k, t0, 0), None);
        assert!(m.needs_tick(), "ka announced rev 6, not applied");
        assert!(!Mirror::new(false).needs_tick());
    }

    /// Mirroring at `rev` with nothing outstanding.
    fn live(rev: u64, t0: Instant) -> Mirror {
        let mut m = Mirror::new(true);
        let (s, k) = ka(1, rev);
        assert_eq!(m.on_ka(&s, k, t0, 0), Some(Need::Snapshot));
        assert_eq!(m.on_snapshot(snap(1, rev), t0), None);
        m
    }

    /// A keepalive may run ahead of its event briefly; only one still ahead after
    /// [`REV_AHEAD_GRACE`] has its events fetched, by the tick when no later keepalive comes.
    #[test]
    fn a_missed_final_patch_is_fetched_by_the_tick_after_the_grace() {
        let t0 = Instant::now();
        let mut m = live(5, t0);
        let (s, k) = ka(1, 6);
        assert_eq!(m.on_ka(&s, k, t0, 0), None);
        let early = t0 + REV_AHEAD_GRACE - Duration::from_millis(100);
        assert_eq!(m.on_tick(early), None);
        let late = t0 + REV_AHEAD_GRACE + Duration::from_millis(100);
        assert_eq!(m.on_tick(late), Some(Need::Since(Rev(5))));
        assert_eq!(m.on_since(vec![meas_ev(6, 9)], late), None);
        let v = m.view();
        assert_eq!(v.rev, Rev(6));
        assert_eq!((v.snapshots, v.since_requests), (1, 1));
        assert!(!m.needs_tick());
    }

    /// A gap is asked for once while the request is outstanding, however many later events
    /// arrive, and filled without a new snapshot.
    #[test]
    fn a_gap_is_filled_by_one_since() {
        let t0 = Instant::now();
        let mut m = live(5, t0);
        assert_eq!(m.on_event(meas_ev(7, 9), t0), Some(Need::Since(Rev(5))));
        let t1 = t0 + RETRY_INTERVAL / 2;
        assert_eq!(m.on_event(meas_ev(8, 10), t1), None);
        assert_eq!(m.on_tick(t1), None);
        assert_eq!(m.on_since(vec![meas_ev(6, 8), meas_ev(7, 9)], t1), None);
        let v = m.view();
        assert_eq!(v.rev, Rev(8));
        assert_eq!((v.snapshots, v.since_requests), (1, 1));
    }

    /// Events the daemon no longer holds (`resync_required`): a second snapshot, which
    /// replaces the state and applies what arrived after it.
    #[test]
    fn an_expired_replay_takes_a_new_snapshot() {
        let t0 = Instant::now();
        let mut m = live(5, t0);
        assert_eq!(m.on_event(meas_ev(9, 9), t0), Some(Need::Since(Rev(5))));
        assert_eq!(m.on_resync_required(t0), Some(Need::Snapshot));
        assert!(!m.view().synced());
        assert_eq!(m.on_event(meas_ev(10, 10), t0), None);
        assert_eq!(m.on_snapshot(snap(1, 9), t0), None);
        let v = m.view();
        assert!(v.synced());
        assert_eq!(v.rev, Rev(10));
        assert_eq!(v.snapshots, 2);
        let st = v.state.unwrap_or_else(|| panic!("state"));
        assert!(st.measurements.iter().any(|x| x.id == MeasId(10)));
    }

    /// Responding while keepalives come within [`KA_TIMEOUT`]; silence counts from the
    /// last one.
    #[test]
    fn not_responding_after_missing_keepalives() {
        let t0 = Instant::now();
        let m = live(5, t0);
        let v = m.view();
        assert!(v.responding(t0 + KA_TIMEOUT - Duration::from_millis(1)));
        assert!(!v.responding(t0 + KA_TIMEOUT));
        assert_eq!(v.silent_for(t0 + KA_TIMEOUT), KA_TIMEOUT);
        let mut m = m;
        let (s, k) = ka(1, 5);
        let t1 = t0 + 2 * KA_TIMEOUT;
        assert_eq!(m.on_ka(&s, k, t1, 0), None);
        assert!(m.view().responding(t1));
        // A reply during a long snapshot fetch, with no keepalive taken meanwhile.
        let t2 = t1 + 2 * KA_TIMEOUT;
        m.on_answer(t2);
        assert!(m.view().responding(t2));
    }

    #[test]
    fn clock_takes_least_delayed_sample() {
        let t0 = Instant::now();
        let mut c = ClockEstimator::default();
        c.add(t0, 1_000, 900); // delay-free: θ = 100
        c.add(t0, 2_000, 1_950); // delayed by 50
        assert_eq!(c.offset_ns(), Some(100));
        c.add(t0 + Duration::from_secs(11), 3_000, 2_970);
        assert_eq!(c.offset_ns(), Some(30));
    }
}
