//! Which panes a message makes stale, so a frame rebuilds only those.

use std::sync::Arc;

use ac2_proto::topic::{Stream, Topic};

use crate::conn::DataSnapshot;
use crate::state::{Msg, PaneKind};

/// The panes a frame tick rebuilds: every motion in progress moves its own panes on the same
/// tick. A tick given to one motion alone stops the others: the spectrum curve would halt
/// for the 0.3 s of each once-a-second Leq bar ease. The last step of each lands it.
pub(super) fn tick_touches(
    navigating: bool,
    bars_easing: bool,
    spectrum_gliding: bool,
    walk_bar_easing: bool,
) -> Vec<PaneKind> {
    let mut panes = Vec::new();
    // The frequency axis moves while navigation settles.
    if navigating {
        panes.extend([PaneKind::Transfer, PaneKind::Spectrum, PaneKind::Distortion]);
    }
    // The Leq bars glide to their newest frame.
    if bars_easing {
        panes.push(PaneKind::Spl);
    }
    // The live spectrum curves glide to their newest frame.
    if spectrum_gliding && !panes.contains(&PaneKind::Spectrum) {
        panes.push(PaneKind::Spectrum);
    }
    // A walk's readiness bar glides to its newest frame's fill.
    if walk_bar_easing {
        panes.push(PaneKind::Walk);
    }
    panes
}

/// Which panes a message can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Touches {
    /// The frame clock: whatever is in motion ([`tick_touches`]).
    Tick,
    /// New frames: the panes drawing the topics whose picture changed.
    Data,
    /// A mirror view: every pane, unless only keepalive time moved.
    Mirror,
    /// The SPL meter's Leq history.
    Spl,
    /// The toasts' hover and dismissal: no pane.
    Toasts,
    /// The mouse on a plate: the panes that draw plates, rebuilt on every step of a drag.
    Plates,
    /// The pointer moving over a 3D spectrograph: the spectrum panes (one of them draws
    /// it).
    Spectrum,
    /// Keys, commands, replies: anything may change.
    All,
}

impl Touches {
    pub(super) fn of(msg: &Msg) -> Self {
        use crate::conn::ConnEvent;
        match msg {
            Msg::Tick { .. } => Self::Tick,
            // A row dragged over the panes changes the drag's highlight and label, drawn
            // over the panes; the panes' own pictures stay until it is dropped.
            Msg::ToastsHeld(_)
            | Msg::DismissToast(_)
            | Msg::Rasterizer(_)
            | Msg::RowDrag(
                crate::state::DragMsg::Start(_)
                | crate::state::DragMsg::Over(_)
                | crate::state::DragMsg::OverRow(_),
            ) => Self::Toasts,
            // The pane was just drawn at that width; only what the link receives follows.
            Msg::PlotWidth { .. } => Self::Toasts,
            Msg::Plate(_) | Msg::LegendScroll { .. } => Self::Plates,
            Msg::Cam3d(_, crate::state::Cam3dMsg::Point(_)) => Self::Spectrum,
            Msg::LeqStrip(..) => Self::Spl,
            Msg::Conn(_, e) => match **e {
                ConnEvent::Data(_) => Self::Data,
                ConnEvent::Mirror(_) => Self::Mirror,
                ConnEvent::LeqBackfill { .. }
                | ConnEvent::LeqSpan { .. }
                | ConnEvent::BandHistory { .. } => Self::Spl,
                _ => Self::All,
            },
            _ => Self::All,
        }
    }
}

/// The panes that draw `topic`. Input meters are drawn by the chrome, outside any pane, and
/// by the Programme panes.
fn topic_panes(topic: &Topic) -> &'static [PaneKind] {
    match topic {
        Topic::StreamLevels | Topic::StreamGonio => &[PaneKind::Programme],
        Topic::Data { stream, .. } => match stream {
            Stream::Tf => &[PaneKind::Transfer, PaneKind::Walk],
            Stream::Ir => &[PaneKind::Transfer],
            Stream::Spec | Stream::Rta => &[PaneKind::Spectrum],
            Stream::Spl | Stream::Leq | Stream::BandLeq => &[PaneKind::Spl],
            Stream::Levels => &[],
        },
        Topic::Bins { .. } => &[PaneKind::Transfer],
        Topic::Hold { .. } => &[PaneKind::Transfer, PaneKind::Spectrum],
        // Named one by one: a new topic has to say here which panes draw it.
        Topic::PreviewLevels
        | Topic::PreviewGonio
        | Topic::Timing
        | Topic::Evt
        | Topic::Ka
        | Topic::GroupDelay { .. }
        | Topic::PhaseTurns { .. }
        | Topic::MedianCoherence { .. }
        | Topic::Peaks { .. }
        | Topic::SourceLevels
        | Topic::Audio { .. } => &[],
    }
}

/// The panes whose picture differs between snapshots `old` and `new`: a topic coming or
/// going, new content, a STALE flip; every pane when the daemon's liveness flips.
pub(super) fn data_touches(
    old: Option<&DataSnapshot>,
    new: Option<&DataSnapshot>,
) -> Vec<PaneKind> {
    let (Some(old), Some(new)) = (old, new) else {
        return PaneKind::ALL.to_vec();
    };
    if old.latest.responding != new.latest.responding {
        return PaneKind::ALL.to_vec();
    }
    let mut out: Vec<PaneKind> = Vec::new();
    let mut add = |t: &Topic| {
        for p in topic_panes(t) {
            if !out.contains(p) {
                out.push(*p);
            }
        }
    };
    for (k, n) in &new.latest.frames {
        let changed = old.latest.frames.get(k).is_none_or(|o| {
            o.stale != n.stale
                || (!Arc::ptr_eq(&o.frame, &n.frame)
                    && !crate::conn::same_picture(&o.frame, &n.frame))
        });
        if changed {
            add(&n.topic);
        }
    }
    for (k, o) in &old.latest.frames {
        if !new.latest.frames.contains_key(k) {
            add(&o.topic);
        }
    }
    out
}
