//! Stored traces' curves, fetched a few at a time per link session.
//!
//! A session opened on a rig with hundreds of stored traces wants every one of them at
//! once. The daemon answers control requests in series and a trace's reply can run to
//! megabytes, so asking for all at once only queues replies at the daemon: the later ones
//! outlast the client's deadline, are asked again (and read again), and the reply queue
//! overflows and drops them. A small window keeps every request answered in time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use ac2_client::{Client, ClientError};
use ac2_proto::model::{Smoothing, TraceKind, TraceMeta, TraceMicCurve, TraceSource};
use ac2_proto::units::TraceId;
use ac2_proto::{Command, GridId, ReplyBody};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::TracePeaksWanted;

/// Fetches in flight at once. More would not arrive sooner from a daemon that answers one
/// request at a time: each one beyond the window only waits in its reply queue.
pub(crate) const FETCH_WINDOW: usize = 4;

/// The pause before a fetch that got no answer is first tried again: long enough that a
/// daemon busy or restarting is not asked in a tight loop, short enough that the curve
/// still shows up while the operator looks.
pub(crate) const RETRY_PAUSE: Duration = Duration::from_secs(3);

/// The longest pause between tries. A daemon too slow to answer in time is slowed further
/// by every try, so the pause doubles with each failure of the same want up to this.
pub(crate) const RETRY_PAUSE_MAX: Duration = Duration::from_secs(60);

/// What the session tells its fetch worker.
#[derive(Debug)]
pub(crate) enum Want<J> {
    /// Fetch the trace with `J` (replacing a want for it not yet started), after the wants
    /// already waiting.
    Fetch(TraceId, J),
    /// Fetch again a trace already fetched in this session, now shown another way
    /// (smoothing, mic curve, an EQ edit, its peaks marked): the operator is looking at it, so it goes ahead
    /// of the wants still waiting.
    Refetch(TraceId, J),
    /// The trace left the session: no fetch, no retry.
    Gone(TraceId),
}

/// How a fetch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The daemon answered, with the data or a refusal: asking again would get the same.
    Settled,
    /// No answer (a time-out, the transport): worth asking again after a pause.
    Failed,
}

/// Wants not started yet and the traces in flight.
struct Queue<J> {
    /// The newest want of every trace still in the session, by generation: a failure is
    /// retried only for the newest want of a trace still there.
    newest: HashMap<TraceId, u64>,
    generation: u64,
    /// Failures in a row of each trace's newest want, which set its next pause.
    failures: HashMap<TraceId, u32>,
    /// Oldest first, each with when it may start.
    waiting: VecDeque<(TraceId, u64, J, Instant)>,
    /// A trace is never fetched twice at once, so its newest data is the one that lands last.
    in_flight: HashMap<tokio::task::Id, TraceId>,
}

impl<J> Queue<J> {
    fn new() -> Self {
        Self {
            newest: HashMap::new(),
            generation: 0,
            failures: HashMap::new(),
            waiting: VecDeque::new(),
            in_flight: HashMap::new(),
        }
    }

    fn want(&mut self, id: TraceId, job: J, now: Instant, ahead: bool) {
        self.generation += 1;
        self.newest.insert(id, self.generation);
        self.failures.remove(&id);
        self.waiting.retain(|w| w.0 != id);
        let w = (id, self.generation, job, now);
        if ahead {
            self.waiting.push_front(w);
        } else {
            self.waiting.push_back(w);
        }
    }

    fn gone(&mut self, id: TraceId) {
        self.newest.remove(&id);
        self.failures.remove(&id);
        self.waiting.retain(|w| w.0 != id);
    }

    /// The oldest want that may start now and whose trace is not in flight.
    fn take_ready(&mut self, now: Instant) -> Option<(TraceId, u64, J)> {
        let at = self
            .waiting
            .iter()
            .position(|(id, _, _, at)| *at <= now && !self.in_flight.values().any(|f| f == id))?;
        self.waiting.remove(at).map(|(id, g, job, _)| (id, g, job))
    }

    fn done(
        &mut self,
        id: TraceId,
        generation: u64,
        job: J,
        outcome: Outcome,
        now: Instant,
        pause: Duration,
    ) {
        // A newer want already waits (and will be fetched), or the trace is gone.
        if self.newest.get(&id) != Some(&generation) {
            return;
        }
        if outcome == Outcome::Settled {
            self.failures.remove(&id);
            return;
        }
        let n = self.failures.entry(id).or_insert(0);
        let pause = pause
            .saturating_mul(1 << (*n).min(16))
            .min(RETRY_PAUSE_MAX.max(pause));
        *n += 1;
        self.waiting.push_back((id, generation, job, now + pause));
    }

    /// When the next paused want may start.
    fn next_start(&self, now: Instant) -> Option<Instant> {
        self.waiting
            .iter()
            .map(|w| w.3)
            .filter(|at| *at > now)
            .min()
    }
}

/// Runs `fetch` for each wanted trace, at most [`FETCH_WINDOW`] at once, until `wants`
/// closes; then stops every fetch in flight before it returns, so none delivers a closed
/// session's data into the next one.
pub(crate) async fn fetch_worker<J, F, Fut>(
    mut wants: mpsc::UnboundedReceiver<Want<J>>,
    fetch: F,
    retry_pause: Duration,
) where
    J: Clone + Send + 'static,
    F: Fn(TraceId, J) -> Fut,
    Fut: Future<Output = Outcome> + Send + 'static,
{
    let mut q: Queue<J> = Queue::new();
    let mut running: JoinSet<(TraceId, u64, J, Outcome)> = JoinSet::new();
    loop {
        let now = Instant::now();
        while running.len() < FETCH_WINDOW {
            let Some((id, generation, job)) = q.take_ready(now) else {
                break;
            };
            let f = fetch(id, job.clone());
            let task = running.spawn(async move { (id, generation, job, f.await) });
            q.in_flight.insert(task.id(), id);
        }
        let next = q.next_start(now);
        tokio::select! {
            w = wants.recv() => match w {
                Some(Want::Fetch(id, job)) => q.want(id, job, Instant::now(), false),
                Some(Want::Refetch(id, job)) => q.want(id, job, Instant::now(), true),
                Some(Want::Gone(id)) => q.gone(id),
                None => break,
            },
            Some(done) = running.join_next_with_id(), if !running.is_empty() => match done {
                Ok((task, (id, generation, job, outcome))) => {
                    q.in_flight.remove(&task);
                    q.done(id, generation, job, outcome, Instant::now(), retry_pause);
                }
                // A fetch that panicked is dropped for the rest of the session: its trace
                // stays listed without a curve until it is wanted anew (another setting, the
                // next session). Trying it again would most likely panic again, and a panic
                // in a fetch is a bug to fix, not a condition to wait out.
                Err(e) => {
                    q.in_flight.remove(&e.id());
                }
            },
            () = tokio::time::sleep_until(next.unwrap_or(now)), if next.is_some() => {}
        }
    }
    running.shutdown().await;
}

/// What a stored trace's curve is fetched with.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CurveJob {
    /// Its columns, on this grid, with its peaks under each of these coherence masks.
    Trace(GridId, Vec<Option<f32>>),
    /// A dynamics run's step table: the envelopes are asked for one step at a time, as a
    /// pane shows them.
    Dynamics,
}

/// What the link says when the fetch worker is gone.
pub(super) const STOPPED: &str = "the curve fetcher stopped, reconnecting";

/// The fetch worker stopped: a want it cannot take would be lost while it counts as
/// fetched. A new session starts a new worker and fetches everything again.
#[derive(Debug)]
pub(super) struct WorkerGone;

/// What served columns are made with: the trace's display smoothing, its mic curve, the count
/// of its crosstalk inputs' curves, and an EQ curve its set's rev. A new setting means new data.
type Shown = (
    Option<Smoothing>,
    Option<Box<TraceMicCurve>>,
    u32,
    Option<u32>,
);

/// The stored curves this session asked the worker for, each as last asked.
pub(super) struct Curves {
    worker: mpsc::UnboundedSender<Want<CurveJob>>,
    asked: HashMap<TraceId, (Shown, CurveJob)>,
    /// The peaks a pane marks, as last wanted ([`super::Request::TracePeaks`]).
    peaks: TracePeaksWanted,
}

impl Curves {
    pub(super) fn new(
        worker: mpsc::UnboundedSender<Want<CurveJob>>,
        peaks: &TracePeaksWanted,
    ) -> Self {
        Self {
            worker,
            asked: HashMap::new(),
            peaks: peaks.clone(),
        }
    }

    /// Asks for the curve of every trace listed that is new or now served another way, and
    /// forgets those no longer listed.
    pub(super) fn follow(&mut self, traces: &[TraceMeta]) -> Result<(), WorkerGone> {
        for t in traces {
            // An EQ set's filter curve is recomputed on every edit of the set.
            let eq_rev = match t.source {
                TraceSource::Eq { rev, .. } => Some(rev),
                _ => None,
            };
            let shown = (
                t.edit.smoothing,
                t.mic_curve.clone(),
                t.crosstalk_mic_rev,
                eq_rev,
            );
            let before = self.asked.get(&t.id);
            if before.is_some_and(|(s, _)| *s == shown) {
                continue;
            }
            let job = if t.kind == TraceKind::Dynamics {
                CurveJob::Dynamics
            } else {
                CurveJob::Trace(
                    t.grid_id,
                    self.peaks.get(&t.id).cloned().unwrap_or_default(),
                )
            };
            let again = before.is_some();
            self.asked.insert(t.id, (shown, job.clone()));
            self.send(if again {
                Want::Refetch(t.id, job)
            } else {
                Want::Fetch(t.id, job)
            })?;
        }
        let listed: HashSet<TraceId> = traces.iter().map(|t| t.id).collect();
        let gone: Vec<TraceId> = self
            .asked
            .keys()
            .filter(|id| !listed.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.asked.remove(&id);
            self.send(Want::Gone(id))?;
        }
        Ok(())
    }

    /// The peaks now marked: a curve last asked for without some of them is fetched again
    /// with them.
    pub(super) fn want_peaks(&mut self, peaks: &TracePeaksWanted) -> Result<(), WorkerGone> {
        self.peaks.clone_from(peaks);
        for (id, masks) in peaks {
            let Some((_, CurveJob::Trace(grid, held))) = self.asked.get_mut(id) else {
                continue;
            };
            if masks.iter().all(|m| held.contains(m)) {
                continue;
            }
            held.clone_from(masks);
            let job = CurveJob::Trace(*grid, masks.clone());
            self.send(Want::Refetch(*id, job))?;
        }
        Ok(())
    }

    fn send(&self, want: Want<CurveJob>) -> Result<(), WorkerGone> {
        self.worker.send(want).map_err(|_| WorkerGone)
    }
}

/// One stored trace's curve, sent to the UI when it arrives.
pub(super) async fn fetch_curve(c: Client, id: TraceId, job: CurveJob, out: super::Out) -> Outcome {
    use super::ConnEvent;
    match job {
        CurveJob::Dynamics => match c.call(Command::DynamicsTable { trace: id }).await {
            Ok(ReplyBody::DynamicsTable(t)) => {
                out.send(ConnEvent::DynamicsTable(id, t));
                Outcome::Settled
            }
            Ok(_) => Outcome::Settled,
            Err(e) => outcome(&e),
        },
        CurveJob::Trace(grid, peaks) => {
            let data = match c.call(Command::TraceGet { trace: id, peaks }).await {
                Ok(ReplyBody::TraceData(d)) => *d,
                Ok(_) => return Outcome::Settled,
                Err(e) => return outcome(&e),
            };
            match c.grid(grid).await {
                Ok(g) => {
                    out.send(ConnEvent::Trace(Arc::new(data), g));
                    Outcome::Settled
                }
                Err(e) => outcome(&e),
            }
        }
    }
}

/// Only a fetch that got no answer is worth asking again: a time-out, a daemon that fell
/// silent or restarted, a send the transport could not make yet, a data connection the
/// daemon refused for now (its key's connections are all live; one ends or goes quiet within
/// seconds, so a later try can pass, unlike a refused request). Any answer settles it, a
/// refusal too (not every daemon build serves trace data, and one that refuses leaves the
/// trace listed without a curve); so does every other failure, which a later try would
/// meet again.
fn outcome(e: &ClientError) -> Outcome {
    use ac2_zmq::Error as Zmq;
    match e {
        ClientError::Timeout { .. }
        | ClientError::Silent { .. }
        | ClientError::NoKeepalives { .. }
        | ClientError::Restarted { .. }
        | ClientError::DataRefused { .. }
        | ClientError::Zmq(Zmq::WouldBlock | Zmq::HostUnreachable | Zmq::Zmq { .. }) => {
            Outcome::Failed
        }
        _ => Outcome::Settled,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
