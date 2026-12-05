//! The stream's programme meters (true peak, PPM, VU, the holds and overs, the pairs and the
//! loudness sources: [`Programme`]) on threads of their own, off the fan-out.
//!
//! Their detectors cost several times what the rest of the fan-out's pass does, and every
//! input stays metered all the time, so on many inputs at a high rate one thread cannot
//! carry them. Each meter worker takes the shared batch as a job does (an [`Arc`], no copy)
//! and meters one group of the inputs ([`groups`]). The fan-out keeps the meters read from
//! the block statistics (peak, RMS, clip) and the frame itself: when a frame is due it cuts
//! it there, after the batch it just handed on, and asks every worker for its readings up to
//! that same batch; the frame goes out when every worker has answered, so all its columns
//! cover the same audio.
//!
//! A worker that falls behind by more than [`JOB_QUEUE_S`](crate::fanout::JOB_QUEUE_S) of
//! audio loses batches as a job does, counted in the same `lost_blocks`; it still answers
//! every cut, with what it metered, and its detectors see the gap as a jump in the sample
//! index. Its passes and its queue are
//! the jobs' in the load reading ([`crate::load`]).

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use ac2_audio::timer::Waker;
use ac2_proto::frame::LevelsMark;

use crate::fanout::{Batch, Block, Fanout, Queue};
use crate::jobs::Emitter;
use crate::jobs::meters::{Head, StreamLevels};
use crate::jobs::programme::{LevelsPolicy, Programme, Readings, SharedPolicy};
use crate::load::FanoutLoad;

/// Inputs one meter worker is given before another is added.
const WORKER_INPUTS: usize = 16;

/// Frames cut and not yet answered by every worker: a worker is at most
/// [`JOB_QUEUE_S`](crate::fanout::JOB_QUEUE_S) of audio behind before it loses batches,
/// which is 30 frames at the meter rate. While this many wait, no frame is cut; the meters
/// keep accumulating into the next one.
const MAX_PENDING: usize = 32;

/// How many meter workers a stream capturing `inputs` gets on a host with `cores`: one per
/// [`WORKER_INPUTS`] inputs, at least two, and one core left for the audio callback and
/// the fan-out. [`groups`] may use fewer when the inputs are few.
pub(crate) fn worker_count(inputs: usize, cores: usize) -> usize {
    inputs
        .div_ceil(WORKER_INPUTS)
        .max(2)
        .min(cores.saturating_sub(1).max(2))
}

/// The positions in the stream's input list each of `workers` meters: contiguous groups of
/// one even size, the last one shorter. An even size keeps the two sides of a pair declared
/// on neighbouring inputs (1/2, 3/4, …) on one worker; a pair across two groups is metered
/// by the worker of its left side, which reads the right side from the same shared batch.
/// A stream of remote inputs only still has one (empty) group: its frames carry the
/// ballistic and the remote rows.
pub(crate) fn groups(inputs: usize, workers: usize) -> Vec<Range<usize>> {
    if inputs == 0 {
        return std::iter::once(0..0).collect();
    }
    let size = inputs.div_ceil(workers.max(1)).next_multiple_of(2).max(2);
    (0..inputs)
        .step_by(size)
        .map(|a| a..(a + size).min(inputs))
        .collect()
}

/// A frame cut: the worker's readings up to here are frame `seq`'s.
#[derive(Clone)]
pub(crate) struct Cut {
    seq: u64,
    /// The goniometer frame is read too.
    gonio: bool,
    /// The settings, declaration and resets every worker applies to this frame alike.
    policy: Arc<LevelsPolicy>,
}

/// One hand-off to a worker: the batch, unless the worker had no room for it, and the cut
/// that follows it, if a frame is due.
pub(crate) struct MeterMsg {
    batch: Option<Batch>,
    cut: Option<Cut>,
}

/// A worker's readings of one frame.
pub(crate) struct Part {
    seq: u64,
    worker: usize,
    readings: Readings,
}

/// What the fan-out feeds one meter worker through.
pub(crate) struct Feed {
    tx: Sender<MeterMsg>,
    pub(crate) queue: Arc<Queue>,
}

/// The meter workers of a stream, and the policy their parts read.
pub(crate) struct Workers {
    feeds: Vec<Feed>,
    policy: SharedPolicy,
}

/// Starts a worker for each part; the workers end when their feeds are dropped. Each
/// worker's queue is watched by `load` as a job's is. On the control thread.
pub(crate) fn spawn(
    parts: Vec<Programme>,
    policy: SharedPolicy,
    fanout: &Fanout,
) -> std::io::Result<Workers> {
    let rate = fanout.sample_rate;
    start(
        parts,
        policy,
        &fanout.answers,
        &fanout.waker,
        rate,
        &fanout.load,
    )
}

/// [`spawn`], the workers answering on `answers` and waking `waker`.
fn start(
    parts: Vec<Programme>,
    policy: SharedPolicy,
    answers: &Sender<Part>,
    waker: &Waker,
    sample_rate: u32,
    load: &FanoutLoad,
) -> std::io::Result<Workers> {
    let mut feeds = Vec::with_capacity(parts.len());
    for (worker, programme) in parts.into_iter().enumerate() {
        let queue = Arc::new(Queue::default());
        queue
            .rate_hz
            .store(u64::from(sample_rate), Ordering::Relaxed);
        load.watch(&queue);
        let (tx, rx) = std::sync::mpsc::channel();
        let q = Arc::clone(&queue);
        let answers = answers.clone();
        let waker = waker.clone();
        std::thread::Builder::new()
            .name(format!("ac2d-meter-{worker}"))
            .spawn(move || run(programme, &rx, &q, worker, &answers, &waker))?;
        feeds.push(Feed { tx, queue });
    }
    Ok(Workers { feeds, policy })
}

/// A meter worker: meters every batch, answers every cut, until its feed is dropped.
fn run(
    mut p: Programme,
    rx: &Receiver<MeterMsg>,
    queue: &Queue,
    worker: usize,
    answers: &Sender<Part>,
    waker: &Waker,
) {
    let _end_on_exit = queue.busy.ends_on_exit();
    let _gone_on_exit = GoneOnExit(queue);
    while let Ok(first) = rx.recv() {
        // The pass runs from here to the next wait; its budget is the audio it took in.
        let woke = Instant::now();
        queue.busy.begin(woke);
        let mut frames = 0u64;
        let mut next = Some(first);
        while let Some(m) = next.take() {
            if let Some(batch) = m.batch {
                let mut n = 0u64;
                for b in batch.iter() {
                    p.push(b);
                    n += u64::from(b.frames);
                }
                queue.frames.fetch_sub(n, Ordering::AcqRel);
                frames += n;
            }
            if let Some(c) = m.cut {
                let readings = p.take_with(&c.policy, c.gonio);
                if answers
                    .send(Part {
                        seq: c.seq,
                        worker,
                        readings,
                    })
                    .is_err()
                {
                    return;
                }
                waker.wake();
            }
            next = rx.try_recv().ok();
        }
        let rate = queue.rate_hz.load(Ordering::Relaxed);
        let budget =
            (frames > 0 && rate > 0).then(|| Duration::from_secs_f64(frames as f64 / rate as f64));
        queue.busy.end(woke, Instant::now(), budget);
    }
}

/// Marks its worker's queue gone when dropped: on the way out of [`run`], a panic
/// unwinding included.
struct GoneOnExit<'a>(&'a Queue);

impl Drop for GoneOnExit<'_> {
    fn drop(&mut self) {
        self.0.gone.store(true, Ordering::Release);
    }
}

/// Hands `batch` (`frames` long) and `cut` to every worker: the batch to each with room for
/// it, the cut to all. The blocks a worker had no room for go to `load`, and the fullest
/// queue when `fill` (queues that can lose audio). Returns the first worker found gone
/// (its thread ended), if any.
pub(crate) fn deliver(
    feeds: &[Feed],
    batch: Option<&Batch>,
    frames: u64,
    cut: Option<&Cut>,
    limit: u64,
    load: &FanoutLoad,
    fill: bool,
) -> Option<usize> {
    let mut fullest = 0.0f64;
    let mut gone = None;
    for (w, f) in feeds.iter().enumerate() {
        let batch = batch.filter(|b| !b.is_empty()).and_then(|b| {
            let q = f.queue.frames.load(Ordering::Acquire);
            if q > 0 && q + frames > limit {
                // Behind: its detectors see the gap and carry on after it.
                fullest = 1.0;
                load.lost_blocks
                    .fetch_add(b.len() as u64, Ordering::Relaxed);
                return None;
            }
            fullest = fullest.max((q + frames) as f64 / limit.max(1) as f64);
            f.queue.frames.fetch_add(frames, Ordering::SeqCst);
            Some(Arc::clone(b))
        });
        if batch.is_none() && cut.is_none() {
            continue;
        }
        let sent = f.tx.send(MeterMsg {
            batch,
            cut: cut.cloned(),
        });
        if sent.is_err() {
            gone = gone.or(Some(w));
        }
    }
    if fill && batch.is_some_and(|b| !b.is_empty()) && !feeds.is_empty() {
        load.queue_fill(fullest.min(1.0));
    }
    gone
}

/// A frame cut and waiting for the workers' readings.
struct Pending<H> {
    seq: u64,
    head: H,
    parts: Vec<Option<Readings>>,
}

impl<H> Pending<H> {
    fn complete(&self) -> bool {
        self.parts.iter().all(Option::is_some)
    }
}

/// The frames cut and the workers' answers, put together in cut order.
struct Assembly<H> {
    pending: VecDeque<Pending<H>>,
    next_seq: u64,
    workers: usize,
}

impl<H> Assembly<H> {
    fn new(workers: usize) -> Self {
        Self {
            pending: VecDeque::with_capacity(MAX_PENDING),
            next_seq: 0,
            workers,
        }
    }

    fn room(&self) -> bool {
        self.pending.len() < MAX_PENDING
    }

    /// Frame `head` waits for every worker's readings; its sequence number.
    fn cut(&mut self, head: H) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.pending.push_back(Pending {
            seq,
            head,
            parts: (0..self.workers).map(|_| None).collect(),
        });
        seq
    }

    /// Takes worker `p.worker`'s readings of frame `p.seq`.
    fn answer(&mut self, p: Part) {
        let Some(first) = self.pending.front().map(|f| f.seq) else {
            return;
        };
        let Some(f) = p
            .seq
            .checked_sub(first)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.pending.get_mut(i))
        else {
            return;
        };
        if let Some(slot) = f.parts.get_mut(p.worker) {
            *slot = Some(p.readings);
        }
    }

    /// The oldest frame, once every worker has answered it: frames go out in cut order.
    fn ready(&mut self) -> Option<(H, Readings)> {
        if !self.pending.front()?.complete() {
            return None;
        }
        let f = self.pending.pop_front()?;
        let r = Readings::merge(f.parts.into_iter().flatten())?;
        Some((f.head, r))
    }
}

/// The stream meters as the fan-out holds them: the statistics meters and the frame on the
/// fan-out, the programme meters on the workers.
pub(crate) struct StreamMeters {
    levels: StreamLevels,
    feeds: Vec<Feed>,
    policy: SharedPolicy,
    /// The policy as the last cut gave it to the workers, and its generation.
    snapshot: Option<(u64, Arc<LevelsPolicy>)>,
    assembly: Assembly<Head>,
    /// The worker whose thread ended first (a panic, where panics unwind): no frame can
    /// carry every input again, so none is cut until the stream is opened again.
    ended: Option<usize>,
}

impl StreamMeters {
    pub(crate) fn new(levels: StreamLevels, workers: Workers) -> Self {
        let Workers { feeds, policy } = workers;
        let n = feeds.len();
        Self {
            levels,
            feeds,
            policy,
            snapshot: None,
            assembly: Assembly::new(n),
            ended: None,
        }
    }

    /// The workers' queues, for a stream popped only as fast as every consumer has room.
    pub(crate) fn queues(&self) -> impl Iterator<Item = &Queue> {
        self.feeds.iter().map(|f| &*f.queue)
    }

    pub(crate) fn push(&mut self, b: &Block) {
        if self.ended.is_none() {
            self.levels.push(b);
        }
    }

    /// After the fan-out handed `batch` (`frames` long) to its jobs: hands it to the
    /// workers, with a cut if a frame is due. `mark`: the newest stamped block on system
    /// time, for the frame other rigs read.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hand_off(
        &mut self,
        e: &Emitter,
        batch: Option<&Batch>,
        frames: u64,
        mark: Option<LevelsMark>,
        load: &FanoutLoad,
        limit: u64,
        fill: bool,
    ) {
        if self.ended.is_some() {
            return;
        }
        // Read before anything is sent: a worker gone is found even when it is owed
        // nothing, its queue full and every frame it owes still pending.
        if let Some(w) = self
            .feeds
            .iter()
            .position(|f| f.queue.gone.load(Ordering::Acquire))
        {
            self.end(w);
            return;
        }
        let cut = if self.assembly.room() {
            self.levels.cut(e, mark).map(|head| {
                let gonio = head.gonio();
                Cut {
                    seq: self.assembly.cut(head),
                    gonio,
                    policy: self.snapshot(),
                }
            })
        } else {
            None
        };
        if let Some(w) = deliver(&self.feeds, batch, frames, cut.as_ref(), limit, load, fill) {
            self.end(w);
        }
    }

    /// Worker `w` is gone. A frame without its inputs would read as those inputs silent,
    /// so the meters stop instead: no `stream/levels`, `source/levels` or `stream/gonio`
    /// frame follows (another rig shows these inputs absent a second after the last one),
    /// and the journal says why. The other workers end with their feeds, and no queue
    /// holds a replay back.
    fn end(&mut self, w: usize) {
        tracing::error!(
            "stream meters stopped: meter worker {w} ended; no levels frames until the \
             stream is opened again"
        );
        self.ended = Some(w);
        self.feeds.clear();
        self.assembly.pending.clear();
    }

    /// The policy as it stands, copied only when it changed since the last cut: the
    /// workers then read one and the same, and none of them takes the lock.
    fn snapshot(&mut self) -> Arc<LevelsPolicy> {
        let p = self.policy.lock().unwrap_or_else(PoisonError::into_inner);
        match &self.snapshot {
            Some((g, s)) if *g == p.generation() => Arc::clone(s),
            _ => {
                let s = Arc::new(p.clone());
                self.snapshot = Some((p.generation(), Arc::clone(&s)));
                s
            }
        }
    }

    /// A worker's readings of a frame: publishes every frame whose readings are all in.
    pub(crate) fn answer(&mut self, e: &Emitter, p: Part) {
        self.assembly.answer(p);
        while let Some((head, r)) = self.assembly.ready() {
            self.levels.emit(e, head, r);
        }
    }
}

#[cfg(test)]
#[path = "stream_meters_tests.rs"]
mod tests;
