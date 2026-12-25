//! Sweep measurements (runs, distortion, impulse response) and the room acoustics derived from them.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{EssSpec, MicState, Resolution, TraceMicCurve, Unresolved, input_words};
use crate::units::{ClientId, Db, Dbfs, Hz, MeasId, RigId, Seconds, SweepId, TraceId, WallNs};

/// A sweep measurement's settings: what each `sweep.run` of it plays and records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepConfig {
    /// Reference input (the loopback), zero-based.
    pub reference_input: u16,
    /// Measurement inputs (the mics), zero-based: one play records every one against the
    /// same reference, and each makes its own trace. 1 … [`SweepConfig::MAX_INPUTS`], none
    /// twice, none the reference ([`SweepConfig::check_inputs`]).
    pub measurement_inputs: Vec<u16>,
    /// Inputs the operator states are undriven (zero-based): each is recorded beside the one
    /// measurement input and read as crosstalk re its fundamental, a curve on its trace, not
    /// a trace of its own. Empty = none ([`SweepConfig::check_inputs`]).
    pub crosstalk_inputs: Vec<u16>,
    /// Output channels carrying the sweep (zero-based): the speaker's and the loopback's.
    pub outputs: Vec<u16>,
    /// RMS levels of the sweep's constant-envelope part, typed by the operator (there is no
    /// default level), 1 … [`SweepConfig::MAX_LEVELS`]: a run plays each in this order and
    /// makes a trace per level; every one is checked against the max level at every run.
    pub levels: Vec<Dbfs>,
    /// The sweep.
    pub sweep: EssSpec,
    /// Sweeps played and averaged, 1 … [`SweepConfig::MAX_REPEATS`].
    pub repeats: u8,
    /// Linear-response gate after the arrival; `None` = the whole response up to the noise
    /// window.
    pub gate: Option<Seconds>,
    /// Silence recorded after each sweep (the room's decay and its noise; room parameters
    /// are computed up to its end), at most [`SweepConfig::MAX_TAIL`]; `None` or anything
    /// shorter = the shortest the analysis needs (1 s or more).
    pub tail: Option<Seconds>,
    /// Harmonic windows at the lowest columns; `fine` also lengthens the silence after
    /// each sweep, so it is part of the measurement, not only of its analysis.
    pub lf_harmonics: LfHarmonics,
    /// Points per octave of the run's trace (its response and distortion curves); a
    /// change applies to the next run, stored traces keep their grid.
    pub resolution: Resolution,
}

/// Harmonic windows at the lowest columns (harmonics below about 1 kHz), where 1/24 octave
/// is narrower than a few of the window's resolution cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LfHarmonics {
    /// Every order in one shared window: the lowest floor, coarser resolution at the
    /// lowest columns.
    #[default]
    Standard,
    /// Each order in its own longest window: finer low-frequency resolution and columns
    /// below 20 Hz on a sweep that starts there, a higher floor there, and up to four of the
    /// longest window of silence after each sweep.
    Fine,
}

impl SweepConfig {
    /// Longest silence after each sweep.
    pub const MAX_TAIL: Seconds = Seconds(20.0);

    /// Most repeats.
    pub const MAX_REPEATS: u8 = 8;

    /// Most measurement inputs of one sweep: a spatial average takes at most as many
    /// operands (`MathConfig::MAX_AVERAGE`).
    pub const MAX_INPUTS: usize = 16;

    /// Most levels of one run.
    pub const MAX_LEVELS: usize = 16;

    /// The levels make a run: 1 … [`SweepConfig::MAX_LEVELS`], each finite. A level may
    /// repeat: the same level twice in a run is a repeatability check.
    pub fn check_levels(&self) -> Result<(), SweepLevelsError> {
        check_sweep_levels(&self.levels)
    }

    /// The run's highest level: what its source is admitted at and what a stimulus bar
    /// shows for it. NaN for an empty list, which no check admits.
    pub fn top_level(&self) -> Dbfs {
        Dbfs(self.levels.iter().map(|l| l.0).fold(f64::NAN, f64::max))
    }

    /// The reference, measurement and crosstalk inputs make a run: at least one measurement
    /// input, measurement and crosstalk inputs together at most [`SweepConfig::MAX_INPUTS`],
    /// none listed twice and none the reference; crosstalk inputs need exactly one
    /// measurement input.
    pub fn check_inputs(&self) -> Result<(), SweepInputsError> {
        check_sweep_inputs(
            self.reference_input,
            &self.measurement_inputs,
            &self.crosstalk_inputs,
        )
    }
}

/// [`SweepConfig::check_inputs`] on inputs not yet in a config.
pub fn check_sweep_inputs(
    reference: u16,
    inputs: &[u16],
    crosstalk: &[u16],
) -> Result<(), SweepInputsError> {
    if inputs.is_empty() {
        return Err(SweepInputsError::None);
    }
    if inputs.len() + crosstalk.len() > SweepConfig::MAX_INPUTS {
        return Err(SweepInputsError::TooMany(inputs.len() + crosstalk.len()));
    }
    for (i, m) in inputs.iter().enumerate() {
        if *m == reference {
            return Err(SweepInputsError::IsReference(*m));
        }
        if inputs[..i].contains(m) {
            return Err(SweepInputsError::Twice(*m));
        }
    }
    // A crosstalk curve is a ratio to one driven input's fundamental: with two driven
    // inputs it would have no single denominator.
    if !crosstalk.is_empty() && inputs.len() != 1 {
        return Err(SweepInputsError::CrosstalkNeedsOne(inputs.len()));
    }
    for (i, x) in crosstalk.iter().enumerate() {
        if *x == reference {
            return Err(SweepInputsError::IsReference(*x));
        }
        if inputs.contains(x) {
            return Err(SweepInputsError::CrosstalkIsMeasurement(*x));
        }
        if crosstalk[..i].contains(x) {
            return Err(SweepInputsError::CrosstalkTwice(*x));
        }
    }
    Ok(())
}

/// [`SweepConfig::check_levels`] on levels not yet in a config.
pub fn check_sweep_levels(levels: &[Dbfs]) -> Result<(), SweepLevelsError> {
    if levels.is_empty() {
        return Err(SweepLevelsError::None);
    }
    if levels.len() > SweepConfig::MAX_LEVELS {
        return Err(SweepLevelsError::TooMany(levels.len()));
    }
    match levels.iter().position(|l| !l.0.is_finite()) {
        Some(i) => Err(SweepLevelsError::NotFinite(i + 1)),
        None => Ok(()),
    }
}

/// Why a sweep's levels make no run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SweepLevelsError {
    /// No level.
    #[error("a sweep needs a level")]
    None,
    /// More than [`SweepConfig::MAX_LEVELS`].
    #[error("{0} levels: a sweep run plays at most {max}", max = SweepConfig::MAX_LEVELS)]
    TooMany(usize),
    /// Level `n` (1-based) is not a finite number.
    #[error("level {0} is not a finite number")]
    NotFinite(usize),
}

/// What kind of input a sweep trace's measured input was at the run: a mic hears a room, so
/// its impulse response carries room parameters worth reading; a line or digital input is
/// an electrical path, whose decay is no room's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SweepInputKind {
    /// A measurement microphone.
    Mic,
    /// Any other input: line level or a digital feed.
    Line,
}

/// Why a sweep's inputs make no run (inputs zero-based, shown 1-based).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SweepInputsError {
    /// No measurement input.
    #[error("a sweep needs at least one measurement input")]
    None,
    /// More than [`SweepConfig::MAX_INPUTS`].
    #[error("{0} measurement and crosstalk inputs: a sweep records at most {max}", max = SweepConfig::MAX_INPUTS)]
    TooMany(usize),
    /// A measurement input listed twice.
    #[error("measurement {} is listed twice", input_words(*.0))]
    Twice(u16),
    /// A measurement input is the reference.
    #[error("{} is the reference: it cannot also be a measurement input", input_words(*.0))]
    IsReference(u16),
    /// Crosstalk inputs with other than one measurement input (the count).
    #[error("a crosstalk input is read re the one measurement input: {0} are listed")]
    CrosstalkNeedsOne(usize),
    /// A crosstalk input is also a measurement input.
    #[error("{} is a measurement input: it cannot also be a crosstalk input", input_words(*.0))]
    CrosstalkIsMeasurement(u16),
    /// A crosstalk input listed twice.
    #[error("crosstalk {} is listed twice", input_words(*.0))]
    CrosstalkTwice(u16),
}

/// Why a sweep run ended without a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SweepFailure {
    /// `gen.stop`, `gen.release` or a forced takeover stopped it.
    Stopped,
    /// The stimulus lease expired.
    LeaseExpired,
    /// The stream closed or reopened.
    StreamClosed,
    /// Audio was lost while recording (an xrun or overflow).
    Dropout,
    /// The reference input carries no sweep.
    NoReference,
    /// The analysis refused the recording.
    Analysis,
    /// No measured input carried the sweep at a level: no arrival stood above the noise on
    /// any. That level and those after it are not measured.
    NoStimulus,
}

/// Where a sweep run is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SweepStatus {
    /// Playing and recording sweep `repeat` of level `level` (both 1-based).
    Playing {
        /// Level, in the order of the run's `levels`.
        level: u8,
        /// Repeat.
        repeat: u8,
    },
    /// Recorded; the analysis runs.
    Analysing,
    /// Stored: one sweep trace per level and measurement input.
    Done {
        /// The traces, level by level in the order of the run's `levels`, within a level in
        /// the order of its `measurement_inputs`.
        traces: Vec<TraceId>,
    },
    /// Ended before every level was stored: the run is incomplete. The levels analysed
    /// before the end are kept; the audio of the rest is discarded.
    Failed {
        /// Why.
        reason: SweepFailure,
        /// Detail for the operator.
        msg: String,
        /// The traces kept, ordered as `Done`'s: whole levels only, none when it ended in
        /// its first level.
        traces: Vec<TraceId>,
    },
}

/// The latest sweep run (`sweep.run`), mirrored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepRun {
    /// Id.
    pub id: SweepId,
    /// The sweep measurement it runs.
    pub meas: MeasId,
    /// Client that started it.
    pub owner: ClientId,
    /// Name of the traces it makes: with several measurement inputs each trace's name adds
    /// its input's name.
    pub name: String,
    /// Reference input.
    pub reference_input: u16,
    /// Measurement inputs, each recorded into its own trace.
    pub measurement_inputs: Vec<u16>,
    /// Undriven inputs, each read as a crosstalk curve on the measurement input's trace.
    pub crosstalk_inputs: Vec<u16>,
    /// Outputs playing it.
    pub outputs: Vec<u16>,
    /// Levels, played in this order.
    pub levels: Vec<Dbfs>,
    /// Sweep as requested.
    pub sweep: EssSpec,
    /// Actual duration of each emitted sweep: the rate constant is rounded, and the sweep
    /// starts two octaves below the requested start at a rising level.
    pub sweep_duration: Seconds,
    /// Silence after each sweep.
    pub post_roll: Seconds,
    /// Sweeps.
    pub repeats: u8,
    /// Linear gate.
    pub gate: Option<Seconds>,
    /// Harmonic windows at the lowest columns.
    pub lf_harmonics: LfHarmonics,
    /// Points per octave of the trace it makes.
    pub resolution: Resolution,
    /// Status.
    pub status: SweepStatus,
    /// A remote rig one of its inputs is on whose clocks did not hold through the run: they
    /// stopped allowing it after it started, so its phase and delay may be off. `None`: they
    /// held as far as they were measured, or every input is this rig's.
    pub clocks_lost: Option<RigId>,
    /// When it started.
    pub started_at: WallNs,
}

impl SweepRun {
    /// Total playing time: every sweep of every level with its silence.
    pub fn total(&self) -> Seconds {
        Seconds(
            self.levels.len() as f64
                * f64::from(self.repeats)
                * (self.sweep_duration.0 + self.post_roll.0),
        )
    }

    /// Still playing or analysing.
    pub fn active(&self) -> bool {
        matches!(
            self.status,
            SweepStatus::Playing { .. } | SweepStatus::Analysing
        )
    }
}

/// A distortion curve on the trace's grid (fundamental frequency per column).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistortionCurve {
    /// Level re the fundamental, dB; NaN where not measured.
    pub level_db: Vec<f32>,
    /// Noise in the same window re the fundamental, dB; NaN where not measured.
    pub floor_db: Vec<f32>,
}

impl DistortionCurve {
    /// What a sample resolves, dB: under 2^−24 of the fundamental (−144.5 dB, a 24-bit
    /// sample's step) a digital path's harmonics are the arithmetic's rounding, not its
    /// distortion. Rounded up to a tenth, so that "<" it is true of every value under it.
    pub const SAMPLE_LIMIT_DB: f64 = -144.4;

    /// Below this, dB re the fundamental, column `i` is not told from its noise: `margin`
    /// above its floor, and never under [`Self::SAMPLE_LIMIT_DB`]. A digital path has no
    /// noise: its floor is −∞, or the rounding residue in the gaps beside the harmonic, and
    /// neither says what the samples resolve.
    pub fn bound(&self, i: usize, margin: Db) -> f64 {
        let floor = self.floor_db.get(i).map_or(f64::NAN, |v| f64::from(*v));
        (floor + margin.0).max(Self::SAMPLE_LIMIT_DB)
    }

    /// Column `i` counts as distortion: measured and at least its [`Self::bound`].
    /// Otherwise it reads "<" that bound.
    pub fn valid(&self, i: usize, margin: Db) -> bool {
        self.level_db
            .get(i)
            .is_some_and(|l| l.is_finite() && f64::from(*l) >= self.bound(i, margin))
    }
}

/// An undriven input's crosstalk re the driven input's fundamental, on the trace's grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrosstalkCurve {
    /// The undriven input (zero-based, a remote input's channel id).
    pub input: u16,
    /// Its name at the run (`pupu in 6`).
    pub name: String,
    /// Its mic at the run, as `TraceMeta::mic` holds the measurement input's; `None` for an
    /// input without a mic, and when it was not recorded.
    pub mic: Option<MicState>,
    /// Its mic curve, as `TraceMeta::mic_curve` holds the measurement input's: the stored
    /// curve is as measured, the served one reads the correction lower, its floor alike.
    /// `None`: not corrected for this input's mic.
    pub mic_curve: Option<Box<TraceMicCurve>>,
    /// `level_db`: its response over the driven input's linear window re the driven
    /// fundamental; `floor_db`: its noise in the same window re the driven fundamental.
    pub curve: DistortionCurve,
}

/// One harmonic order's distortion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarmonicCurve {
    /// Order (2 = second harmonic).
    pub order: u8,
    /// Curve.
    pub curve: DistortionCurve,
}

/// The impulse response a stored trace keeps: a sweep's from the highest order's window to
/// the end of the linear window, decimated peak-preserving; a captured transfer trace's as
/// the IR pane drew it at capture ([`super::TransferIr`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceIr {
    /// Time of point 0 re the trace's `delay`: a sweep's arrival, a transfer capture's
    /// inserted delay.
    pub t0: Seconds,
    /// Point spacing.
    pub dt: Seconds,
    /// Signed value per point (a sweep's: the extreme of its decimation bucket), in the
    /// reference's level.
    pub linear: Vec<f32>,
    /// Hilbert envelope maximum per point, dB.
    pub etc_db: Vec<f32>,
}

impl TraceIr {
    /// Most points a stored impulse response holds (1.37 s at 48 kHz; it keeps a trace's data within one ctrl reply): a sweep's longer
    /// span is decimated to it, an imported file truncated.
    pub const MAX_POINTS: u32 = 1 << 16;
}

/// What the analysis found and used.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepInfo {
    /// Sample rate.
    pub sample_rate_hz: Hz,
    /// Rate constant L of the sweep: harmonic k's impulse sits at −L·ln k.
    pub rate: Seconds,
    /// Actual duration of each emitted sweep (from two octaves below the requested start).
    pub duration: Seconds,
    /// Sweeps averaged.
    pub repeats: u8,
    /// Arrival of the linear response re the reference (the trace's `delay`).
    pub arrival: Seconds,
    /// The reference's sweep re the emitted level (loopback gain).
    pub reference_level: Db,
    /// Harmonic window before `t_k`.
    pub window_pre: Seconds,
    /// Harmonic window after `t_k`.
    pub window_post: Seconds,
    /// Linear window before the arrival.
    pub gate_pre: Seconds,
    /// Linear window after the arrival.
    pub gate: Seconds,
    /// How far above its noise floor a distortion point must be to count.
    pub floor_margin: Db,
    /// A sample of any recorded input (reference, measurement, crosstalk) reached full scale.
    pub clipped: bool,
}

/// Distortion and impulse response of a sweep trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepData {
    /// H2 … H5.
    pub harmonics: Vec<HarmonicCurve>,
    /// Total harmonic distortion (power sum of the orders in band).
    pub thd: DistortionCurve,
    /// The reference input's own H2 … H5, separated against the emitted sweep as the
    /// measurement's are: the loopback path's distortion, which bounds what the measurement's
    /// harmonics can claim where the two paths share converters. `None` for a sweep imported
    /// from an export written without them.
    pub reference_harmonics: Option<Vec<HarmonicCurve>>,
    /// The stated undriven inputs' crosstalk, one curve each (empty for none).
    pub crosstalk: Vec<CrosstalkCurve>,
    /// Impulse response.
    pub ir: TraceIr,
    /// Analysis facts.
    pub info: SweepInfo,
    /// ISO 3382-1 room parameters of the impulse response; `None` for a sweep imported from
    /// an export written without them.
    pub room: Option<RoomAcoustics>,
    /// Where the curves have columns finer than their windows resolve; `None` for a sweep
    /// imported from an export written without them.
    pub unresolved: Option<SweepUnresolved>,
}

/// Where a sweep trace's columns are finer than its analysis windows resolve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepUnresolved {
    /// The response (magnitude, phase): cells of the linear window, set by the gate.
    pub response: Unresolved,
    /// The distortion curves, on the fundamental's axis: cells of the harmonic windows
    /// (the shared one, or with [`LfHarmonics::Fine`] each order's own where it serves).
    pub harmonics: Unresolved,
}

// ---------------------------------------------------------------------------------------
// Room acoustics (ISO 3382-1, docs/design/room-metrics.md)

/// Why a room parameter is not given.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoomRefusal {
    /// The band carries no decay (no energy, or none falling).
    NoDecay,
    /// The decay meets the noise too soon: the parameter needs `needed` of decay range.
    InsufficientRange {
        /// Decay range measured.
        range: Db,
        /// Decay range needed.
        needed: Db,
    },
    /// The decay is too short for the band's filter (bandwidth × decay time below 8).
    FilterLimited {
        /// Bandwidth × decay time found.
        bandwidth_decay: f64,
    },
}

/// A room parameter, or why it is not given.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoomValue {
    /// The parameter (unit: the field's).
    Value {
        /// Value.
        value: f64,
    },
    /// Not given.
    Refused {
        /// Why.
        reason: RoomRefusal,
    },
}

impl RoomValue {
    /// The value, if given.
    pub fn value(self) -> Option<f64> {
        match self {
            RoomValue::Value { value } => Some(value),
            RoomValue::Refused { .. } => None,
        }
    }
}

/// One band's room parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomBand {
    /// Mid-band frequency; `None` = broadband (the impulse response as captured).
    pub centre: Option<Hz>,
    /// The band's onset, re the arrival.
    pub onset: Seconds,
    /// Where its decay meets the noise (truncation point), re the arrival.
    pub truncation: Seconds,
    /// Depth of its decay curve at the truncation point; `None` without a decay.
    pub decay_range: Option<Db>,
    /// Early decay time, seconds.
    pub edt: RoomValue,
    /// T20, seconds.
    pub t20: RoomValue,
    /// T30, seconds.
    pub t30: RoomValue,
    /// Clarity C50, dB.
    pub c50: RoomValue,
    /// Clarity C80, dB.
    pub c80: RoomValue,
    /// Definition D50, ratio 0…1.
    pub d50: RoomValue,
    /// Curvature 100·(T30/T20 − 1), percent, when both are given.
    pub curvature: Option<f64>,
}

/// ISO 3382-1 room parameters of a sweep's impulse response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomAcoustics {
    /// The impulse response as captured (band: the sweep's).
    pub broadband: RoomBand,
    /// Octave bands 63 Hz … 8 kHz inside the sweep's range.
    pub octave: Vec<RoomBand>,
    /// One-third-octave bands 50 Hz … 10 kHz inside the sweep's range.
    pub third: Vec<RoomBand>,
    /// End of the impulse response analysed (the end of the silence after the sweep), re
    /// the arrival.
    pub span_end: Seconds,
}

impl RoomAcoustics {
    /// Curvature above which a decay is not straight, percent.
    pub const CURVATURE_LIMIT: f64 = 10.0;
}
