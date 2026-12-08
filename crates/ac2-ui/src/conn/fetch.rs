//! Stored traces' curves, fetched a few at a time per link session.
//!
//! A session opened on a rig with hundreds of stored traces wants every one of them at
//! once. The daemon answers control requests in series and a trace's reply can run to
//! megabytes, so asking for all at once only queues replies at the daemon: the later ones
//! outlast the client's deadline, are asked again (and read again), and the reply queue
//! overflows and drops them. A small window keeps every request answered in time.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::time::Duration;

use ac2_proto::units::TraceId;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;

/// Fetches in flight at once. More would not arrive sooner from a daemon that answers one
/// request at a time: each one beyond the window only waits in its reply queue.
pub(crate) const FETCH_WINDOW: usize = 4;

/// The pause before a fetch that got no answer is tried again: long enough that a daemon
/// busy or restarting is not asked in a tight loop, short enough that the curve still
/// shows up while the operator looks.
pub(crate) const RETRY_PAUSE: Duration = Duration::from_secs(3);

/// What the session tells its fetch worker.
#[derive(Debug)]
pub(crate) enum Want<J> {
    /// Fetch the trace with `J` (replacing a want for it not yet started).
    Fetch(TraceId, J),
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
            waiting: VecDeque::new(),
            in_flight: HashMap::new(),
        }
    }

    fn want(&mut self, id: TraceId, job: J, now: Instant) {
        self.generation += 1;
        self.newest.insert(id, self.generation);
        self.waiting.retain(|w| w.0 != id);
        self.waiting.push_back((id, self.generation, job, now));
    }

    fn gone(&mut self, id: TraceId) {
        self.newest.remove(&id);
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

    fn done(&mut self, id: TraceId, generation: u64, job: J, outcome: Outcome, retry_at: Instant) {
        // A newer want already waits (and will be fetched), or the trace is gone.
        if outcome == Outcome::Failed && self.newest.get(&id) == Some(&generation) {
            self.waiting.push_back((id, generation, job, retry_at));
        }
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
                Some(Want::Fetch(id, job)) => q.want(id, job, Instant::now()),
                Some(Want::Gone(id)) => q.gone(id),
                None => break,
            },
            Some(done) = running.join_next_with_id(), if !running.is_empty() => match done {
                Ok((task, (id, generation, job, outcome))) => {
                    q.in_flight.remove(&task);
                    q.done(id, generation, job, outcome, Instant::now() + retry_pause);
                }
                // A fetch that panicked is not tried again: it would panic again.
                Err(e) => {
                    q.in_flight.remove(&e.id());
                }
            },
            () = tokio::time::sleep_until(next.unwrap_or(now)), if next.is_some() => {}
        }
    }
    running.shutdown().await;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
