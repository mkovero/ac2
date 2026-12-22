//! Test-only: runs a control-side action between two reads of the callback's block start,
//! so each interleaving of the two threads is played out on one, deterministically.

use std::cell::RefCell;

/// A point in the renderer's block start, named by what was read last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The stop epoch of all slots.
    GlobalRead,
    /// The gate clock.
    ClockRead,
    /// The slot's stop epoch.
    EpochRead,
    /// The slot's cut flag.
    CutRead,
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
    /// The control side between the two halves of a cut (no step of a block).
    CutHalfway,
}

impl Step {
    /// The steps of a block, in order.
    pub(crate) const ALL: [Self; 13] = [
        Self::GlobalRead,
        Self::ClockRead,
        Self::EpochRead,
        Self::CutRead,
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

pub(crate) fn at(step: Step) {
    HOOK.with(|h| {
        // A step inside the action a hook runs is not a step of its own.
        if let Ok(mut h) = h.try_borrow_mut()
            && let Some(hook) = h.as_mut()
        {
            hook(step);
        }
    });
}
