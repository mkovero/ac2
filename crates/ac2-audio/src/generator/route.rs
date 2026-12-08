//! Which output channels carry a generator.

use thiserror::Error;

/// A generator routing that cannot work.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RouteError {
    /// The same output channel is listed twice.
    #[error("output channel {0} is routed twice")]
    Duplicate(u16),
    /// The channel is beyond the largest channel a generator can carry.
    #[error("output channel {0} is above the routable maximum {max}", max = MAX_ROUTED_CHANNELS - 1)]
    OutOfRange(u16),
    /// Earlier routing changes are still waiting for the callback.
    #[error("generator routing queue is full; the callback has not caught up")]
    QueueFull,
}

/// Output channels a generator can be routed to (zero-based channels below this).
pub const MAX_ROUTED_CHANNELS: u16 = 256;

/// The set of output channels carrying the generator: a fixed-size bit set, so a routing
/// change crosses to the callback without allocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RouteSet([u64; (MAX_ROUTED_CHANNELS as usize) / 64]);

impl RouteSet {
    /// Checks `routes` (no duplicates, all routable) and builds the set.
    pub(crate) fn new(routes: &[u16]) -> Result<Self, RouteError> {
        let mut set = Self::default();
        for &r in routes {
            if r >= MAX_ROUTED_CHANNELS {
                return Err(RouteError::OutOfRange(r));
            }
            if set.contains(usize::from(r)) {
                return Err(RouteError::Duplicate(r));
            }
            set.0[usize::from(r) / 64] |= 1 << (r % 64);
        }
        Ok(set)
    }

    pub(crate) fn contains(&self, channel: usize) -> bool {
        self.0
            .get(channel / 64)
            .is_some_and(|w| w & (1 << (channel % 64)) != 0)
    }
}
