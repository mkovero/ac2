//! Level-steps measurements (`docs/design/level-steps.md`): a sine stepped through a list of
//! levels at chosen frequencies, read at each step as the spectrum's harmonics plate reads
//! it: the gain of every measured input re the reference, THD and THD+N.

use serde::{Deserialize, Serialize};

use super::{FreqRange, SweepInputKind, input_words};
use crate::units::{ClientId, Db, Dbfs, Hz, LevelStepsId, MeasId, RigId, Seconds, TraceId, WallNs};

/// A level-steps measurement's settings: what each `level_steps.run` of it plays and reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsConfig {
    /// Reference input (the loopback), zero-based.
    pub reference_input: u16,
    /// Measured inputs, zero-based: 1 … [`LevelStepsConfig::MAX_INPUTS`], none twice, none
    /// the reference.
    pub measurement_inputs: Vec<u16>,
    /// Output channels carrying the sine (zero-based).
    pub outputs: Vec<u16>,
    /// Frequencies as typed, in play order: 1 … [`LevelStepsConfig::MAX_FREQS`]. Each run
    /// puts each on a bin of its analysis.
    pub frequencies: Vec<Hz>,
    /// Levels in play order, typed by the operator (no default):
    /// [`LevelStepsConfig::MIN_LEVELS`] … [`LevelStepsConfig::MAX_LEVELS`]. Every level at
    /// every frequency.
    pub levels: Vec<Dbfs>,
    /// Time read at each step.
    pub dwell: Seconds,
}

impl LevelStepsConfig {
    /// Most measured inputs of one run.
    pub const MAX_INPUTS: usize = 8;
    /// Most frequencies.
    pub const MAX_FREQS: usize = 8;
    /// Fewest levels: one level is a harmonics reading, not a series.
    pub const MIN_LEVELS: usize = 2;
    /// Most levels.
    pub const MAX_LEVELS: usize = 32;
    /// Shortest dwell, s.
    pub const DWELL_MIN: f64 = 0.5;
    /// Longest dwell, s.
    pub const DWELL_MAX: f64 = 30.0;
    /// Default dwell, s.
    pub const DEFAULT_DWELL: f64 = 2.0;

    /// The reference and measured inputs make a run: at least one measured input, at most
    /// [`LevelStepsConfig::MAX_INPUTS`], none twice and none the reference.
    pub fn check_inputs(&self) -> Result<(), String> {
        let m = &self.measurement_inputs;
        if m.is_empty() {
            return Err("a level-steps run needs at least one measured input".into());
        }
        if m.len() > Self::MAX_INPUTS {
            return Err(format!(
                "{} measured inputs: a level-steps run reads at most {}",
                m.len(),
                Self::MAX_INPUTS
            ));
        }
        for (i, x) in m.iter().enumerate() {
            if *x == self.reference_input {
                return Err(format!(
                    "{} is the reference: it cannot also be measured",
                    input_words(*x)
                ));
            }
            if m[..i].contains(x) {
                return Err(format!("measured {} is listed twice", input_words(*x)));
            }
        }
        Ok(())
    }

    /// The frequencies, levels and dwell make a programme: counts within their bounds,
    /// every value finite, frequencies positive and none twice, the dwell within its
    /// bounds. Whether a level may play is the maximum's to say at each run.
    pub fn check_steps(&self) -> Result<(), String> {
        let f = &self.frequencies;
        if f.is_empty() || f.len() > Self::MAX_FREQS {
            return Err(format!(
                "{} frequencies: a level-steps run plays 1 … {}",
                f.len(),
                Self::MAX_FREQS
            ));
        }
        for (i, x) in f.iter().enumerate() {
            if !(x.0.is_finite() && x.0 > 0.0) {
                return Err(format!("frequency {} is not a positive number", x.0));
            }
            if f[..i].contains(x) {
                return Err(format!("frequency {} Hz is listed twice", x.0));
            }
        }
        let l = &self.levels;
        if l.len() < Self::MIN_LEVELS || l.len() > Self::MAX_LEVELS {
            return Err(format!(
                "{} levels: a level-steps run plays {} … {}",
                l.len(),
                Self::MIN_LEVELS,
                Self::MAX_LEVELS
            ));
        }
        if let Some(x) = l.iter().find(|x| !x.0.is_finite()) {
            return Err(format!("level {} dBFS is not a number", x.0));
        }
        let d = self.dwell.0;
        if !(Self::DWELL_MIN..=Self::DWELL_MAX).contains(&d) {
            return Err(format!(
                "dwell {d} s: a step is read for {} … {} s",
                Self::DWELL_MIN,
                Self::DWELL_MAX
            ));
        }
        Ok(())
    }

    /// The loudest level: the one the maximum admits or refuses the run by.
    pub fn highest(&self) -> Option<Dbfs> {
        self.levels
            .iter()
            .copied()
            .reduce(|a, b| if b.0 > a.0 { b } else { a })
    }

    /// Steps of a run: every level at every frequency.
    pub fn steps(&self) -> usize {
        self.frequencies.len() * self.levels.len()
    }
}

/// Why a level-steps run ended before its last step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelStepsFailure {
    /// `gen.stop`, `gen.release` or a forced takeover stopped it.
    Stopped,
    /// The stimulus lease expired.
    LeaseExpired,
    /// The stream closed or reopened.
    StreamClosed,
    /// Audio was lost while reading a step (an xrun or overflow).
    Dropout,
    /// The reference input carries no sine: there is nothing to refer a gain to.
    NoReference,
    /// No measured input carried the sine at any step played: nothing was measured, and no
    /// trace is stored.
    NoStimulus,
}

/// Where a level-steps run is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LevelStepsStatus {
    /// Playing and reading step `step` (1-based) of `steps`.
    Playing {
        /// Step.
        step: u32,
        /// Steps in the run.
        steps: u32,
    },
    /// Stored as one trace holding every step.
    Done {
        /// The trace.
        trace: TraceId,
    },
    /// Ended before its last step. The steps already read are kept as an incomplete trace;
    /// `None` when no step was finished.
    Failed {
        /// Why.
        reason: LevelStepsFailure,
        /// Detail for the operator.
        msg: String,
        /// The incomplete trace.
        trace: Option<TraceId>,
    },
}

/// The latest level-steps run (`level_steps.run`), mirrored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsRun {
    /// Id.
    pub id: LevelStepsId,
    /// The level-steps measurement it runs.
    pub meas: MeasId,
    /// Client that started it.
    pub owner: ClientId,
    /// Name of the trace it makes.
    pub name: String,
    /// Reference input.
    pub reference_input: u16,
    /// Measured inputs.
    pub measurement_inputs: Vec<u16>,
    /// Outputs playing it.
    pub outputs: Vec<u16>,
    /// Frequencies played (each on a bin of the analysis), in play order.
    pub played: Vec<Hz>,
    /// Levels, in play order.
    pub levels: Vec<Dbfs>,
    /// Time read at each step.
    pub dwell: Seconds,
    /// Status.
    pub status: LevelStepsStatus,
    /// A remote rig one of its inputs is on whose clocks did not hold through the run: they
    /// stopped allowing it after it started, so its phase and delay may be off. `None`: they
    /// held as far as they were measured, or every input is this rig's.
    pub clocks_lost: Option<RigId>,
    /// When it started.
    pub started_at: WallNs,
}

impl LevelStepsRun {
    /// Still playing.
    pub fn active(&self) -> bool {
        matches!(self.status, LevelStepsStatus::Playing { .. })
    }
}

/// A distortion figure re the fundamental that may lie under its floor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StepLevel {
    /// Read.
    Db {
        /// dB re the fundamental.
        value: Db,
    },
    /// No harmonic stood above its floor: the figure is at most `bound`.
    BelowFloor {
        /// dB re the fundamental.
        bound: Db,
    },
    /// Not readable at this step.
    CantTell,
}

/// One step as played.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStep {
    /// Frequency played.
    pub freq: Hz,
    /// Level played.
    pub level: Dbfs,
}

/// One step's reading of one measured input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepRow {
    /// The reference input's fundamental.
    pub reference: Dbfs,
    /// The measured input's fundamental.
    pub measured: Dbfs,
    /// `measured − reference`.
    pub gain: Db,
    /// THD re the fundamental, from the harmonics read on the averaged spectrum.
    pub thd: StepLevel,
    /// THD+N re the fundamental, by sine fit.
    pub thd_n: StepLevel,
    /// A sample of the measured input reached full scale during the step.
    pub clipped: bool,
}

/// One measured input's rows, one per step in [`LevelStepsInfo::steps`] order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsInput {
    /// The input, zero-based.
    pub input: u16,
    /// Its name at the run (`MM1 34804`, `pupu in 5`).
    pub name: String,
    /// Its kind at the run.
    pub kind: SweepInputKind,
    /// Captured on another rig: its clock is not the output's, so the sine is not held on
    /// a bin of its analysis.
    pub remote: bool,
    /// Rows.
    pub rows: Vec<LevelStepRow>,
}

/// How a run read its steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsInfo {
    /// Sample rate.
    pub sample_rate_hz: Hz,
    /// FFT length of the analysis.
    pub fft: u32,
    /// Band THD and THD+N are summed over.
    pub band: FreqRange,
    /// Time read at each step.
    pub dwell: Seconds,
    /// Reference input.
    pub reference_input: u16,
    /// Steps the run was to play.
    pub planned: u32,
    /// Steps read, in play order.
    pub steps: Vec<LevelStep>,
}

/// A level-steps trace's table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelStepsData {
    /// How it was read.
    pub info: LevelStepsInfo,
    /// Per measured input.
    pub inputs: Vec<LevelStepsInput>,
}

impl LevelStepsData {
    /// The run stopped before its last step.
    pub fn incomplete(&self) -> bool {
        (self.info.steps.len() as u32) < self.info.planned
    }
}
