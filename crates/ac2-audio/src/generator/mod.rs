//! Lock-free control of what the output callback emits.
//!
//! [`generator`] creates a pair: a [`GeneratorHandle`] kept by the control side, and a
//! [`GeneratorPort`] that goes into the [`DuplexRequest`](crate::DuplexRequest) as
//! [`OutputSource::Generator`](crate::OutputSource::Generator). The generator is a mixer of
//! [`Slot`]s, one per output channel, all preallocated: an output has at most one owner, so
//! there are never more generators than outputs, and nothing is allocated once the stream
//! runs. Each slot has its own source, routes with trims, gate, gain and fade.
//!
//! Signal sources are handed to the callback through a wait-free ring per slot; replaced
//! and stopped sources come back through a second ring so that they are dropped
//! (deallocated) on the control thread, never on the audio thread. A slot sounds only once
//! the callback took a fire for its installed source ([`GeneratorHandle::fire`]) and while
//! the slot's gate deadline is ahead; gain, gate and stop epochs are atomics. The callback
//! fades in, fades out and swaps sources itself, so no control action can produce a hard
//! cut.
//!
//! **Stale starts.** A fire names the source generation it was meant for and the stop
//! epochs (the slot's and the generator's) it was issued under. A stop moves an epoch, so a
//! fire a stop overtook never starts later, whatever order the callback sees them in; a
//! fire whose source was replaced, whose gate has passed, or whose source never arrives is
//! dropped and reported ([`GeneratorHandle::take_dropped`]).
//!
//! **Gate.** Each slot has a deadline the control side moves forward while its client is
//! alive. The callback reads the clock once per block, and clock and deadline again for a
//! fire it is about to take, so a fire is judged by its own gate. A sounding slot whose
//! deadline passed fades out, moves its stop epoch (so its source is retired and never
//! resumes) and latches the trip for the control side ([`GeneratorHandle::take_tripped`]):
//! a stuck control thread cannot keep a slot sounding.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::level::{Gain, MaxLevel};
use crate::output::{OutputShared, OutputState};

mod level;
mod route;
mod sources;
#[cfg(test)]
mod tests;

pub use level::{LevelRefused, LevelSink, SourceLevel};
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

    /// Whether this is a swept signal. A sweep fills only the band it crosses within a
    /// correlation window, so its output cannot time the loopback; the generator history marks
    /// its samples ([`HistoryReader::any_swept`](crate::HistoryReader::any_swept)). Read on the
    /// audio callback, under the same rules as `fill`.
    fn sweeps(&self) -> bool;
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

/// Which of a slot's sources a fire is for: every [`GeneratorHandle::set_source`] makes a
/// new one, larger than any before it on that slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Generation(u64);

impl Generation {
    /// The raw counter, starting at 1 for a slot's first source.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// [`GeneratorHandle::set_source`] could not queue the source; it is handed back.
pub enum SourceError {
    /// Two replacements are already waiting for the callback.
    QueueFull(Box<dyn SignalSource>),
    /// The generator has no such slot.
    NoSlot(Slot, Box<dyn SignalSource>),
    /// The source's declared level is above the handle's ceiling or would clip.
    Level(LevelRefused, Box<dyn SignalSource>),
}

impl SourceError {
    /// The source that was not queued.
    pub fn into_source(self) -> Box<dyn SignalSource> {
        match self {
            Self::QueueFull(s) | Self::NoSlot(_, s) | Self::Level(_, s) => s,
        }
    }
}

impl fmt::Debug for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull(_) => f.write_str("QueueFull(..)"),
            Self::NoSlot(s, _) => write!(f, "NoSlot({s:?}, ..)"),
            Self::Level(e, _) => write!(f, "Level({e:?}, ..)"),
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
            Self::Level(e, _) => write!(f, "generator source refused: {e}"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Why [`GeneratorHandle::fire`] or [`GeneratorHandle::set_level`] did nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlotError {
    /// The generator has no such slot.
    NoSlot(Slot),
    /// The slot has never been given a source with that generation.
    UnknownGeneration(Generation),
    /// Fires are already waiting for the callback.
    QueueFull,
    /// The level was refused.
    Level(LevelRefused),
}

impl fmt::Display for SlotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSlot(s) => write!(f, "generator slot {} does not exist", s.index()),
            Self::UnknownGeneration(g) => {
                write!(f, "the slot never had a source of generation {}", g.0)
            }
            Self::QueueFull => {
                f.write_str("generator fire queue is full; the callback has not caught up")
            }
            Self::Level(e) => write!(f, "generator level refused: {e}"),
        }
    }
}

impl std::error::Error for SlotError {}

/// A source on its way to the callback, with the generation it is and the stop epochs it
/// was queued under: a stop issued after it was queued does not retire it.
pub(crate) struct QueuedSource {
    pub(crate) source: Box<dyn SignalSource>,
    pub(crate) generation: u64,
    pub(crate) epoch: u64,
    pub(crate) global: u64,
}

/// A fire on its way to the callback: the generation it starts and the stop epochs it was
/// issued under.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fire {
    pub(crate) generation: u64,
    pub(crate) epoch: u64,
    pub(crate) global: u64,
}

/// Pending replacements the control side may queue before the callback takes them.
const SOURCE_QUEUE: usize = 2;
/// Replaced and stopped sources waiting to be dropped on the control side. Larger than the
/// inbound queue so the callback nearly always has room to hand back what it replaces; when
/// it has none it keeps the source and retries next block.
const RETIRED_QUEUE: usize = 8;
/// Pending routing changes the control side may queue before the callback takes them.
pub(crate) const ROUTE_QUEUE: usize = 4;
/// Pending fires the control side may queue before the callback takes them.
pub(crate) const FIRE_QUEUE: usize = 4;

/// Creates a generator for a stream of `output_channels` outputs: one slot per output, none
/// routed, none sounding. Route a slot ([`GeneratorHandle::set_routes`]), give it a source
/// ([`GeneratorHandle::set_source`]) and fire it ([`GeneratorHandle::fire`]) before or after
/// the stream opens; the request's output channel count must be the same.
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
        let (fp, fc) = rtrb::RingBuffer::new(FIRE_QUEUE);
        controls.push(SlotControl {
            sources: sp,
            retired: rc,
            route_changes: tp,
            fires: fp,
            routes: Vec::new(),
            generation: 0,
            level: None,
        });
        ports.push(SlotPort {
            sources: sc,
            retired: rp,
            route_changes: tc,
            fires: fc,
        });
    }
    Ok((
        GeneratorHandle {
            slots: controls.into_boxed_slice(),
            owners: vec![None; usize::from(output_channels)].into_boxed_slice(),
            ceiling_rms: 0.0,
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
    sources: rtrb::Producer<QueuedSource>,
    retired: rtrb::Consumer<Box<dyn SignalSource>>,
    route_changes: rtrb::Producer<Routing>,
    fires: rtrb::Producer<Fire>,
    routes: Vec<Route>,
    /// The generation of the last source queued; 0 before the first.
    generation: u64,
    /// What the last source queued declared, its level as last set.
    level: Option<SourceLevel>,
}

/// Control side of a generator.
pub struct GeneratorHandle {
    slots: Box<[SlotControl]>,
    /// Which slot carries each output, as of the routes last set.
    owners: Box<[Option<Slot>]>,
    /// No source is queued, and no level set, above this RMS (full scale = 1.0 peak).
    ceiling_rms: f64,
    shared: Arc<OutputShared>,
}

impl fmt::Debug for GeneratorHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratorHandle")
            .field("slots", &self.slots.len())
            .field("ceiling_rms", &self.ceiling_rms)
            .finish_non_exhaustive()
    }
}

impl GeneratorHandle {
    /// Output channels of the generator, and so its number of slots.
    pub fn output_channels(&self) -> u16 {
        self.owners.len() as u16
    }

    /// Sets the RMS ceiling (full scale = 1.0 peak; a full-scale sine is 1/√2) every later
    /// [`set_source`](Self::set_source) and [`set_level`](Self::set_level) is checked
    /// against. What already plays is not touched: lowering the ceiling under a playing
    /// source is the caller's to stop. Until set, the ceiling is zero: nothing is admitted
    /// above silence, so a handle never sounds on a ceiling nobody chose. A refused value
    /// keeps the ceiling in force.
    pub fn set_ceiling_rms(&mut self, ceiling_rms: f64) -> Result<(), LevelRefused> {
        if !(ceiling_rms.is_finite() && ceiling_rms >= 0.0) {
            return Err(LevelRefused::NotFinite);
        }
        self.ceiling_rms = ceiling_rms;
        Ok(())
    }

    /// The RMS ceiling in force.
    pub fn ceiling_rms(&self) -> f64 {
        self.ceiling_rms
    }

    /// Queues `source` to replace `slot`'s current one; returns its generation, which a
    /// [`fire`](Self::fire) names to start it. A source declaring a level above the ceiling,
    /// or peaks past full scale, is refused. A sounding slot fades out, swaps, and stays
    /// silent until the new source's fire is taken.
    pub fn set_source(
        &mut self,
        slot: Slot,
        source: Box<dyn SignalSource>,
        level: SourceLevel,
    ) -> Result<Generation, SourceError> {
        self.collect_retired();
        let ceiling = self.ceiling_rms;
        let (Some(c), Some(ss)) = (
            self.slots.get_mut(usize::from(slot.0)),
            self.shared.slot(slot),
        ) else {
            return Err(SourceError::NoSlot(slot, source));
        };
        if let Err(e) = level::admit(level.rms(), level.crest(), ceiling) {
            return Err(SourceError::Level(e, source));
        }
        let generation = c.generation + 1;
        c.sources
            .push(QueuedSource {
                source,
                generation,
                epoch: ss.epoch.load(Ordering::Acquire),
                global: self.shared.epoch.load(Ordering::Acquire),
            })
            .map_err(|rtrb::PushError::Full(q)| SourceError::QueueFull(q.source))?;
        c.generation = generation;
        c.level = Some(level);
        Ok(Generation(generation))
    }

    /// Whether a new source, its routing and its fire would all find room on `slot`. Only the
    /// callback takes from the queues, so room seen here stays until the caller uses it: a
    /// caller that must stop what plays before it replaces it asks first. A slot the
    /// generator does not have takes nothing.
    pub fn takes_replacement(&self, slot: Slot) -> bool {
        self.slots.get(usize::from(slot.0)).is_some_and(|c| {
            !(c.sources.is_full() || c.route_changes.is_full() || c.fires.is_full())
        })
    }

    /// Sets the level of `slot`'s latest source through its [`LevelSink`], after checking
    /// it against the ceiling and, with the source's declared crest, against full scale.
    pub fn set_level(&mut self, slot: Slot, rms: f64) -> Result<(), SlotError> {
        let ceiling = self.ceiling_rms;
        let c = self
            .slots
            .get_mut(usize::from(slot.0))
            .ok_or(SlotError::NoSlot(slot))?;
        let level = c
            .level
            .as_mut()
            .ok_or(SlotError::Level(LevelRefused::NoControl))?;
        let sink = Arc::clone(
            level
                .sink()
                .ok_or(SlotError::Level(LevelRefused::NoControl))?,
        );
        level::admit(rms, level.crest(), ceiling).map_err(SlotError::Level)?;
        sink.set_rms(rms);
        level.set_rms(rms);
        Ok(())
    }

    /// Starts `slot`'s source of `generation` with a fade-in, its gate open until `until`
    /// (`None`: no deadline, for callers with no client to outlive). The callback takes the
    /// fire only if that source is the slot's installed one, no stop came after this call
    /// and the deadline is ahead; else, or if the source has not arrived within 100 ms, it
    /// drops the fire and reports it ([`take_dropped`](Self::take_dropped)). A fire of the
    /// sounding source only moves its deadline. The latest source's level is checked again
    /// against the ceiling in force, which may have come down since it was queued.
    pub fn fire(
        &mut self,
        slot: Slot,
        generation: Generation,
        until: Option<Instant>,
    ) -> Result<(), SlotError> {
        let ceiling = self.ceiling_rms;
        let (Some(c), Some(ss)) = (
            self.slots.get_mut(usize::from(slot.0)),
            self.shared.slot(slot),
        ) else {
            return Err(SlotError::NoSlot(slot));
        };
        if generation.0 == 0 || generation.0 > c.generation {
            return Err(SlotError::UnknownGeneration(generation));
        }
        let latest = generation.0 == c.generation;
        if latest && let Some(level) = &c.level {
            level::admit(level.rms(), level.crest(), ceiling).map_err(SlotError::Level)?;
        }
        if c.fires.is_full() {
            return Err(SlotError::QueueFull);
        }
        // The deadline before the fire: the ring's release makes it visible to the
        // callback, which reads it again once it has seen the fire. An older generation's
        // fire never sounds past the swap to the source that replaced it (it is dropped),
        // so it must not move that source's gate.
        if latest {
            ss.deadline_ns
                .store(self.shared.deadline_ns(until), Ordering::Release);
        }
        let fire = Fire {
            generation: generation.0,
            epoch: ss.epoch.load(Ordering::Acquire),
            global: self.shared.epoch.load(Ordering::Acquire),
        };
        c.fires.push(fire).map_err(|_| SlotError::QueueFull)
    }

    /// Moves `slot`'s gate deadline to `until`. Never reopens a slot whose gate tripped or
    /// that was stopped: only a fire of a fresh source sounds again.
    pub fn refresh(&self, slot: Slot, until: Instant) {
        if let Some(ss) = self.shared.slot(slot) {
            ss.deadline_ns
                .store(self.shared.deadline_ns(Some(until)), Ordering::Release);
        }
    }

    /// Samples the callback limited or found not finite since the stream opened
    /// ([`crate::OutputStats::limited_samples`]).
    pub fn limited_samples(&self) -> u64 {
        self.shared.stats().limited_samples
    }

    /// Whether `slot`'s gate passed while it sounded since the last call: the callback
    /// faded it out and retired its source.
    pub fn take_tripped(&self, slot: Slot) -> bool {
        self.shared
            .slot(slot)
            .is_some_and(|ss| ss.tripped.swap(false, Ordering::AcqRel))
    }

    /// The generation of the latest fire on `slot` the callback dropped (stale, stopped,
    /// past its deadline, or its source never arrived) since the last call.
    pub fn take_dropped(&self, slot: Slot) -> Option<Generation> {
        let g = self.shared.slot(slot)?.dropped.swap(0, Ordering::AcqRel);
        (g != 0).then_some(Generation(g))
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

    /// Fades `slot` out over [`FADE_SECONDS`](crate::FADE_SECONDS), then hands its source
    /// back: a stopped source never sounds again, and a fire issued before this call is
    /// dropped. Sources queued after it play when fired.
    pub fn stop(&self, slot: Slot) {
        if let Some(ss) = self.shared.slot(slot) {
            ss.deadline_ns.store(0, Ordering::Release);
            ss.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Stops every slot, as [`stop`](Self::stop) each.
    pub fn stop_all(&self) {
        for ss in self.shared.slots() {
            ss.deadline_ns.store(0, Ordering::Release);
        }
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Makes `slot` unable to sound again, with no fade: its stop epoch moves (so neither
    /// its source nor a fire issued before this call ever plays) and from the callback's
    /// next block it renders zeros and takes its queued routing at once. For a stream whose
    /// callback stood still past a fade's bound: a fade that never ran must not finish over
    /// a later owner's start once the device resumes. A click on resume is the cost; a
    /// running device needs [`stop`](Self::stop), which fades.
    pub fn cut(&self, slot: Slot) {
        if let Some(ss) = self.shared.slot(slot) {
            ss.deadline_ns.store(0, Ordering::Release);
            // The flag before the epoch: what is fired after this call carries the moved
            // epoch, and a callback that reads that epoch sees the flag with it, so the
            // cut is always taken before such a fire and never ends what it started.
            ss.cut.store(true, Ordering::Release);
            #[cfg(test)]
            crate::output::step::at(crate::output::step::Step::CutHalfway);
            ss.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Whether the callback has taken every routing queued for `slot`
    /// ([`set_routes`](Self::set_routes)): it takes one only once the slot is silent, so a
    /// settled slot no longer sounds on the outputs its routes left. A slot the generator
    /// does not have is settled.
    pub fn routes_settled(&self, slot: Slot) -> bool {
        self.slots
            .get(usize::from(slot.0))
            .is_none_or(|c| c.route_changes.slots() == c.route_changes.buffer().capacity())
    }

    /// Frames the callback has rendered since the stream opened: a count that stands still
    /// while time passes is a callback that does not run.
    pub fn frames_rendered(&self) -> u64 {
        self.shared.frames_rendered.load(Ordering::Relaxed)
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

    /// Drops sources the callback has replaced or stopped, in every slot; returns how many.
    /// Called by [`set_source`](Self::set_source) too.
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
    pub(crate) sources: rtrb::Consumer<QueuedSource>,
    pub(crate) retired: rtrb::Producer<Box<dyn SignalSource>>,
    pub(crate) route_changes: rtrb::Consumer<Routing>,
    pub(crate) fires: rtrb::Consumer<Fire>,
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
