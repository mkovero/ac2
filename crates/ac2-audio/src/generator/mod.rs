//! Lock-free control of what the output callback emits.
//!
//! [`generator`] creates a pair: a [`GeneratorHandle`] kept by the control side, and a
//! [`GeneratorPort`] that goes into the [`DuplexRequest`](crate::DuplexRequest) as
//! [`OutputSource::Generator`](crate::OutputSource::Generator). Signal sources are handed to
//! the callback through a wait-free ring; replaced sources come back through a second ring
//! so that they are dropped (deallocated) on the control thread, never on the audio thread.
//! Run state and gain are atomics. The callback fades in, fades out and swaps sources itself,
//! so no control action can produce a hard cut.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::level::{Gain, MaxLevel};
use crate::output::{OutputShared, OutputState};

mod route;
mod sources;
#[cfg(test)]
mod tests;

pub(crate) use route::RouteSet;
pub use route::{MAX_ROUTED_CHANNELS, RouteError};
pub use sources::{Sine, WhiteNoise};

/// A mono signal rendered on the audio thread.
///
/// Full scale is ±1.0. The output path applies fades, gain and the global
/// [`MaxLevel`](crate::MaxLevel) after this, and routes the result to the generator's
/// output channels.
pub trait SignalSource: Send {
    /// Writes the next `out.len()` samples.
    ///
    /// Runs on the audio callback: it must not allocate, lock, block or make syscalls, and
    /// its cost must be bounded by `out.len()`.
    fn fill(&mut self, out: &mut [f32]);
}

/// [`GeneratorHandle::set_source`] could not queue the source: two replacements are already
/// waiting for the callback. The source is handed back.
pub struct SourceQueueFull(pub Box<dyn SignalSource>);

impl fmt::Debug for SourceQueueFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SourceQueueFull(..)")
    }
}

impl fmt::Display for SourceQueueFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("generator source queue is full; the callback has not caught up")
    }
}

impl std::error::Error for SourceQueueFull {}

/// Pending replacements the control side may queue before the callback takes them.
const SOURCE_QUEUE: usize = 2;
/// Replaced sources waiting to be dropped on the control side. Larger than the inbound
/// queue so the callback always has room to hand back what it replaces.
const RETIRED_QUEUE: usize = 8;
/// Pending routing changes the control side may queue before the callback takes them.
const ROUTE_QUEUE: usize = 4;

/// Creates a generator routed to `routes` (zero-based output channels). Every routed channel
/// carries the same signal: stimulus and reference leave through the same converter. The
/// routing can change later without reopening the stream
/// ([`GeneratorHandle::set_routes`]).
pub fn generator(
    routes: impl Into<Vec<u16>>,
) -> Result<(GeneratorHandle, GeneratorPort), RouteError> {
    let routes = routes.into();
    let set = RouteSet::new(&routes)?;
    let (sp, sc) = rtrb::RingBuffer::new(SOURCE_QUEUE);
    let (rp, rc) = rtrb::RingBuffer::new(RETIRED_QUEUE);
    let (tp, tc) = rtrb::RingBuffer::new(ROUTE_QUEUE);
    let shared = Arc::new(OutputShared::default());
    Ok((
        GeneratorHandle {
            sources: sp,
            retired: rc,
            route_changes: tp,
            routes: routes.clone(),
            shared: Arc::clone(&shared),
        },
        GeneratorPort {
            routes,
            set,
            sources: sc,
            retired: rp,
            route_changes: tc,
            shared,
        },
    ))
}

/// Control side of a generator.
pub struct GeneratorHandle {
    sources: rtrb::Producer<Box<dyn SignalSource>>,
    retired: rtrb::Consumer<Box<dyn SignalSource>>,
    route_changes: rtrb::Producer<RouteSet>,
    routes: Vec<u16>,
    shared: Arc<OutputShared>,
}

impl fmt::Debug for GeneratorHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratorHandle")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl GeneratorHandle {
    /// Queues `source` to replace the current one. If the generator is audible, the callback
    /// fades out, swaps, and fades back in.
    pub fn set_source(&mut self, source: Box<dyn SignalSource>) -> Result<(), SourceQueueFull> {
        self.collect_retired();
        self.sources
            .push(source)
            .map_err(|rtrb::PushError::Full(s)| SourceQueueFull(s))
    }

    /// Routes the generator to `routes` (zero-based output channels) from now on. If the
    /// generator is audible, the callback fades out, switches the routing, and fades back
    /// in, so no channel starts or stops with a hard cut. Channels the stream does not
    /// have are ignored by the callback; the caller checks them against the stream.
    pub fn set_routes(&mut self, routes: &[u16]) -> Result<(), RouteError> {
        let set = RouteSet::new(routes)?;
        self.route_changes
            .push(set)
            .map_err(|_| RouteError::QueueFull)?;
        self.routes = routes.to_vec();
        Ok(())
    }

    /// The routing last set ([`generator`] or [`set_routes`](Self::set_routes)).
    pub fn routes(&self) -> &[u16] {
        &self.routes
    }

    /// Requests output: fades in over [`FADE_SECONDS`](crate::FADE_SECONDS) once a source is
    /// set. Has no effect after the stream was stopped.
    pub fn start(&self) {
        self.shared.run.store(true, Ordering::Release);
    }

    /// Fades out over [`FADE_SECONDS`](crate::FADE_SECONDS), then emits silence.
    pub fn stop(&self) {
        self.shared.run.store(false, Ordering::Release);
    }

    /// Sets the gain; the callback ramps to it rather than stepping.
    pub fn set_gain(&self, gain: Gain) {
        self.shared
            .gain_bits
            .store(gain.to_bits(), Ordering::Release);
    }

    /// Sets the sample-peak limit from the next block on. The callback enforces the lower of
    /// this and the limit the stream was opened with ([`crate::DuplexRequest::max_level`]):
    /// a running stream's limit can be tightened at once, and never raised above the one it
    /// was opened with.
    pub fn set_max_level(&self, max: MaxLevel) {
        self.shared
            .limit_bits
            .store(max.linear().to_bits(), Ordering::Release);
    }

    /// What the callback reported for its most recent block.
    pub fn state(&self) -> OutputState {
        self.shared.state()
    }

    /// Drops sources the callback has replaced; returns how many. Called by
    /// [`set_source`](Self::set_source) too.
    pub fn collect_retired(&mut self) -> usize {
        let mut n = 0;
        while self.retired.pop().is_ok() {
            n += 1;
        }
        n
    }
}

/// Audio side of a generator; moved into the backend through the request.
pub struct GeneratorPort {
    pub(crate) routes: Vec<u16>,
    pub(crate) set: RouteSet,
    pub(crate) sources: rtrb::Consumer<Box<dyn SignalSource>>,
    pub(crate) retired: rtrb::Producer<Box<dyn SignalSource>>,
    pub(crate) route_changes: rtrb::Consumer<RouteSet>,
    pub(crate) shared: Arc<OutputShared>,
}

impl fmt::Debug for GeneratorPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratorPort")
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}

impl GeneratorPort {
    /// Output channels that carry the generator when the stream opens.
    pub fn routes(&self) -> &[u16] {
        &self.routes
    }
}
