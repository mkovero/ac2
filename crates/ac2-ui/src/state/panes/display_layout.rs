//! A pane's display settings as a layout carries them ([`wire::PaneDisplay`]) and back: the
//! one mapping the wire layout and ui.toml both use.

use crate::state::PaneModes;
use ac2_proto::model::layout as wire;
use ac2_scene::axis::Range;
use ac2_scene::view::{
    CoherencePlacement, DistortionUnit, FreqRange, IrAxes, LeqLayout, LeqStyle, PhaseView,
};

fn span(r: Range) -> wire::AxisSpan {
    wire::AxisSpan { lo: r.lo, hi: r.hi }
}

fn range(s: wire::AxisSpan) -> Range {
    Range::new(s.lo, s.hi)
}

/// The display settings of a pane with modes `m`, on the client's frequency axis `freq`.
pub(crate) fn wire_display(m: &PaneModes, freq: FreqRange) -> wire::PaneDisplay {
    wire::PaneDisplay {
        freq_hz: wire::AxisSpan {
            lo: freq.lo,
            hi: freq.hi,
        },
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
    }
}

/// `m` with display settings `d` (the frequency axis is the client's, not the pane's: the
/// caller takes it from [`wire::PaneDisplay::freq_hz`]). The IR cursor starts unset.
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

/// The frequency axis display settings `d` carry.
pub(crate) fn freq_of(d: &wire::PaneDisplay) -> FreqRange {
    FreqRange {
        lo: d.freq_hz.lo,
        hi: d.freq_hz.hi,
    }
}
