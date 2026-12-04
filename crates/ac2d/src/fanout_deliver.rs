//! Handing a batch to the jobs: each with room for it gets it, one without loses it and
//! it is counted ([`FanoutLoad`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{Batch, JobFeed, Queue};
use crate::jobs::JobMsg;
use crate::load::FanoutLoad;

/// Hands `batch` (`frames` long) to every job with room for it; drops the jobs gone. The
/// blocks a job had no room for go to `load`, and the fullest queue when `fill` (queues
/// that can lose audio).
pub(super) fn deliver(
    jobs: &mut BTreeMap<u64, JobFeed>,
    batch: &Batch,
    frames: u64,
    queue_limit: u64,
    load: &FanoutLoad,
    fill: bool,
) {
    let mut fullest = 0.0f64;
    jobs.retain(|id, feed| {
        let q = feed.queue.frames.load(Ordering::Acquire);
        let limit = consumer_limit(&feed.queue, queue_limit);
        if q > 0 && q + frames > limit {
            // The job is behind; it sees the gap and restarts.
            fullest = 1.0;
            load.lost_blocks
                .fetch_add(batch.len() as u64, Ordering::Relaxed);
            return true;
        }
        fullest = fullest.max((q + frames) as f64 / limit.max(1) as f64);
        let queued = feed.queue.frames.fetch_add(frames, Ordering::SeqCst) + frames;
        if feed.tx.send(JobMsg::Blocks(Arc::clone(batch))).is_ok() {
            let wake_at = feed.queue.wake_at.load(Ordering::SeqCst);
            if wake_at != 0 && queued >= wake_at {
                feed.thread.unpark();
            }
            true
        } else {
            tracing::debug!("job {id} detached");
            false
        }
    });
    if fill && !jobs.is_empty() {
        load.queue_fill(fullest.min(1.0));
    }
}

/// Frames `queue`'s consumer may have queued.
pub(super) fn consumer_limit(queue: &Queue, default: u64) -> u64 {
    match queue.limit.load(Ordering::Relaxed) {
        0 => default,
        l => l,
    }
}
