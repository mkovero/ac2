//! Which output channels carry a generator slot, and at what trim.

use thiserror::Error;

use super::Slot;
use crate::level::Gain;

/// A generator routing that cannot work.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RouteError {
    /// The same output channel is listed twice.
    #[error("output channel {0} is routed twice")]
    Duplicate(u16),
    /// The stream has no such output channel.
    #[error("output channel {output} does not exist: the generator has {outputs} outputs")]
    OutOfRange {
        /// Requested channel.
        output: u16,
        /// Output channels of the generator (its stream).
        outputs: u16,
    },
    /// Another slot carries this output: an output has one generator, never a sum.
    #[error("output channel {output} is carried by generator slot {}", owner.index())]
    Owned {
        /// Requested channel.
        output: u16,
        /// The slot that carries it.
        owner: Slot,
    },
    /// The generator has no such slot (it has one per output channel).
    #[error("generator slot {} does not exist", .0.index())]
    NoSlot(Slot),
    /// More output channels than a generator can carry.
    #[error("{0} output channels; a generator carries at most {MAX_ROUTED_CHANNELS}")]
    TooManyOutputs(u16),
    /// Earlier routing changes are still waiting for the callback.
    #[error("generator routing queue is full; the callback has not caught up")]
    QueueFull,
}

/// Output channels a generator can carry (zero-based channels below this).
pub const MAX_ROUTED_CHANNELS: u16 = 256;

/// One output a slot carries, and the trim it carries it at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    /// Zero-based output channel.
    pub output: u16,
    /// Gain on this output only; clamped to 0..=1 when routed, so a trim can only lower the
    /// level the slot was admitted at.
    pub trim: Gain,
}

impl Route {
    /// `output` at the slot's own level.
    pub fn unity(output: u16) -> Self {
        Self {
            output,
            trim: Gain::UNITY,
        }
    }

    /// Unity routes to each of `outputs`.
    pub fn unity_all(outputs: &[u16]) -> Vec<Self> {
        outputs.iter().map(|&o| Self::unity(o)).collect()
    }
}

/// A set of output channels as a fixed-size bit set, so it crosses to the callback without
/// allocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RouteSet([u64; (MAX_ROUTED_CHANNELS as usize) / 64]);

impl RouteSet {
    fn insert(&mut self, channel: u16) {
        self.0[usize::from(channel) / 64] |= 1 << (channel % 64);
    }

    /// Keeps only the channels also in `other`.
    fn retain(&mut self, other: &Self) {
        for (w, o) in self.0.iter_mut().zip(other.0) {
            *w &= o;
        }
    }

    pub(crate) fn contains(&self, channel: usize) -> bool {
        self.0
            .get(channel / 64)
            .is_some_and(|w| w & (1 << (channel % 64)) != 0)
    }
}

/// What the callback needs of a slot's routes: the set and each output's linear trim. Fixed
/// size, so a change crosses the route ring without allocation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Routing {
    pub(crate) set: RouteSet,
    pub(crate) trims: [f32; MAX_ROUTED_CHANNELS as usize],
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            set: RouteSet::default(),
            trims: [0.0; MAX_ROUTED_CHANNELS as usize],
        }
    }
}

impl Routing {
    /// Drops the routes to channels not in `set`; the trims of the rest stay.
    pub(crate) fn retain(&mut self, set: &RouteSet) {
        self.set.retain(set);
        for (c, t) in self.trims.iter_mut().enumerate() {
            if !self.set.contains(c) {
                *t = 0.0;
            }
        }
    }

    /// Checks `routes` against a generator of `outputs` channels (no duplicates, all present)
    /// and builds the routing.
    pub(crate) fn new(routes: &[Route], outputs: u16) -> Result<Self, RouteError> {
        let mut r = Self::default();
        for route in routes {
            let o = route.output;
            if o >= outputs {
                return Err(RouteError::OutOfRange { output: o, outputs });
            }
            if r.set.contains(usize::from(o)) {
                return Err(RouteError::Duplicate(o));
            }
            r.set.insert(o);
            r.trims[usize::from(o)] = clamp_trim(route.trim.linear());
        }
        Ok(r)
    }
}

/// A trim only lowers: anything above unity is unity, and anything not a positive number
/// (including NaN, which `f32::clamp` would pass through) is silence. `Gain` is
/// deserializable, so its 0..=1 range is not a guarantee here.
pub(crate) fn clamp_trim(linear: f32) -> f32 {
    if linear > 0.0 { linear.min(1.0) } else { 0.0 }
}
