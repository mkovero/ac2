//! Transfer-function traces and the display math applied to them.
//!
//! The scene does no DSP: magnitude, phase and coherence arrive averaged and smoothed. What
//! it does compute is display math, all of it here and tested:
//!
//! - **Offset and polarity.** `mag + offset_db`; inverted polarity adds 180° to phase.
//! - **Validity.** A column with a non-zero validity mask or a non-finite value is a gap
//!   (NaN), so the line breaks instead of bridging over missing data.
//! - **Coherence.** Optional blanking (γ² below the curve's own threshold → gap) and an
//!   opacity curve (low coherence fades). Coherence itself is never blanked or faded.
//! - **Phase comparison time reference (decision 8b).** See below.
//! - **Unwrapped phase** for the alternative phase view. The group delay arrives with the
//!   columns ([`TfFrame::group_delay`]); only the shift below is added to it.
//!
//! # Phase relative to the shared reference delay
//!
//! A live TF is measured with the reference delayed by the trace's delay `τ_k`, so for a
//! path whose true response is `H(f)` the trace holds `H_k(f) = H(f) · e^{+jωτ_k}`
//! (`ω = 2πf`): its own propagation delay is compensated, and two traces of identical
//! boxes at different distances would look identical. To keep relative arrival visible,
//! every trace in the shared time base of the stream epoch is drawn as if it had been
//! measured with the *reference trace's* delay `τ_ref` (plus its own nudge `ν_k`,
//! decision 8a):
//!
//! ```text
//! H_disp,k(f) = H_k(f) · e^{-jω(τ_k − τ_ref − ν_k)}
//! φ_disp,k(f) = φ_k(f) − 360° · f · Δ_k,     Δ_k = τ_k − τ_ref − ν_k   [s]
//! ```
//!
//! For the reference trace itself `Δ = −ν` (normally 0). A trace that arrives 1 ms later
//! than the reference therefore shows an extra phase lag of 360° per kHz, and its group
//! delay reads 1 ms higher. Traces without a shared time base (imported, averaged, math,
//! another stream epoch — decision 8a "marked independent") keep their own alignment:
//! `Δ = −ν`. The rotation changes phase only; magnitude and coherence are untouched.
//!
//! # A measurement's own delay steps
//!
//! The time base of a live curve is its *arrival* `τ_k = D_k − n_k`: the applied delay `D_k`
//! less what the operator's delay steps (`delay.nudge`: `,` `.` and Ctrl / Alt) added to it,
//! `n_k`. Its columns hold `H(f) · e^{+jωD_k}`, so it is drawn as
//! `H(f) · e^{+jω(τ_ref + n_k + ν_k)}`: a step of the measurement's delay moves its own
//! curve by `e^{+jωΔ}` — the direction a `.` display nudge of the same size moves a trace —
//! and, as `τ_ref` is an arrival too, moves no other curve even when it is the reference.
//! Referred to `D_k` instead, the step would cancel on every curve but the reference, and on
//! the reference it would drag every other curve along: the whole picture would turn
//! together and the step would look like nothing. A capture records `D_k` with `n_k` as its
//! display nudge, so it is drawn exactly where the live curve was.

use ac2_proto::frame::{FrameStamp, TfFrame, ValidityMask};
use ac2_proto::model::{
    CrosstalkCurve, CurvePeaks, ImportNote, MicState, Polarity, Smoothing, SweepData, TraceData,
    TraceMeta, TraceMicCurve, TraceSource,
};
use ac2_proto::units::{MeasId, Seconds, StreamEpoch, TraceId};
use std::sync::{Arc, Mutex};

use crate::primitives::Color;
use crate::time::Freshness;
use crate::view::CoherenceStyle;

mod cache;
mod display;
mod text;
pub use cache::{DisplayCache, display_traces};
pub use display::{DisplayTrace, Joined, display_trace};
pub use text::{
    crosstalk_input, crosstalk_mic_text, curve_note, import_note, ir_file_text, mic_text,
    sweep_curve_note,
};

/// Identity of a displayed trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TraceKey {
    /// A running measurement.
    Live(MeasId),
    /// A stored trace.
    Stored(TraceId),
}

/// Time base of a trace's phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimeBase {
    /// Phase measured with `delay` in the shared time reference of stream `epoch`.
    Shared { epoch: StreamEpoch, delay: Seconds },
    /// Own alignment only; never compared against the shared reference.
    Independent,
}

/// One TF trace as input to the scene: borrowed columns plus display edits.
#[derive(Clone, Debug)]
pub struct TfTrace<'a> {
    pub key: TraceKey,
    pub name: String,
    pub color: Color,
    /// Column frequencies (from the frame's grid, [`GridDef::centres`](ac2_proto::GridDef::centres)).
    pub freqs: &'a [f64],
    pub mag_db: &'a [f32],
    pub phase_deg: Option<&'a [f32]>,
    pub coherence: Option<&'a [f32]>,
    pub validity: Option<&'a [ValidityMask]>,
    /// Group delay of the columns, seconds; `None`: not received (a live frame carries it
    /// only when asked), or no phase to have one.
    pub group_delay_s: Option<&'a [f32]>,
    /// The whole turns that unwrap the phase, column-aligned; `None`: not received (a live
    /// frame carries them only when asked), or no phase.
    pub phase_turns: Option<&'a [i32]>,
    pub offset_db: f64,
    pub polarity: Polarity,
    /// Per-trace delay nudge on top of the measured delay (decision 8a).
    pub nudge: Seconds,
    /// Live curves: what the measurement's delay steps added to its arrival (`n_k` of the
    /// module docs). Already in the columns and kept out of the time base, so it draws as a
    /// nudge; the legend's nudge tag includes it.
    pub delay_nudge: Seconds,
    pub time_base: TimeBase,
    /// Live traces: age of the newest frame. Stored traces: `None`.
    pub freshness: Option<Freshness>,
    /// Display smoothing the columns arrived with (the daemon applied it).
    pub smoothing: Option<Smoothing>,
    /// What the legend says after the name about where the curve comes from: a spatial
    /// average's `3 of 4 positions · power avg`.
    pub note: Option<String>,
    /// The stored trace the columns are borrowed from: they are then fixed for as long as
    /// it lives, so its display math can be kept between frames ([`DisplayCache`]).
    pub stored: Option<&'a Arc<TraceData>>,
    /// The selected stored trace: the trace keys act on it, so the plot and the legend
    /// mark it.
    pub selected: bool,
    /// Drawn for compare only (another measurement's or an imported curve, not the pane's
    /// group): the legend tags it [`COMPARED`].
    pub compared: bool,
    /// Ranges of the grid finer than the analysis behind the columns (the valid-resolution
    /// marker, [`crate::unresolved`]); `None`: not known (math traces, stored transfer
    /// curves).
    pub unresolved: Option<crate::unresolved::Source<'a>>,
    /// Span of the mic curve in the columns ([`crate::unresolved::mic_marks`]); `None`:
    /// no curve, or not known (math traces, stored curves).
    pub mic_range: Option<ac2_proto::model::FreqRange>,
    /// Where the averages behind the curve are still filling
    /// ([`crate::unresolved::settling_marks`]); `None`: settled, or a stored curve.
    pub settling: Option<ac2_proto::model::FreqRange>,
    /// Its parts averaged from before a pause of the signal ([`crate::stale`]).
    pub stale: Vec<crate::stale::Part>,
    /// An average's range across positions ([`crate::range_band`]); `None` for every other
    /// curve.
    pub range: Option<crate::range_band::Source<'a>>,
    /// A transfer function across two rigs holding a result the clocks stopped, or a delay
    /// that may have moved since: its phase is drawn faint (the magnitude stands), as the
    /// pane's banner says ([`crate::cross_rig::faint_phase`]).
    pub faint_phase: bool,
    /// A transfer function across two rigs: which, and how the remote one's audio is placed.
    /// Its delay includes the offset between their clocks or the network's transit, neither
    /// measured, so its readout says that instead of a distance.
    pub delay_between: Option<crate::cross_rig::DelayBetween>,
    /// The line under its delay readout: the delay without the stated device latency
    /// ([`crate::readout::arrival_without_latency`]).
    pub without_latency: Option<String>,
    /// The highest magnitude each column has reached where the curve is drawn,
    /// column-aligned (`hold/<meas>/peak`), while its measurement's peak mode holds.
    pub hold: Option<&'a [f32]>,
    /// The lowest and highest shown magnitude per column while the pane's min / max is on
    /// ([`crate::min_max`]).
    pub min_max: Option<crate::min_max::MinMax<'a>>,
    /// Its measurement's peak mode tracks: the pane marks and lists the peaks and dips of
    /// the curve it follows when this is the one.
    pub tracks: bool,
    /// The peaks and dips of its magnitude; `None`: not received (a live frame carries them,
    /// and a stored trace comes with them, only when asked).
    pub peaks: Option<&'a CurvePeaks>,
    /// The measurement's own analysis bins ([`crate::tf::bins`]); `None` for a stored curve.
    pub bins: Option<crate::tf::bins::BinSource<'a>>,
    /// Columns with γ² below this are not drawn (a gap): the coherence mask of the
    /// measurement the curve belongs to, so its line, hold, band and readout leave out the
    /// same columns whichever pane draws it. `None` = no blanking.
    pub blank_below: Option<f32>,
}

/// The legend tag of a compared curve, and the measurement tree's mark of a compared row.
pub const COMPARED: &str = "cmp";

/// The legend tag of a curve drawn with the line of its highest levels.
pub const PEAK_HOLD: &str = "peak hold";

/// The legend tag of a curve drawn with the band between its lowest and highest levels.
pub const MIN_MAX: &str = "min/max";

/// The legend tags of the line and the band drawn in a curve's own colour beside it.
pub(crate) fn extent_tags(hold: bool, min_max: bool) -> impl Iterator<Item = &'static str> {
    let hold = hold.then_some(PEAK_HOLD);
    hold.into_iter().chain(min_max.then_some(MIN_MAX))
}

impl<'a> TfTrace<'a> {
    /// A live trace from a TF frame of measurement `frame.meas`.
    pub fn live(
        frame: &'a TfFrame,
        stamp: &FrameStamp,
        freqs: &'a [f64],
        name: impl Into<String>,
        color: Color,
        freshness: Freshness,
    ) -> Self {
        Self {
            key: TraceKey::Live(frame.meas),
            name: name.into(),
            color,
            freqs,
            mag_db: &frame.mag,
            phase_deg: Some(&frame.phase),
            coherence: Some(&frame.coh),
            validity: Some(&frame.validity),
            group_delay_s: frame.group_delay.as_deref(),
            phase_turns: frame.phase_turns.as_deref(),
            peaks: frame.meta.peaks.as_deref(),
            offset_db: 0.0,
            polarity: Polarity::Normal,
            nudge: Seconds(0.0),
            delay_nudge: frame.meta.nudged,
            // The arrival: see "A measurement's own delay steps" in the module docs.
            time_base: TimeBase::Shared {
                epoch: stamp.stream_epoch,
                delay: Seconds(frame.meta.delay.0 - frame.meta.nudged.0),
            },
            freshness: Some(freshness),
            smoothing: frame.meta.smoothing,
            note: None,
            stored: None,
            selected: false,
            compared: false,
            unresolved: frame
                .meta
                .unresolved
                .as_ref()
                .map(|u| crate::unresolved::Source::Joined(u)),
            mic_range: frame.meta.mic_range,
            settling: frame.meta.settling,
            stale: crate::stale::live(&frame.meta.stale, stamp.capture_wall_ns, freshness),
            range: frame
                .meta
                .math
                .as_ref()
                .and_then(|m| m.range)
                .map(|spread| crate::range_band::Source {
                    spread,
                    band: frame.range.as_ref(),
                }),
            faint_phase: false,
            delay_between: None,
            without_latency: None,
            hold: None,
            min_max: None,
            tracks: false,
            bins: None,
            blank_below: None,
        }
    }

    /// A stored trace; colour, offset, polarity and nudge come from its edit record.
    /// Captured traces keep their epoch's shared time base; every other source is
    /// independent (decision 8a).
    pub fn stored(data: &'a Arc<TraceData>, freqs: &'a [f64], color: Color) -> Self {
        let m = &data.meta;
        let time_base = match m.source.shared_epoch() {
            Some(epoch) => TimeBase::Shared {
                epoch,
                delay: m.delay,
            },
            None => TimeBase::Independent,
        };
        let note = match &m.source {
            TraceSource::Math {
                expr,
                operands,
                phase,
                ..
            } => Some(crate::math::capture_note(
                expr,
                operands,
                *phase,
                m.kind == ac2_proto::model::TraceKind::Transfer,
            )),
            TraceSource::Generated { curve } => crate::target_curve::note(curve).map(str::to_owned),
            _ => None,
        };
        let note = crate::cross_rig::with_clocks_lost(note, &m.clocks_lost);
        Self {
            key: TraceKey::Stored(m.id),
            name: m.edit.name.clone(),
            color,
            freqs,
            mag_db: &data.mag_db,
            phase_deg: data.phase_deg.as_deref(),
            coherence: data.coherence.as_deref(),
            validity: None,
            group_delay_s: data.group_delay_s.as_deref(),
            phase_turns: data.phase_turns.as_deref(),
            peaks: None,
            offset_db: m.edit.offset.0,
            polarity: m.edit.polarity,
            nudge: m.edit.delay_nudge,
            delay_nudge: Seconds(0.0),
            time_base,
            freshness: None,
            smoothing: m.edit.smoothing,
            note,
            stored: Some(data),
            selected: false,
            compared: false,
            mic_range: None,
            settling: None,
            stale: m
                .stale
                .as_deref()
                .map(crate::stale::stored)
                .unwrap_or_default(),
            unresolved: data
                .sweep
                .as_ref()
                .and_then(|s| s.unresolved.as_ref())
                .map(|u| &u.response)
                .or(match &m.source {
                    ac2_proto::model::TraceSource::Imported {
                        ir_file: Some(f), ..
                    } => Some(&f.unresolved),
                    _ => None,
                })
                .map(crate::unresolved::Source::Interpolated),
            // Stored captures keep no range (the band is live only).
            range: None,
            faint_phase: false,
            delay_between: None,
            without_latency: None,
            hold: None,
            min_max: None,
            tracks: false,
            bins: None,
            blank_below: None,
        }
    }
}

/// The phase reference in force for one scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseReference {
    pub key: TraceKey,
    pub epoch: StreamEpoch,
    pub delay: Seconds,
}

/// The reference per decision 8b: the wanted trace if it has a shared time base, else the
/// first trace that does. `None` when no trace has one.
pub fn resolve_reference(
    traces: &[TfTrace<'_>],
    wanted: Option<TraceKey>,
) -> Option<PhaseReference> {
    let shared = |t: &TfTrace<'_>| match t.time_base {
        TimeBase::Shared { epoch, delay } => Some(PhaseReference {
            key: t.key,
            epoch,
            delay,
        }),
        TimeBase::Independent => None,
    };
    wanted
        .and_then(|k| traces.iter().find(|t| t.key == k).and_then(shared))
        .or_else(|| traces.iter().find_map(shared))
}

/// How a trace's phase relates to the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseRelation {
    /// It is the reference.
    Reference,
    /// Drawn relative to the reference delay.
    Relative,
    /// Own alignment (marked "indep." in the legend).
    Independent,
}

/// `Δ_k` of the module docs, seconds, and the relation it encodes.
pub fn phase_shift(t: &TfTrace<'_>, reference: Option<&PhaseReference>) -> (f64, PhaseRelation) {
    let nudge = t.nudge.0;
    match (t.time_base, reference) {
        (TimeBase::Shared { epoch, delay }, Some(r)) if epoch == r.epoch => {
            let rel = if r.key == t.key {
                PhaseRelation::Reference
            } else {
                PhaseRelation::Relative
            };
            (delay.0 - r.delay.0 - nudge, rel)
        }
        _ => (-nudge, PhaseRelation::Independent),
    }
}

/// Wraps degrees into (−180, 180].
pub fn wrap_deg(d: f64) -> f64 {
    let w = (d + 180.0).rem_euclid(360.0) - 180.0;
    if w == -180.0 { 180.0 } else { w }
}

/// Opacity for coherence `g2` under `style`, of a curve blanked below `blank_below` (1 when
/// coherence is unknown).
pub fn coherence_alpha(g2: f64, blank_below: Option<f32>, style: &CoherenceStyle) -> f32 {
    if !style.alpha || !g2.is_finite() {
        return 1.0;
    }
    let lo = f64::from(blank_below.unwrap_or(0.0));
    let hi = f64::from(style.alpha_full_at);
    let t = if hi > lo {
        ((g2 - lo) / (hi - lo)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let floor = f64::from(style.alpha_floor);
    (floor + (1.0 - floor) * t) as f32
}

#[cfg(test)]
mod tests;
