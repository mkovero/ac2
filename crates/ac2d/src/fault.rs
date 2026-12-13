//! Faults a test can inject into a running daemon. Never compiled into a shipping binary.

use std::sync::{Mutex, PoisonError};

use ac2_proto::units::DaemonIncarnation;

/// Daemons whose next generator fire a stop of the output path's own overtakes, as a race
/// between a stop and a fire would.
static OVERTAKE_FIRE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(crate) fn overtake_next_fire(daemon: DaemonIncarnation) {
    OVERTAKE_FIRE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(daemon.0);
}

/// Whether `daemon`'s fire just issued is to be overtaken; asks once per injection.
pub(crate) fn take_overtake_fire(daemon: DaemonIncarnation) -> bool {
    let mut v = OVERTAKE_FIRE.lock().unwrap_or_else(PoisonError::into_inner);
    let found = v.iter().position(|&d| d == daemon.0);
    found.map(|i| v.swap_remove(i)).is_some()
}

/// Daemons whose next generator fire meets an output limit tightened far below it, as a
/// level path gone wrong would: the output path limits every sample.
static CLAMP_FIRE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(crate) fn clamp_next_fire(daemon: DaemonIncarnation) {
    CLAMP_FIRE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(daemon.0);
}

/// Whether `daemon`'s fire just issued is to be clamped; asks once per injection.
pub(crate) fn take_clamp_fire(daemon: DaemonIncarnation) -> bool {
    let mut v = CLAMP_FIRE.lock().unwrap_or_else(PoisonError::into_inner);
    let found = v.iter().position(|&d| d == daemon.0);
    found.map(|i| v.swap_remove(i)).is_some()
}

/// Daemons whose next generator fire has its gate deadline moved to just after it is
/// issued, as a lease lapsing at once would.
static TRIP_FIRE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(crate) fn trip_next_fire(daemon: DaemonIncarnation) {
    TRIP_FIRE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(daemon.0);
}

/// Whether `daemon`'s fire just issued is to trip its gate; asks once per injection.
pub(crate) fn take_trip_fire(daemon: DaemonIncarnation) -> bool {
    let mut v = TRIP_FIRE.lock().unwrap_or_else(PoisonError::into_inner);
    let found = v.iter().position(|&d| d == daemon.0);
    found.map(|i| v.swap_remove(i)).is_some()
}
