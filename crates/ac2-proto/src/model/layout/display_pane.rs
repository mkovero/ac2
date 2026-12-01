//! How a pane draws what it shows, besides its views: the phase picture, where coherence
//! goes, the distortion unit, the impulse-response axes, the Leq windows' layout, the
//! legend shown or hidden, the frequency axis.

use serde::{Deserialize, Serialize};

/// A pane's display settings. Each is used while the pane shows the kind it is of (the
/// phase view on a transfer pane, the Leq layout on an SPL pane) and kept while it shows
/// another, as the views are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaneDisplay {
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
    /// A frequency pane's (transfer, spectrum, distortion) frequency axis, Hz; `None`: the home
    /// range of the rig's rate. The operator's range as zoomed, never cut at a rig's Nyquist
    /// frequency: a slower rig only shows it cut, a faster one shows it whole again.
    pub freq_hz: Option<AxisSpan>,
}

impl Default for PaneDisplay {
    /// What a client shows a new pane with.
    fn default() -> Self {
        Self {
            phase_view: PhaseView::Wrapped,
            coherence_placement: CoherencePlacement::Pane,
            distortion_unit: DistortionUnit::Db,
            ir_axes: IrAxes::default(),
            leq: LeqLayout::default(),
            legend_hidden: false,
            freq_hz: None,
        }
    }
}

/// The farthest an impulse-response time axis reaches from t = 0, ms: a day, the longest
/// capture the daemon takes ([`crate::model::RecordRequest::MAX_DURATION_S`]); a client
/// pans its axis at most one IR length past the IR, which no IR is longer than.
pub const IR_TIME_LIMIT_MS: f64 = crate::model::RecordRequest::MAX_DURATION_S * 1000.0;
/// The largest amplitude a linear impulse-response axis reaches, FS: a transfer function
/// with 40 dB of gain.
pub const IR_AMPLITUDE_LIMIT_FS: f64 = 100.0;
/// The narrowest amplitude span, FS (−120 dB re full scale).
pub const IR_AMPLITUDE_MIN_SPAN_FS: f64 = 1e-6;
/// The farthest a dB axis reaches either side of its reference, dB.
pub const LEVEL_LIMIT_DB: f64 = 300.0;
/// The narrowest dB span: a tenth of a dB still gets its own label.
pub const LEVEL_MIN_SPAN_DB: f64 = 1.0;
/// The lowest bottom a frequency axis is kept with, Hz: a decade under the 1 Hz a client
/// zooms out to, so a range written from log-axis arithmetic (rounding in the last bit)
/// is never refused, while a nonsense one (0 Hz, where a log axis has no place) is.
pub const FREQ_AXIS_LO_HZ: f64 = 0.1;
/// The highest top a frequency axis is kept with, Hz: well above the half rate of any
/// stream a rig runs, with the same room for rounding.
pub const FREQ_AXIS_HI_HZ: f64 = 1e6;

impl PaneDisplay {
    /// Why the settings cannot be shown: an impulse-response axis not finite with its top
    /// above its bottom, or outside what a client navigates to: time within
    /// ±[`IR_TIME_LIMIT_MS`], amplitude within ±[`IR_AMPLITUDE_LIMIT_FS`] and at least
    /// [`IR_AMPLITUDE_MIN_SPAN_FS`] wide, level within ±[`LEVEL_LIMIT_DB`] and at least
    /// [`LEVEL_MIN_SPAN_DB`] wide; a frequency axis not finite with its top above its
    /// bottom, or outside [`FREQ_AXIS_LO_HZ`] … [`FREQ_AXIS_HI_HZ`] (refused, never clamped:
    /// it came from another client or a file).
    pub fn check(&self) -> Result<(), String> {
        if let Some(f) = self.freq_hz
            && !(f.is_ordered() && f.lo >= FREQ_AXIS_LO_HZ && f.hi <= FREQ_AXIS_HI_HZ)
        {
            return Err(format!(
                "a pane's frequency axis is finite with its top above its bottom, within \
                 {FREQ_AXIS_LO_HZ} … {FREQ_AXIS_HI_HZ} Hz, not {} … {}",
                f.lo, f.hi
            ));
        }
        let a = self.ir_axes;
        for (name, r, limit, min_span, unit) in [
            ("time", a.time_ms, IR_TIME_LIMIT_MS, 0.0, "ms"),
            (
                "amplitude",
                a.amplitude,
                IR_AMPLITUDE_LIMIT_FS,
                IR_AMPLITUDE_MIN_SPAN_FS,
                "FS",
            ),
            (
                "level",
                Some(a.level_db),
                LEVEL_LIMIT_DB,
                LEVEL_MIN_SPAN_DB,
                "dB",
            ),
        ] {
            let Some(r) = r else { continue };
            if !r.is_ordered() {
                return Err(format!(
                    "a pane's impulse-response {name} axis is finite with its top above its \
                     bottom, not {} … {}",
                    r.lo, r.hi
                ));
            }
            if r.lo < -limit || r.hi > limit || r.hi - r.lo < min_span {
                return Err(format!(
                    "a pane's impulse-response {name} axis is within ±{limit} {unit} and at \
                     least {min_span} {unit} wide, not {} … {}",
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Each impulse-response axis is refused beyond its limits or narrower than its
    /// narrowest span, and kept at them.
    #[test]
    fn display_ranges_are_bounded() {
        let with = |f: &dyn Fn(&mut IrAxes)| {
            let mut d = PaneDisplay::default();
            f(&mut d.ir_axes);
            d.check()
        };
        let span = |lo, hi| AxisSpan { lo, hi };
        assert!(PaneDisplay::default().check().is_ok());
        assert!(with(&|a| a.time_ms = Some(span(-IR_TIME_LIMIT_MS, IR_TIME_LIMIT_MS))).is_ok());
        assert!(with(&|a| a.time_ms = Some(span(0.0, 2.0 * IR_TIME_LIMIT_MS))).is_err());
        assert!(with(&|a| a.time_ms = Some(span(1.0, 1.0))).is_err());
        assert!(with(&|a| a.amplitude = Some(span(-100.0, 100.0))).is_ok());
        assert!(with(&|a| a.amplitude = Some(span(-1e9, 1e9))).is_err());
        assert!(with(&|a| a.amplitude = Some(span(0.0, 1e-9))).is_err());
        assert!(with(&|a| a.level_db = span(-300.0, 300.0)).is_ok());
        assert!(with(&|a| a.level_db = span(-1e6, 0.0)).is_err());
        assert!(with(&|a| a.level_db = span(0.0, 0.5)).is_err());
        assert!(with(&|a| a.level_db = span(f64::NAN, 0.0)).is_err());
    }

    /// A frequency axis is refused upside down, not finite or outside its bounds, and kept
    /// at them.
    #[test]
    fn a_frequency_axis_is_bounded() {
        let with = |lo: f64, hi: f64| {
            PaneDisplay {
                freq_hz: Some(AxisSpan { lo, hi }),
                ..PaneDisplay::default()
            }
            .check()
        };
        assert!(with(FREQ_AXIS_LO_HZ, FREQ_AXIS_HI_HZ).is_ok());
        assert!(with(20.0, 20_000.0).is_ok());
        assert!(with(1000.0, 1000.0).is_err());
        assert!(with(8000.0, 50.0).is_err());
        assert!(with(0.0, 20_000.0).is_err());
        assert!(with(20.0, 2e6).is_err());
        assert!(with(f64::NAN, 20_000.0).is_err());
        assert!(with(20.0, f64::INFINITY).is_err());
    }
}
