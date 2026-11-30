//! How a pane draws what it shows, besides its views: the phase picture, where coherence
//! goes, the distortion unit, the impulse-response axes, the Leq windows' layout, the
//! legend shown or hidden, and the frequency axis the client shares across its panes.

use serde::{Deserialize, Serialize};

/// A pane's display settings. Each is used while the pane shows the kind it is of (the
/// phase view on a transfer pane, the Leq layout on an SPL pane) and kept while it shows
/// another, as the views are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaneDisplay {
    /// The frequency axis, Hz. One axis is shared by every frequency pane of a client (a
    /// stacked column reads one frequency at one x, and the cursor is one frequency), so
    /// every pane of a layout carries the same: the axis the client showed when it stored
    /// the layout.
    pub freq_hz: AxisSpan,
    /// How the transfer pane's phase view draws phase.
    pub phase_view: PhaseView,
    /// Where the transfer pane draws coherence in its magnitude view.
    pub coherence_placement: CoherencePlacement,
    /// The sweep pane's distortion unit.
    pub distortion_unit: DistortionUnit,
    /// The axes of the pane's impulse-response views (a transfer pane's, a sweep pane's).
    pub ir_axes: IrAxes,
    /// The SPL pane's Leq windows.
    pub leq: LeqLayout,
    /// The curves' legend is hidden (where it sits is the pane's `plates.legend`).
    pub legend_hidden: bool,
}

impl Default for PaneDisplay {
    /// What a client shows a new pane with.
    fn default() -> Self {
        Self {
            freq_hz: AxisSpan {
                lo: 20.0,
                hi: 20_000.0,
            },
            phase_view: PhaseView::Wrapped,
            coherence_placement: CoherencePlacement::Pane,
            distortion_unit: DistortionUnit::Db,
            ir_axes: IrAxes::default(),
            leq: LeqLayout::default(),
            legend_hidden: false,
        }
    }
}

impl PaneDisplay {
    /// Why the settings cannot be shown: a frequency axis not above 0 Hz with its top above
    /// its bottom, or an axis range not finite with its top above its bottom (refused,
    /// never clamped: it came from another client or a file).
    pub fn check(&self) -> Result<(), String> {
        let f = self.freq_hz;
        if !(f.lo > 0.0 && f.is_ordered()) {
            return Err(format!(
                "a pane's frequency axis is above 0 Hz with its top above its bottom, not {} … {}",
                f.lo, f.hi
            ));
        }
        let a = self.ir_axes;
        for (name, r) in [
            ("time", a.time_ms),
            ("amplitude", a.amplitude),
            ("level", Some(a.level_db)),
        ] {
            if let Some(r) = r
                && !r.is_ordered()
            {
                return Err(format!(
                    "a pane's impulse-response {name} axis is finite with its top above its \
                     bottom, not {} … {}",
                    r.lo, r.hi
                ));
            }
        }
        Ok(())
    }
}

/// An axis range, `lo` at the left or bottom, in the unit its field names.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AxisSpan {
    pub lo: f64,
    pub hi: f64,
}

impl AxisSpan {
    fn is_ordered(self) -> bool {
        self.lo.is_finite() && self.hi.is_finite() && self.lo < self.hi
    }
}

/// How the transfer pane's phase view draws phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseView {
    /// −180 … +180°.
    Wrapped,
    /// Unwrapped along frequency.
    Unwrapped,
    /// Group delay.
    GroupDelay,
}

/// Where the transfer pane draws coherence in its magnitude view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoherencePlacement {
    /// In a pane of its own (the coherence view).
    Pane,
    /// Over the magnitude, on its own 0 … 1 axis.
    OverlayOnMagnitude,
}

/// The sweep pane's distortion unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistortionUnit {
    /// dB re the fundamental.
    Db,
    /// Percent of the fundamental.
    Percent,
}

/// The axes of a pane's impulse-response views.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IrAxes {
    /// Time, ms re t = 0; `None`: the whole impulse response.
    pub time_ms: Option<AxisSpan>,
    /// The linear view's amplitude, FS; `None`: fitted to the impulse response's peak.
    pub amplitude: Option<AxisSpan>,
    /// The log and ETC views' level, dB re the peak.
    pub level_db: AxisSpan,
}

impl Default for IrAxes {
    /// The whole response, fitted, 60 dB under the peak and 3 above.
    fn default() -> Self {
        Self {
            time_ms: None,
            amplitude: None,
            level_db: AxisSpan { lo: -60.0, hi: 3.0 },
        }
    }
}

/// The SPL pane's Leq windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqLayout {
    /// Columns or tiles.
    pub style: LeqStyle,
    /// The history strip under the windows.
    pub history: bool,
}

/// How the Leq windows are laid out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeqStyle {
    /// One full-height bar per window.
    #[default]
    Columns,
    /// A grid of tiles with every figure written out.
    Tiles,
}
