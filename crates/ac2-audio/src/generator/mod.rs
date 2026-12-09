//! Lock-free control of what the output callback emits.
//!
//! [`generator`] creates a pair: a [`GeneratorHandle`] kept by the control side, and a
//! [`GeneratorPort`] that goes into the [`DuplexRequest`](crate::DuplexRequest) as
//! [`OutputSource::Generator`](crate::OutputSource::Generator). The generator is a mixer of
//! [`Slot`]s, one per output channel, all preallocated: an output has at most one owner, so
//! there are never more generators than outputs, and nothing is allocated once the stream
//! runs. Each slot has its own source, routes with trims, run state, gain and fade.
//!
//! Signal sources are handed to the callback through a wait-free ring per slot; replaced
//! sources come back through a second ring so that they are dropped (deallocated) on the
//! control thread, never on the audio thread. Run state and gain are atomics. The callback
//! fades in, fades out and swaps sources itself, so no control action can produce a hard
//! cut.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::level::{Gain, MaxLevel};
use crate::output::{OutputShared, OutputState};

mod route;
mod sources;
#[cfg(test)]
mod tests;

pub use route::{MAX_ROUTED_CHANNELS, Route, RouteError};
pub(crate) use route::{Routing, clamp_trim};
pub use sources::{Sine, WhiteNoise};

/// A mono signal rendered on the audio thread.
///
/// Full scale is ±1.0. The output path applies fades, gain and the global
/// [`MaxLevel`](crate::MaxLevel) after this, and routes the result to the slot's output
/// channels.
pub trait SignalSource: Send {
    /// Writes the next `out.len()` samples.
    ///
    /// Runs on the audio callback: it must not allocate, lock, block or make syscalls, and
    /// its cost must be bounded by `out.len()`.
    fn fill(&mut self, out: &mut [f32]);
}

/// One generator of the mixer. A generator has as many slots as its stream has output
/// channels; slot `n` exists for every `n` below that count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot(u16);

impl Slot {
    /// The first slot: present whenever the stream has an output.
    pub const FIRST: Self = Self(0);

    /// Slot number `index`.
    pub fn new(index: u16) -> Self {
        Self(index)
    }

    /// Zero-based slot number.
    pub fn index(self) -> u16 {
        self.0
    }
}

/// [`GeneratorHandle::set_source`] could not queue the source; it is handed back.
pub enum SourceError {
    /// Two replacements are already waiting for the callback.
    QueueFull(Box<dyn SignalSource>),
    /// The generator has no such slot.
    NoSlot(Slot, Box<dyn SignalSource>),
}

impl SourceError {
    /// The source that was not queued.
    pub fn into_source(self) -> Box<dyn SignalSource> {
        match self {
            Self::QueueFull(s) | Self::NoSlot(_, s) => s,
        }
    }
}

impl fmt::Debug for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull(_) => f.write_str("QueueFull(..)"),
            Self::NoSlot(s, _) => write!(f, "NoSlot({s:?}, ..)"),
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull(_) => {
                f.write_str("generator source queue is full; the callback has not caught up")
            }
            Self::NoSlot(s, _) => write!(f, "generator slot {} does not exist", s.index()),
        }
    }
}

impl std::error::Error for SourceError {}

/// Pending replacements the control side may queue before the callback takes them.
const SOURCE_QUEUE: usize = 2;
/// Replaced sources waiting to be dropped on the control side. Larger than the inbound
/// queue so the callback always has room to hand back what it replaces.
const RETIRED_QUEUE: usize = 8;
/// Pending routing changes the control side may queue before the callback takes them.
pub(crate) const ROUTE_QUEUE: usize = 4;

/// Creates a generator for a stream of `output_channels` outputs: one slot per output, none
/// routed, none running. Route a slot ([`GeneratorHandle::set_routes`]) and give it a source
/// before or after the stream opens; the request's output channel count must be the same.
pub fn generator(output_channels: u16) -> Result<(GeneratorHandle, GeneratorPort), RouteError> {
    if output_channels > MAX_ROUTED_CHANNELS {
        return Err(RouteError::TooManyOutputs(output_channels));
    }
    let shared = Arc::new(OutputShared::new(output_channels));
    let mut controls = Vec::with_capacity(usize::from(output_channels));
    let mut ports = Vec::with_capacity(usize::from(output_channels));
    for _ in 0..output_channels {
        let (sp, sc) = rtrb::RingBuffer::new(SOURCE_QUEUE);
        let (rp, rc) = rtrb::RingBuffer::new(RETIRED_QUEUE);
        let (tp, tc) = rtrb::RingBuffer::new(ROUTE_QUEUE);
        controls.push(SlotControl {
            sources: sp,
            retired: rc,
            route_changes: tp,
            routes: Vec::new(),
        });
        ports.push(SlotPort {
            sources: sc,
            retired: rp,
            route_changes: tc,
        });
    }
    Ok((
        GeneratorHandle {
            slots: controls.into_boxed_slice(),
            owners: vec![None; usize::from(output_channels)].into_boxed_slice(),
            shared: Arc::clone(&shared),
        },
        GeneratorPort {
            slots: ports,
            shared,
        },
    ))
}

/// Control side of one slot.
struct SlotControl {
    sources: rtrb::Producer<Box<dyn SignalSource>>,
    retired: rtrb::Consumer<Box<dyn SignalSource>>,
    route_changes: rtrb::Producer<Routing>,
    routes: Vec<Route>,
}

/// Control side of a generator.
pub struct GeneratorHandle {
    slots: Box<[SlotControl]>,
    /// Which slot carries each output, as of the routes last set.
    owners: Box<[Option<Slot>]>,
    shared: Arc<OutputShared>,
}

impl fmt::Debug for GeneratorHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratorHandle")
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl GeneratorHandle {
    /// Output channels of the generator, and so its number of slots.
    pub fn output_channels(&self) -> u16 {
        self.owners.len() as u16
    }

    /// Queues `source` to replace `slot`'s current one. If the slot is audible, the callback
    /// fades it out, swaps, and fades it back in.
    pub fn set_source(
        &mut self,
        slot: Slot,
        source: Box<dyn SignalSource>,
    ) -> Result<(), SourceError> {
        self.collect_retired();
        let Some(c) = self.slots.get_mut(usize::from(slot.0)) else {
            return Err(SourceError::NoSlot(slot, source));
        };
        c.sources
            .push(source)
            .map_err(|rtrb::PushError::Full(s)| SourceError::QueueFull(s))
    }

    /// Routes `slot` to `routes` from now on. If the slot is audible, the callback fades it
    /// out, switches the routing, and fades it back in, so no channel starts or stops with a
    /// hard cut. An output another slot carries is refused: outputs are owned, never summed.
    /// The callback also takes an output only once its previous owner has let it go, so a
    /// slot never writes an output another slot is still fading out on.
    pub fn set_routes(&mut self, slot: Slot, routes: &[Route]) -> Result<(), RouteError> {
        let i = usize::from(slot.0);
        if i >= self.slots.len() {
            return Err(RouteError::NoSlot(slot));
        }
        let routing = Routing::new(routes, self.output_channels())?;
        if let Some(r) = routes
            .iter()
            .find(|r| self.owners[usize::from(r.output)].is_some_and(|o| o != slot))
        {
            return Err(RouteError::Owned {
                output: r.output,
                owner: self.owners[usize::from(r.output)].unwrap_or(slot),
            });
        }
        let c = &mut self.slots[i];
        c.route_changes
            .push(routing)
            .map_err(|_| RouteError::QueueFull)?;
        for o in self.owners.iter_mut().filter(|o| **o == Some(slot)) {
            *o = None;
        }
        for r in routes {
            self.owners[usize::from(r.output)] = Some(slot);
        }
        c.routes = routes.to_vec();
        Ok(())
    }

    /// The routes last set on `slot`; empty for a slot the generator does not have.
    pub fn routes(&self, slot: Slot) -> &[Route] {
        self.slots
            .get(usize::from(slot.0))
            .map_or(&[], |c| &c.routes)
    }

    /// The slot carrying `output`, as of the routes last set.
    pub fn owner(&self, output: u16) -> Option<Slot> {
        self.owners.get(usize::from(output)).copied().flatten()
    }

    /// Requests output from `slot`: fades in over [`FADE_SECONDS`](crate::FADE_SECONDS) once
    /// it has a source. Has no effect after the stream was stopped, nor on a slot the
    /// generator does not have (which therefore never sounds).
    pub fn start(&self, slot: Slot) {
        if let Some(s) = self.shared.slot(slot) {
            s.run.store(true, Ordering::Release);
        }
    }

    /// Fades `slot` out over [`FADE_SECONDS`](crate::FADE_SECONDS), then emits silence.
    pub fn stop(&self, slot: Slot) {
        if let Some(s) = self.shared.slot(slot) {
            s.run.store(false, Ordering::Release);
        }
    }

    /// Fades every slot out.
    pub fn stop_all(&self) {
        for s in self.shared.slots() {
            s.run.store(false, Ordering::Release);
        }
    }

    /// Sets `slot`'s gain; the callback ramps to it rather than stepping.
    pub fn set_gain(&self, slot: Slot, gain: Gain) {
        if let Some(s) = self.shared.slot(slot) {
            s.gain_bits.store(gain.to_bits(), Ordering::Release);
        }
    }

    /// Sets the sample-peak limit from the next block on, for every slot. The callback
    /// enforces the lower of this and the limit the stream was opened with
    /// ([`crate::DuplexRequest::max_level`]): a running stream's limit can be tightened at
    /// once, and never raised above the one it was opened with.
    pub fn set_max_level(&self, max: MaxLevel) {
        self.shared
            .limit_bits
            .store(max.linear().to_bits(), Ordering::Release);
    }

    /// What the callback reported for `slot` in its most recent block. A slot that reads
    /// [`OutputState::Silent`] after a stop has ended its fade-out. A slot the generator does
    /// not have is silent.
    pub fn state(&self, slot: Slot) -> OutputState {
        self.shared
            .slot(slot)
            .map_or(OutputState::Silent, |s| s.state())
    }

    /// Drops sources the callback has replaced, in every slot; returns how many. Called by
    /// [`set_source`](Self::set_source) too.
    pub fn collect_retired(&mut self) -> usize {
        let mut n = 0;
        for c in self.slots.iter_mut() {
            while c.retired.pop().is_ok() {
                n += 1;
            }
        }
        n
    }
}

/// Audio side of one slot.
pub(crate) struct SlotPort {
    pub(crate) sources: rtrb::Consumer<Box<dyn SignalSource>>,
    pub(crate) retired: rtrb::Producer<Box<dyn SignalSource>>,
    pub(crate) route_changes: rtrb::Consumer<Routing>,
}

/// Audio side of a generator; moved into the backend through the request.
pub struct GeneratorPort {
    pub(crate) slots: Vec<SlotPort>,
    pub(crate) shared: Arc<OutputShared>,
}

impl fmt::Debug for GeneratorPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratorPort")
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl GeneratorPort {
    /// Output channels the generator was made for; the stream must open as many.
    pub fn output_channels(&self) -> u16 {
        self.slots.len() as u16
    }
}
