//! A pane's display settings as a layout carries them ([`wire::PaneDisplay`]) and back: the
//! one mapping the wire layout and ui.toml both use.

use crate::state::PaneModes;
use ac2_proto::model::layout as wire;
use ac2_scene::axis::Range;
use ac2_scene::view::{CoherencePlacement, DistortionUnit, IrAxes, LeqLayout, LeqStyle, PhaseView};

fn span(r: Range) -> wire::AxisSpan {
    wire::AxisSpan { lo: r.lo, hi: r.hi }
}

fn range(s: wire::AxisSpan) -> Range {
    Range::new(s.lo, s.hi)
}

/// The display settings of a pane with modes `m`.
pub(crate) fn wire_display(m: &PaneModes) -> wire::PaneDisplay {
    wire::PaneDisplay {
        phase_view: match m.phase {
            PhaseView::Wrapped => wire::PhaseView::Wrapped,
            PhaseView::Unwrapped { .. } => wire::PhaseView::Unwrapped,
            PhaseView::GroupDelay { .. } => wire::PhaseView::GroupDelay,
        },
        coherence_placement: match m.coherence_placement {
            CoherencePlacement::Pane => wire::CoherencePlacement::Pane,
            CoherencePlacement::OverlayOnMagnitude => wire::CoherencePlacement::OverlayOnMagnitude,
        },
        distortion_unit: match m.distortion_unit {
            DistortionUnit::Db => wire::DistortionUnit::Db,
            DistortionUnit::Percent => wire::DistortionUnit::Percent,
        },
        ir_axes: wire::IrAxes {
            time_ms: m.ir.time_ms.map(span),
            amplitude: m.ir.amplitude.map(span),
            level_db: span(m.ir.level_db),
        },
        leq: wire::LeqLayout {
            style: match m.leq.style {
                LeqStyle::Columns => wire::LeqStyle::Columns,
                LeqStyle::Tiles => wire::LeqStyle::Tiles,
            },
            history: m.leq.history,
        },
        legend_hidden: m.legend_hidden,
        // The app's one frequency axis, not a pane mode: the layout adds it
        // (`AppState::pane_layout`).
        freq_hz: None,
    }
}

/// `m` with display settings `d`. The IR cursor starts unset.
pub(crate) fn set_display(m: &mut PaneModes, d: &wire::PaneDisplay) {
    m.phase = match d.phase_view {
        wire::PhaseView::Wrapped => PhaseView::Wrapped,
        wire::PhaseView::Unwrapped => PhaseView::UNWRAPPED,
        wire::PhaseView::GroupDelay => PhaseView::GROUP_DELAY,
    };
    m.coherence_placement = match d.coherence_placement {
        wire::CoherencePlacement::Pane => CoherencePlacement::Pane,
        wire::CoherencePlacement::OverlayOnMagnitude => CoherencePlacement::OverlayOnMagnitude,
    };
    m.distortion_unit = match d.distortion_unit {
        wire::DistortionUnit::Db => DistortionUnit::Db,
        wire::DistortionUnit::Percent => DistortionUnit::Percent,
    };
    m.ir = IrAxes {
        time_ms: d.ir_axes.time_ms.map(range),
        amplitude: d.ir_axes.amplitude.map(range),
        level_db: range(d.ir_axes.level_db),
        cursor_ms: None,
        cursor_mark_ms: None,
    };
    m.leq = LeqLayout {
        style: match d.leq.style {
            wire::LeqStyle::Columns => LeqStyle::Columns,
            wire::LeqStyle::Tiles => LeqStyle::Tiles,
        },
        history: d.leq.history,
    };
    m.legend_hidden = d.legend_hidden;
}
