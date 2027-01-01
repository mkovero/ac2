//! Measurement configuration: kinds, transfer/spectrum/RTA/SPL/Leq settings, trace ownership, math, and the measurement entity.

use serde::{Deserialize, Serialize};

use super::{
    AverageMethod, BandFraction, DynamicsConfig, LevelStepsConfig, PeakMode, PeakWeighting,
    Smoothing, SmoothingFraction, SpecAveraging, SpecLevel, SpecResolution, SpectrumDisplay,
    SweepConfig, TfAveraging, TimeWeighting, TransferResolution, Weighting, Window,
};
use crate::grid::GridId;
use crate::topic::Stream;
use crate::units::{Db, DbSpl, Hz, MeasId, Rev, Seconds, TraceId};

/// Log-spaced column grid request (`k` indices on the base-2 grid around 1 kHz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogGridSpec {
    /// Points per octave.
    pub ppo: u32,
    /// First index.
    pub k_min: i32,
    /// Last index (inclusive).
    pub k_max: i32,
}

/// Dual-channel transfer function measurement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferConfig {
    /// Reference input channel (zero-based device channel).
    pub reference_input: u16,
    /// Measurement input channel.
    pub measurement_input: u16,
    /// Averaging.
    pub averaging: TfAveraging,
    /// The column grid ([`TransferConfig::grid`]), or the analysis's own bins over the 1/96
    /// grid; smoothing is a separate display edit.
    pub resolution: TransferResolution,
    /// Live smoothing, if any.
    pub smoothing: Option<Smoothing>,
    /// How deep the decimated stages average (decision M1).
    pub depth: DepthPolicy,
    /// Longest analysis window: how far down the columns are resolved.
    pub lf_window: LfWindow,
    /// What P draws over the live magnitude: the hold is the daemon's (`hold/<meas>/peak`),
    /// the tracking each client's.
    pub peak: PeakMode,
}

/// Averaging depth of the MTW ladder's decimated stages (decision M1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DepthPolicy {
    /// Every stage reaches the same effective-average count, so the coherence floor is the
    /// same at every frequency; low-frequency stages settle more slowly.
    EqualConfidence,
    /// No decimated stage averages over a longer span than `max_settle_s`; those stages
    /// hold fewer averages and show a higher coherence floor.
    FastLf {
        /// Longest averaging span of a decimated stage (> 0).
        max_settle_s: Seconds,
    },
}

/// Longest analysis window of a transfer measurement's MTW ladder. A window of `T` seconds
/// resolves `1/T` Hz, so the bottom octaves need a long one, and every independent
/// estimate there takes that long to arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LfWindow {
    /// About 1 s (the ~4 kHz stage): 1/48 octave is resolved from about 68 Hz.
    #[default]
    Standard,
    /// About 4 s (a further ~1 kHz stage below about 68 Hz): 1/48 octave is resolved from
    /// about 17 Hz, and those columns settle four times as slowly.
    Long,
}

/// Narrowband spectrum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpectrumConfig {
    /// Input channel.
    pub input: u16,
    /// One FFT, or the multi-resolution bands.
    pub resolution: SpecResolution,
    /// Window (of every band, multi-resolution).
    pub window: Window,
    /// Averaging (each multi-resolution band on its own frames: a FIFO of `n` frames spans
    /// `n` hops of that band; an exponential time constant is the same time in every band).
    pub averaging: SpecAveraging,
    /// Display smoothing (power, on a log-frequency kernel over the bins), if any. A
    /// smoothed bin no longer reads as tone level; frames say so (`SpecMeta.smoothing`).
    pub smoothing: Option<SmoothingFraction>,
    /// Tone level or power spectral density.
    pub level: SpecLevel,
    /// How clients draw it.
    pub display: SpectrumDisplay,
}

/// Fractional-octave RTA.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RtaConfig {
    /// Input channel.
    pub input: u16,
    /// Band fraction.
    pub fraction: BandFraction,
    /// The lowest band is the one this frequency lies in.
    pub f_lo: Hz,
    /// The highest band is the one this frequency lies in.
    pub f_hi: Hz,
    /// Frequency weighting.
    pub weighting: Weighting,
    /// Averaging.
    pub averaging: SpecAveraging,
    /// How clients draw it.
    pub display: SpectrumDisplay,
}

/// Sound level meter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplConfig {
    /// Input channel.
    pub input: u16,
    /// Frequency weighting.
    pub weighting: Weighting,
    /// Time weighting.
    pub time_weighting: TimeWeighting,
    /// Peak weighting.
    pub peak_weighting: PeakWeighting,
    /// Rolling Leq windows (`docs/design/leq.md`).
    pub leq: LeqConfig,
    /// Measuring-position correction: added to every level the meter reports once
    /// calibrated (the log keeps what was measured, with the correction in force). Not
    /// applied to the band meter, whose transfer is measured from the mic's own position.
    pub position: Option<PositionCorrection>,
    /// 1/3-octave band windows against per-band limits (`docs/design/band-leq.md`);
    /// `None`: off.
    pub bands: Option<Box<super::BandLeqConfig>>,
    /// Cue for the meter as a whole: the worst state of all its limits.
    pub cue: Option<Box<super::Cue>>,
}

/// The level difference from where the mic is to where a limit applies (the loudest
/// audience position, read from a mic at FOH), added to what the meter measures. The
/// energy levels (Leq, LAF…, LAFmax) and the peak levels (LCpeak, LZpeak) take separate
/// differences, as DIN 15905-5 has K1 and K2: a peak travels differently from the energy.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionCorrection {
    /// Added to the energy levels (dB).
    pub level: Db,
    /// Added to the peak levels (dB).
    pub peak: Db,
}

impl PositionCorrection {
    /// Largest correction either way, dB: a measuring position more than this far from
    /// where the limit applies is not that position.
    pub const MAX_DB: f64 = 30.0;

    /// Both differences the same.
    pub fn both(db: f64) -> Self {
        Self {
            level: Db(db),
            peak: Db(db),
        }
    }

    /// Whether both are finite and within ±[`Self::MAX_DB`].
    pub fn is_valid(&self) -> bool {
        [self.level.0, self.peak.0]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= Self::MAX_DB)
    }
}

/// What a peak limit is set on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeakQuantity {
    /// C-weighted peak (LCpeak).
    #[serde(rename = "lcpeak")]
    LcPeak,
    /// Highest A-weighted Fast level (LAFmax).
    #[serde(rename = "lafmax")]
    LafMax,
}

impl PeakQuantity {
    /// Both, in display order.
    pub const ALL: [PeakQuantity; 2] = [PeakQuantity::LcPeak, PeakQuantity::LafMax];
}

/// A limit on the highest LCpeak or LAFmax of any second: over as soon as one second
/// exceeds it (`docs/design/leq.md`, *Peak limits*).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeakLimit {
    /// Limit; judged only while the meter reads dB SPL.
    pub limit: DbSpl,
    /// "Near" within this much below the limit (≥ 0).
    pub warn_margin: Db,
    /// Cue sent when its state changes.
    pub cue: Option<Box<super::Cue>>,
}

/// The peak limits of an SPL meter.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeakLimits {
    /// On LCpeak.
    pub lcpeak: Option<PeakLimit>,
    /// On LAFmax.
    pub lafmax: Option<PeakLimit>,
}

impl PeakLimits {
    /// The limit on `q`.
    pub fn get(&self, q: PeakQuantity) -> Option<&PeakLimit> {
        match q {
            PeakQuantity::LcPeak => self.lcpeak.as_ref(),
            PeakQuantity::LafMax => self.lafmax.as_ref(),
        }
    }

    /// The limit on `q`, to change.
    pub fn get_mut(&mut self, q: PeakQuantity) -> &mut Option<PeakLimit> {
        match q {
            PeakQuantity::LcPeak => &mut self.lcpeak,
            PeakQuantity::LafMax => &mut self.lafmax,
        }
    }
}

/// One rolling Leq window of an SPL meter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqWindow {
    /// Length: whole seconds, 1 s … [`LeqWindow::MAX_SECONDS`].
    pub duration: Seconds,
    /// Frequency weighting.
    pub weighting: Weighting,
    /// Limit; judged only while the meter reads dB SPL (calibrated).
    pub limit: Option<DbSpl>,
    /// The window is "near" within this much below the limit (≥ 0).
    pub warn_margin: Db,
    /// Cue sent when its state changes.
    pub cue: Option<Box<super::Cue>>,
}

/// The Leq windows of an SPL meter and the horizon of their headroom figure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqConfig {
    /// Windows, in display order (at most [`LeqConfig::MAX_WINDOWS`]).
    pub windows: Vec<LeqWindow>,
    /// Headroom horizon: the steady level allowed over this much of the future
    /// (whole seconds, 1 s … 1 h).
    pub horizon: Seconds,
    /// Limits on the highest LCpeak and LAFmax.
    pub peaks: PeakLimits,
}

/// Judgement of a rolling Leq window against its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeqJudgement {
    /// The window has no limit.
    NoLimit,
    /// A limit is set but the meter reads dBFS: nothing is judged.
    NotCalibrated,
    /// A day and a night limit are set but which is in force cannot be told: the clock is
    /// not trusted ([`super::ClockTrust::Unknown`]), so the time of day is not known.
    /// Nothing is judged.
    CantTell,
    /// More than the warn margin below the limit (or nothing measured yet).
    Ok,
    /// Within the warn margin below the limit, or at it.
    Near,
    /// Above the limit.
    Over,
}

/// Informational presets of published limits, each on one or more windows and the peak
/// limits the rule sets. Not legal advice: each rule has more to it (measuring position,
/// duties);
/// `docs/design/leq.md` lists the sources and what is not covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeqPreset {
    /// DIN 15905-5: LAeq 30 min ≤ 99 dB, LCpeak ≤ 135 dB.
    Din15905,
    /// Swiss V-NISSG, first category: LAeq 60 min ≤ 93 dB, LAFmax ≤ 125 dB.
    Swiss93,
    /// Swiss V-NISSG, second category: LAeq 60 min ≤ 96 dB, LAFmax ≤ 125 dB.
    Swiss96,
    /// Swiss V-NISSG, third category: LAeq 60 min ≤ 100 dB, LAFmax ≤ 125 dB.
    Swiss100,
    /// WHO safe listening venues and events (2022): LAeq 15 min ≤ 100 dB.
    Who,
    /// France, Code de la santé publique art. R1336-1: LAeq 15 min ≤ 102 dB and
    /// LCeq 15 min ≤ 118 dB.
    France,
    /// France, art. R1336-1, events for children up to six: LAeq 15 min ≤ 94 dB and
    /// LCeq 15 min ≤ 104 dB.
    FranceChildren,
    /// Flanders, VLAREM II art. 6.7.3: LAeq 15 min ≤ 85 dB.
    Flanders85,
    /// Flanders, VLAREM II art. 5.32.2.2bis § 1: LAeq 15 min ≤ 95 dB.
    Flanders95,
    /// Flanders, VLAREM II art. 5.32.2.2bis § 2: LAeq 60 min ≤ 100 dB, LAeq 15 min shown.
    Flanders100,
    /// Brussels-Capital, son amplifié art. 3: LAeq 15 min ≤ 85 dB.
    Brussels85,
    /// Brussels-Capital, son amplifié art. 4: LAeq 15 min ≤ 95 dB and LCeq 15 min ≤ 110 dB.
    Brussels95,
    /// Brussels-Capital, son amplifié art. 5: LAeq 60 min ≤ 100 dB and LCeq 60 min ≤ 115 dB.
    Brussels100,
    /// Netherlands, fourth covenant (voluntary), art. 3.1.2: LAeq 15 min ≤ 103 dB.
    NetherlandsCovenant,
    /// Netherlands covenant art. 3.1.3 c, audiences of 16 and 17: LAeq 15 min ≤ 100 dB.
    NetherlandsCovenant16To17,
    /// Netherlands covenant art. 3.1.3 b, audiences of 14 and 15: LAeq 15 min ≤ 96 dB.
    NetherlandsCovenant14To15,
    /// Netherlands covenant art. 3.1.3 a, audiences up to 13: LAeq 15 min ≤ 91 dB.
    NetherlandsCovenantTo13,
    /// Finland, STM 545/2015 §12, against hearing damage: LAeq 4 h ≤ 100 dB, LAFmax ≤ 115
    /// dB, LCpeak ≤ 140 dB.
    Finland545,
}

/// What a measurement computes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeasKind {
    /// Transfer function (publishes `tf`, `ir`, `levels`).
    Transfer {
        /// Configuration.
        config: TransferConfig,
    },
    /// Spectrum (publishes `spec`, `levels`).
    Spectrum {
        /// Configuration.
        config: SpectrumConfig,
    },
    /// RTA (publishes `rta`, `levels`).
    Rta {
        /// Configuration.
        config: RtaConfig,
    },
    /// SPL meter (publishes `spl`, `levels`).
    Spl {
        /// Configuration.
        config: SplConfig,
    },
    /// Math trace: a result the daemon computes from named live measurements and stored
    /// traces, published as `tf`, `spec` or `rta` by its domain
    /// (`docs/design/math-traces.md`).
    Math {
        /// Configuration.
        config: MathConfig,
    },
    /// Sweep measurement: settings only. Nothing plays until `sweep.run` fires it (under the
    /// stimulus lease, armed, like firing); each run is stored as a sweep trace it owns
    /// (`docs/design/measurement-tree.md`).
    Sweep {
        /// Configuration.
        config: SweepConfig,
    },
    /// Dynamics measurement: settings only. Nothing plays until `dynamics.run` fires it
    /// (under the stimulus lease, armed, like a sweep); each run is stored as a dynamics
    /// trace it owns (`docs/design/dynamics.md`).
    Dynamics {
        /// Configuration.
        config: DynamicsConfig,
    },
    /// Level-steps measurement: settings only. Nothing plays until `level_steps.run` fires
    /// it (under the stimulus lease, armed, like a sweep); each run is stored as a
    /// level-steps trace it owns (`docs/design/level-steps.md`).
    LevelSteps {
        /// Configuration.
        config: LevelStepsConfig,
    },
}

impl MeasKind {
    /// Whether it is measured with the plain generator and so may keep a stimulus
    /// ([`MeasConfig::stimulus`]): a transfer, spectrum, RTA or SPL meter.
    pub fn takes_stimulus(&self) -> bool {
        match self {
            MeasKind::Transfer { .. }
            | MeasKind::Spectrum { .. }
            | MeasKind::Rta { .. }
            | MeasKind::Spl { .. } => true,
            MeasKind::Math { .. }
            | MeasKind::Sweep { .. }
            | MeasKind::Dynamics { .. }
            | MeasKind::LevelSteps { .. } => false,
        }
    }

    /// The stream that carries the measurement's curve or reading; `None` for a sweep
    /// measurement, whose results are stored traces, never a stream.
    pub fn stream(&self) -> Option<Stream> {
        match self {
            MeasKind::Transfer { .. } => Some(Stream::Tf),
            MeasKind::Spectrum { .. } => Some(Stream::Spec),
            MeasKind::Rta { .. } => Some(Stream::Rta),
            MeasKind::Spl { .. } => Some(Stream::Spl),
            MeasKind::Math { config } => Some(config.domain.stream()),
            MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. } => {
                None
            }
        }
    }

    /// Whether the measurement publishes a `tf` stream (a transfer function or transfer
    /// math), so it is drawn, captured and compared as a transfer function.
    pub fn publishes_tf(&self) -> bool {
        self.stream() == Some(Stream::Tf)
    }

    /// Whether the measurement is drawn on the spectrum pane: a spectrum, an RTA, or math
    /// on either.
    pub fn publishes_levels(&self) -> bool {
        matches!(self.stream(), Some(Stream::Spec | Stream::Rta))
    }

    /// How its curves are drawn, for a spectrum or RTA measurement (a math trace draws
    /// with its owner's).
    pub fn display(&self) -> Option<&SpectrumDisplay> {
        match self {
            MeasKind::Spectrum { config } => Some(&config.display),
            MeasKind::Rta { config } => Some(&config.display),
            _ => None,
        }
    }

    /// What P draws over its live curve, for the kinds that take a peak mode: a spectrum,
    /// an RTA or a transfer function (a math trace draws with its owner's).
    pub fn peak(&self) -> Option<PeakMode> {
        match self {
            MeasKind::Spectrum { config } => Some(config.display.peak),
            MeasKind::Rta { config } => Some(config.display.peak),
            MeasKind::Transfer { config } => Some(config.peak),
            _ => None,
        }
    }

    /// [`Self::peak`], to change.
    pub fn peak_mut(&mut self) -> Option<&mut PeakMode> {
        match self {
            MeasKind::Spectrum { config } => Some(&mut config.display.peak),
            MeasKind::Rta { config } => Some(&mut config.display.peak),
            MeasKind::Transfer { config } => Some(&mut config.peak),
            _ => None,
        }
    }

    /// [`Self::display`], to change.
    pub fn display_mut(&mut self) -> Option<&mut SpectrumDisplay> {
        match self {
            MeasKind::Spectrum { config } => Some(&mut config.display),
            MeasKind::Rta { config } => Some(&mut config.display),
            _ => None,
        }
    }

    /// Whether it runs as a job (`meas.start`): every kind but a run kind (sweep, dynamics,
    /// level steps), which plays only when its run fires it.
    pub fn is_job(&self) -> bool {
        !matches!(
            self,
            MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. }
        )
    }
}

/// Who a stored trace or a math trace belongs to: the measurement it is listed under, or
/// the imported group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TraceOwner {
    /// A measurement (never a math trace: math lives under a measurement).
    Meas {
        /// The measurement.
        meas: MeasId,
    },
    /// No measurement: imports, and the traces of a measurement deleted with them kept.
    Imported,
}

impl TraceOwner {
    /// The owning measurement, if any.
    pub fn meas(self) -> Option<MeasId> {
        match self {
            TraceOwner::Meas { meas } => Some(meas),
            TraceOwner::Imported => None,
        }
    }
}

/// What `meas.delete` does with the stored traces and math traces the measurement owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnedTraces {
    /// They stay, moved to [`TraceOwner::Imported`].
    Keep,
    /// They are deleted with it.
    Delete,
}

/// A math trace: an expression over operands of one domain, evaluated by the daemon
/// whenever it publishes, so every client shows the same result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MathConfig {
    /// The measurement it is listed under (the one selected when it was made); its
    /// captures are filed there too.
    pub owner: TraceOwner,
    /// What the operands are, and so what the result is and where it is drawn.
    pub domain: MathDomain,
    /// The expression.
    pub expr: MathExpr,
    /// Delay the phase of a transfer sum, difference or average is referred to.
    pub reference: MathReference,
    /// Display smoothing of the result (transfer and spectrum domains); the operands are
    /// combined unsmoothed.
    pub smoothing: Option<Smoothing>,
}

impl MathConfig {
    /// Fewest operands of an average, and fewest usable ones for it to show a value.
    pub const MIN_AVERAGE: usize = 2;
    /// Most operands of an average.
    pub const MAX_AVERAGE: usize = 64;

    /// `expr` in `domain` under `owner`, phase referred to the first operand, unsmoothed.
    pub fn of(owner: TraceOwner, domain: MathDomain, expr: MathExpr) -> Self {
        let first = expr
            .operands()
            .first()
            .copied()
            .unwrap_or(Operand::Meas { meas: MeasId(0) });
        Self {
            owner,
            domain,
            expr,
            reference: MathReference::Operand { operand: first },
            smoothing: None,
        }
    }

    /// The power average of `of` under `owner`: a spatial average of mic positions.
    pub fn power_average(owner: TraceOwner, domain: MathDomain, of: Vec<Operand>) -> Self {
        Self::of(
            owner,
            domain,
            MathExpr::Average {
                of,
                method: AverageMethod::Power,
            },
        )
    }
}

/// What a math trace's operands are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathDomain {
    /// Transfer functions (and sweep traces, their fundamental): magnitude and phase
    /// combine as complex values. Publishes `tf`.
    Transfer,
    /// Narrowband spectra on one bin grid: tone levels. Publishes `spec`.
    Spectrum,
    /// RTA bands on one band layout: band power. Publishes `rta`.
    Rta,
}

impl MathDomain {
    /// The stream a math trace of this domain publishes.
    pub fn stream(self) -> Stream {
        match self {
            MathDomain::Transfer => Stream::Tf,
            MathDomain::Spectrum => Stream::Spec,
            MathDomain::Rta => Stream::Rta,
        }
    }
}

/// A math trace's expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MathExpr {
    /// `a op b`.
    Binary {
        /// Left operand.
        a: Operand,
        /// Operator.
        op: MathOp,
        /// Right operand.
        b: Operand,
    },
    /// Average of [`MathConfig::MIN_AVERAGE`] … [`MathConfig::MAX_AVERAGE`] distinct
    /// operands.
    Average {
        /// Operands, in display order.
        of: Vec<Operand>,
        /// How they are combined (spectrum and RTA: power only).
        method: AverageMethod,
    },
    /// The delay and polarity that align `b` with `a` (or `a` with `b`) in `band`
    /// (`docs/design/alignment.md`), transfer only: the curve is their sum aligned so, the
    /// frame's [`crate::frame::MathState::align`] says what was found.
    Align {
        /// First system.
        a: Operand,
        /// Second system.
        b: Operand,
        /// Where the two overlap.
        band: super::AlignBand,
        /// Largest delay searched either way.
        max_delay: Seconds,
    },
}

impl MathExpr {
    /// Every operand, in expression order.
    pub fn operands(&self) -> Vec<Operand> {
        match self {
            MathExpr::Binary { a, b, .. } | MathExpr::Align { a, b, .. } => vec![*a, *b],
            MathExpr::Average { of, .. } => of.clone(),
        }
    }

    /// Whether `o` is one of the operands.
    pub fn names(&self, o: Operand) -> bool {
        self.operands().contains(&o)
    }
}

/// A math operator. Transfer functions combine as complex values (magnitude and phase
/// together); spectra and RTA bands as levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathOp {
    /// `A ÷ B`: A relative to B (transfer only).
    Divide,
    /// `A × B`: A cascaded with B (transfer only).
    Multiply,
    /// `A + B`: transfer: the complex sum (what A and B sum to acoustically); levels: the
    /// power sum.
    Add,
    /// `A − B`: transfer: the complex difference; levels: the level difference in dB.
    Subtract,
}

/// A math trace's operand: a live measurement or a stored trace, named by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operand {
    /// A live measurement's current result.
    Meas {
        /// The measurement.
        meas: MeasId,
    },
    /// A stored trace.
    Trace {
        /// The trace.
        trace: TraceId,
    },
    /// An EQ set of a measurement (`B` of a transfer `A × B` only): the set's response, or
    /// its change since what `A` is known to contain (`docs/design/eq-overlay.md`).
    Eq {
        /// The measurement holding the set.
        meas: MeasId,
        /// The set.
        set: crate::units::EqSetId,
    },
}

/// Delay the phase of a transfer sum, difference or average is referred to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MathReference {
    /// The delay one operand was measured with (a live operand's newest).
    Operand {
        /// That operand.
        operand: Operand,
    },
    /// An explicit delay.
    Fixed {
        /// Delay.
        delay: Seconds,
    },
}

/// What a math result's phase is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseBasis {
    /// Every operand shares one time base (one stream epoch): the phase keeps their
    /// relative arrival, referred to the delay the result states.
    SharedTimeBase,
    /// The operands share no time base (an import, another epoch): the phase combines each
    /// operand as aligned by its own delay; their relative arrival is unknown.
    OwnAlignments,
    /// The result has no phase (levels, an operand without phase, a power average across
    /// time bases).
    NoPhase,
}

/// Arguments of `meas.create` / `meas.update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasConfig {
    /// Display name.
    pub name: String,
    /// Analysis.
    pub kind: MeasKind,
    /// Whose it is: the working session's, or the rig's (SPL meters only).
    pub scope: MeasScope,
    /// The stimulus it is measured with, for the kinds measured with the plain generator
    /// ([`MeasKind::takes_stimulus`]): what its generator plays and on which outputs, at
    /// which trims; `None`: none set yet, and always for the kinds that play their own
    /// (sweep, dynamics) or none (math). Kept and checked by the daemon, which plays it
    /// once a client arms the measurement's generator.
    pub stimulus: Option<super::StimSpec>,
}

/// Whose a measurement is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasScope {
    /// The working session's: saved in session files, replaced by a load.
    #[default]
    Session,
    /// The rig's: kept in the daemon's rig settings, never in a session file; a load or a
    /// new session leaves it running.
    Rig,
}

/// The colour family a measurement's curves are drawn in, chosen by the operator in place
/// of the one its id gives. Families are the display theme's; the daemon only keeps the
/// choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ColourFamily {
    /// One of the theme's hues, `0 … HUES − 1`.
    Hue {
        /// Index of the hue.
        index: u8,
    },
    /// The neutral (grey) family imported traces take.
    Neutral,
}

impl ColourFamily {
    /// Hues a theme has (the families before neutral).
    pub const HUES: u8 = 8;

    /// Whether a hue index is one a theme has.
    pub fn is_valid(self) -> bool {
        match self {
            Self::Hue { index } => index < Self::HUES,
            Self::Neutral => true,
        }
    }
}

/// Measurement entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    /// Id.
    pub id: MeasId,
    /// Configuration.
    pub config: MeasConfig,
    /// Rev of the last commit that changed what its job computes from its configuration;
    /// frames whose `config_rev` stamp is ≥ this show it.
    pub config_rev: Rev,
    /// Rev of the last commit that created the measurement or changed its `config`: the
    /// token a `meas.update` names as its `base`, refused when the configuration changed
    /// since. Commits of the other fields (running, grid, colour, layout, offset, EQ sets)
    /// leave it, as a `meas.update` writes none of them.
    pub edit_rev: Rev,
    /// Rev of the last commit of this measurement, whatever changed: which of two copies
    /// of it (a reply, the mirror's) is the newer. Never a base.
    pub rev: Rev,
    /// Job running.
    pub running: bool,
    /// Grid of the measurement's main stream.
    pub grid_id: Option<GridId>,
    /// Colour family the operator chose (`meas.colour`); `None`: the one its id gives.
    /// Always `None` for a math trace, which takes its owner's.
    pub colour: Option<ColourFamily>,
    /// The panes a client shows while this measurement is selected (`meas.layout`);
    /// `None`: none of its own, a client keeps the panes it has.
    pub layout: Option<super::PaneLayout>,
    /// Display offset of its live curves (`meas.offset`), wherever they are drawn (in
    /// another measurement's panes too): display only, its frames carry the
    /// measured levels. At most [`Measurement::OFFSET_MAX_DB`] either way.
    pub offset: Db,
    /// Polarity of its live curve (`meas.polarity`), wherever it is drawn: display only,
    /// its frames carry the phase as measured. Normal on all but a transfer measurement.
    pub polarity: super::Polarity,
    /// The coherence under which the panes it leads leave a transfer curve's columns out
    /// (`meas.coherence_mask`): γ² strictly between 0 and 1, `None` for every column
    /// drawn. Display only. `None` on all but a transfer measurement.
    pub coherence_mask: Option<f64>,
    /// The curve whose measured delay the panes it leads refer every transfer curve's phase
    /// to (`meas.phase_reference`), a curve of this rig; `None`: the first curve with a
    /// shared time base. The curve may have been deleted since, which reads as `None`.
    /// `None` on all but a transfer measurement.
    pub phase_reference: Option<CurveRef>,
    /// Whether its live curves are drawn (`meas.visible`), on every client and in every pane:
    /// display only, the job runs on and its frames flow either way.
    pub visible: bool,
    /// EQ what-if sets (`meas.eq`), transfer and sweep measurements only.
    pub eq: Vec<super::EqSet>,
}

/// One curve of a rig, as a phase reference names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CurveRef {
    /// A measurement's live curve (a math trace's too).
    Live { meas: MeasId },
    /// A stored trace.
    Trace { trace: TraceId },
}

impl Measurement {
    /// The largest display offset either way: wider than any level axis, so an offset
    /// never takes a curve somewhere no axis reaches.
    pub const OFFSET_MAX_DB: f64 = 200.0;

    /// A display offset `meas.offset` takes: finite, within [`Self::OFFSET_MAX_DB`].
    pub fn offset_ok(offset: Db) -> bool {
        offset.0.is_finite() && offset.0.abs() <= Self::OFFSET_MAX_DB
    }

    /// A coherence mask `meas.coherence_mask` takes: γ² strictly between 0 and 1, since a
    /// mask at 0 leaves every column in and one at 1 leaves every column out.
    pub fn coherence_mask_ok(below: f64) -> bool {
        below > 0.0 && below < 1.0
    }
}
