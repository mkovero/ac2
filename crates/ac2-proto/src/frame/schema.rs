//! Frame kinds and the array descriptors of the payload.

use serde::{Deserialize, Serialize};

use crate::model::{LevelScale, SpecLevel};

/// Frame kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameKind {
    /// Transfer function.
    Tf,
    /// A transfer's bins of one analysis stage.
    Bins,
    /// Impulse response view.
    Ir,
    /// RTA.
    Rta,
    /// Spectrum.
    Spec,
    /// A hold over a live curve.
    Hold,
    /// SPL meter.
    Spl,
    /// Rolling Leq windows of an SPL meter.
    Leq,
    /// 1/3-octave band Leq of an SPL meter's band meter.
    BandLeq,
    /// Input meters.
    Levels,
    /// Input meters of the open stream.
    StreamLevels,
    /// Input meters of a device preview.
    PreviewLevels,
    /// A rig's own input meters with its timing mark, for another rig.
    SourceLevels,
    /// Goniometer points of the open stream's pairs.
    StreamGonio,
    /// Goniometer points of a device preview's pairs.
    PreviewGonio,
    /// Loopback timing.
    Timing,
    /// Keepalive.
    Ka,
}

/// Array name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrayName {
    /// TF magnitude.
    Mag,
    /// TF phase.
    Phase,
    /// TF coherence γ².
    Coh,
    /// An alignment's phase difference as measured.
    AlignPhaseBefore,
    /// An alignment's phase difference with its fit applied.
    AlignPhaseAfter,
    /// An alignment's summation as measured.
    AlignSumBefore,
    /// An alignment's summation with its fit applied.
    AlignSumAfter,
    /// An average's range across positions, lower edge.
    RangeLo,
    /// An average's range across positions, upper edge.
    RangeHi,
    /// The lowest γ² among an average's positions.
    RangeCoh,
    /// TF group delay.
    GroupDelay,
    /// The whole turns a TF's unwrapped phase gains from the column before.
    PhaseTurns,
    /// Validity bitmask.
    Validity,
    /// IR samples, linear.
    IrLinear,
    /// IR energy-time curve.
    IrEtc,
    /// Band / bin level.
    Level,
    /// Highest level a hold kept.
    HoldHi,
    /// Lowest level a hold kept.
    HoldLo,
    /// Input peak.
    Peak,
    /// Input RMS.
    Rms,
    /// Input clip flags.
    Clip,
    /// Leq of each window.
    Leq,
    /// Seconds of each window elapsed.
    Elapsed,
    /// Seconds of each window measured.
    Measured,
    /// Headroom: steady level allowed over the horizon (NaN: none).
    Allowed,
    /// Seconds to recover at the limit (NaN unless the window cannot recover within the
    /// horizon).
    Recover,
    /// Leq window state.
    LeqFlags,
    /// Leq a window ends at if the rest of it is silent (its Leq once full).
    Least,
    /// Seconds until a filling window on course spends its budget (NaN otherwise).
    OverIn,
    /// A band window's limit in force (NaN: none).
    Limit,
    /// The chosen ballistic's programme-meter reading per input.
    Ppm,
    /// True peak per input (BS.1770 Annex 2).
    TruePeak,
    /// Highest reading of the chosen ballistic since the last reset, per input.
    Max,
    /// Over events since the last reset, per input.
    Overs,
    /// Goniometer point x (`(r − l)/√2` after auto gain), every pair's points in turn.
    GonioX,
    /// Goniometer point y (`(l + r)/√2` after auto gain), every pair's points in turn.
    GonioY,
    /// Normalised zero-lag correlation per pair, −1 … 1; NaN while a side is under the gate.
    PairCorr,
    /// The side of each pair under the correlation gate: 0 none, 1 left, 2 right.
    PairQuiet,
    /// Momentary loudness per source.
    LufsM,
    /// Short-term loudness per source.
    LufsS,
    /// Highest momentary loudness per source since its reset.
    LufsMMax,
    /// Highest short-term loudness per source since its reset.
    LufsSMax,
    /// Integrated loudness per source; NaN until a block passes the absolute gate.
    LufsI,
    /// Loudness range per source; NaN until a short-term value passes its gate.
    Lra,
    /// Highest true peak of each source's channels since its reset.
    TpMax,
    /// Metered time per source since its reset.
    LoudS,
}

/// What an array has one element per, which sets its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayPer {
    /// Per column (the frame's `n`).
    Column,
    /// Per pair of the metadata's `pairs`.
    Pair,
    /// Per loudness source of the metadata's `sources`.
    Source,
}

impl ArrayName {
    /// What the array has one element per.
    pub fn per(self) -> ArrayPer {
        match self {
            Self::PairCorr | Self::PairQuiet => ArrayPer::Pair,
            Self::LufsM
            | Self::LufsS
            | Self::LufsMMax
            | Self::LufsSMax
            | Self::LufsI
            | Self::Lra
            | Self::TpMax
            | Self::LoudS => ArrayPer::Source,
            _ => ArrayPer::Column,
        }
    }
}

/// Array unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// dB (ratio).
    Db,
    /// dBFS.
    Dbfs,
    /// dB true peak (an inter-sample peak re full scale).
    Dbtp,
    /// dB SPL.
    DbSpl,
    /// dBFS per hertz (power spectral density).
    DbfsPerHz,
    /// dB SPL per hertz (power spectral density).
    DbSplPerHz,
    /// Degrees.
    Deg,
    /// γ², 0…1.
    Coherence,
    /// Linear, full scale = 1.
    FullScale,
    /// Seconds.
    Seconds,
    /// Bitmask (u32 elements).
    Bitmask,
    /// An event count (u32 elements).
    Count,
    /// Goniometer coordinate, −127 … 127 of the pair's auto gain (i8 elements).
    GonioUnit,
    /// Whole turns of 360° (i8 elements).
    Turns,
    /// Normalised correlation, −1 … 1.
    Correlation,
    /// A pair's side (u32 elements): 0 none, 1 left, 2 right.
    Side,
    /// LUFS (BS.1770 loudness re full scale).
    Lufs,
    /// LU (a loudness difference).
    Lu,
}

/// Element type of an array part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Elem {
    /// IEEE-754 binary32, little-endian.
    F32,
    /// Unsigned 32-bit, little-endian.
    U32,
    /// Hundredths of the unit, signed 16-bit, as neighbour differences in byte planes;
    /// degrees wrapped to [−180, 180). Levels, magnitudes and phase of the curves a display
    /// draws.
    I16,
    /// Ten-thousandths, unsigned 16-bit (0 … 10 000), as neighbour differences in byte
    /// planes. Coherence.
    U16,
    /// Block floating point: one exponent byte `e`, then signed 16-bit mantissas as
    /// neighbour differences in byte planes, value = mantissa · 2^e; within 1/32 765 of the
    /// array's peak. The linear IR.
    Bfp16,
    /// Signed 8-bit. The goniometer's quantised coordinates.
    I8,
    /// `i16` hundredths as offsets from the same column's `mag` code (wrapping), then as
    /// neighbour differences in byte planes. An average's range band: its edges sit a few dB
    /// from the curve, so the offsets are small where the absolute levels are not, and a
    /// column whose edges move with the curve keeps its offset.
    I16MagOffset,
    /// Hundredths, unsigned 8-bit (0 … 100) rounded down, 255 = NaN; as neighbour
    /// differences. The lowest γ² of an average's positions, which a display only compares
    /// with a coherence mask in hundredths.
    U8,
}

/// Describes one array part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrayDesc {
    /// Name.
    pub name: ArrayName,
    /// Unit.
    pub unit: Unit,
    /// Element type.
    pub elem: Elem,
    /// Elements: `n` for a column array, the metadata's pair or source count for a pair or
    /// source array ([`ArrayName::per`]).
    pub len: u32,
}

/// The descriptor of `name` in `unit`, its length to be set from its values.
pub(super) fn desc(name: ArrayName, unit: Unit) -> ArrayDesc {
    // The curves a display draws at frame rate go in 16 bits (precision budget in
    // `crate::packing`), the linear IR relative to its peak. So do the programme meters'
    // levels and loudness: a bar or readout shows 0.1 dB, and in 16 bits a frame goes as
    // small differences from the one before, where an f32 reading costs its four bytes in
    // every frame. Leq windows are summed further, correlation and metered time are not in
    // dB, and they stay f32.
    let elem = match (name, unit) {
        (_, Unit::Bitmask | Unit::Count | Unit::Side) => Elem::U32,
        (_, Unit::GonioUnit | Unit::Turns) => Elem::I8,
        (
            ArrayName::Mag
            | ArrayName::Phase
            | ArrayName::Level
            | ArrayName::HoldHi
            | ArrayName::HoldLo
            | ArrayName::IrEtc
            | ArrayName::AlignPhaseBefore
            | ArrayName::AlignPhaseAfter
            | ArrayName::AlignSumBefore
            | ArrayName::AlignSumAfter
            | ArrayName::Peak
            | ArrayName::Rms
            | ArrayName::Ppm
            | ArrayName::TruePeak
            | ArrayName::Max
            | ArrayName::LufsM
            | ArrayName::LufsS
            | ArrayName::LufsMMax
            | ArrayName::LufsSMax
            | ArrayName::LufsI
            | ArrayName::Lra
            | ArrayName::TpMax,
            _,
        ) => Elem::I16,
        (ArrayName::RangeLo | ArrayName::RangeHi, _) => Elem::I16MagOffset,
        (ArrayName::Coh, _) => Elem::U16,
        (ArrayName::RangeCoh, _) => Elem::U8,
        (ArrayName::IrLinear, _) => Elem::Bfp16,
        _ => Elem::F32,
    };
    ArrayDesc {
        name,
        unit,
        elem,
        len: 0,
    }
}

pub(super) fn level_unit(scale: LevelScale) -> Unit {
    match scale {
        LevelScale::Dbfs => Unit::Dbfs,
        LevelScale::DbSpl => Unit::DbSpl,
    }
}

pub(super) fn spec_unit(scale: LevelScale, level: SpecLevel) -> Unit {
    match (scale, level) {
        (_, SpecLevel::Tone) => level_unit(scale),
        (LevelScale::Dbfs, SpecLevel::Density) => Unit::DbfsPerHz,
        (LevelScale::DbSpl, SpecLevel::Density) => Unit::DbSplPerHz,
    }
}
