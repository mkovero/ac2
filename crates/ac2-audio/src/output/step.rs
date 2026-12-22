//! Test-only: runs a control-side action between two reads of the callback's block start,
//! so each interleaving of the two threads is played out on one, deterministically.

use std::cell::RefCell;

/// A point in the renderer's block start, named by what was read last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The stop epoch of all slots.
    GlobalRead,
    /// The gate clock (and the slot's cut flag).
    ClockRead,
    /// The slot's stop epoch.
    EpochRead,
    /// The slot's gate deadline.
    GateRead,
    /// The source queue.
    SourceTaken,
    /// A fire for the installed source.
    FireSeen,
    /// The deadline again, for that fire.
    GateReread,
    /// The stop epochs and the source queue again, for that fire.
    EpochsReread,
    /// The fire queue.
    FiresTaken,
    /// The routing queue.
    RoutesTaken,
    /// The routing queues of the slots that waited for an output, of all slots.
    AllRoutesTaken,
    /// The stop epochs again, after the routings.
    StopsReread,
}

impl Step {
    pub(crate) const ALL: [Self; 12] = [
        Self::GlobalRead,
        Self::ClockRead,
        Self::EpochRead,
        Self::GateRead,
        Self::SourceTaken,
        Self::FireSeen,
        Self::GateReread,
        Self::EpochsReread,
        Self::FiresTaken,
        Self::RoutesTaken,
        Self::AllRoutesTaken,
        Self::StopsReread,
    ];
}

type Hook = Box<dyn FnMut(Step)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Calls `hook` at every step of this thread's renderers until [`clear`].
pub(crate) fn set(hook: impl FnMut(Step) + 'static) {
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

pub(crate) fn clear() {
    HOOK.with(|h| *h.borrow_mut() = None);
}

pub(super) fn at(step: Step) {
    HOOK.with(|h| {
        if let Some(hook) = h.borrow_mut().as_mut() {
            hook(step);
        }
    });
}
