//! The generator's sine read from a spectrum: harmonics from the averaged spectrum, THD+N
//! from a sine fit of the input (`docs/design/thdn-off-bin.md`).

use serde::{Deserialize, Serialize};

use crate::model::FreqRange;
use crate::units::{Db, Hz};

/// The generator's sine in a spectrum. The harmonics are read from the averaged power
/// spectrum at full resolution (before display smoothing), each tone as the power in its
/// window's main lobe; THD+N from a fit of the sine to the input's own samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecHarmonics {
    /// The generator's frequency.
    pub f0: Hz,
    /// `f0` is a bin centre of the FFT that was read: the window leaks nothing and the
    /// harmonic reading is exact with any window.
    pub on_bin: bool,
    /// The band THD and THD+N are read in: 20 Hz to the lower of 20 kHz and fs/2.
    pub band: FreqRange,
    /// What the spectrum says about the sine's harmonics.
    pub reading: HarmonicReading,
    /// THD+N by sine fit; readable or not independently of `reading`.
    pub thd_n: ThdnReading,
    /// A main lobe of the sine or of a resolved harmonic is kept out of the live frame's
    /// smoothing. Not when the sine is so low for its FFT that its lobe would reach below
    /// DC: it is then smoothed with the floor.
    pub lobe_kept: bool,
    /// The tones drawn at no level of theirs on a tone-level frame: the tone's display column
    /// measured more than 1 dB above it, or it was not read because another tone stands there,
    /// and the column shows what was measured. Empty on a density.
    pub louder: Vec<LouderBin>,
}

/// What was measured above a tone of the sine in the display column it falls in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LouderBin {
    /// The tone's order (1: the fundamental).
    pub order: u8,
    /// The highest bin of the column; the column itself of a multi-resolution spectrum, which
    /// has no bins.
    pub at: FreqRange,
}

/// Why a spectrum reads no sine although sines fire: told beside an absent
/// [`SpecHarmonics`], so a plate can say which sine is missing rather than that none plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoTone {
    /// Several sines fire and none is the spectrum's own or on the loopback: which of them
    /// reaches its input is not known, and harmonics read against the wrong one are false.
    SeveralTones,
}

/// The lowest ratio a harmonic reading carries, dB. A ratio is a quotient of f64 powers,
/// whose rounding alone lies near −320 dB re the larger, so only a power of exactly zero
/// (digital silence around the sine) is lower: it is sent as this, never as −∞.
pub const HARMONIC_DB_MIN: f64 = -400.0;

/// A spectrum's reading of the sine's harmonics, or why it has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HarmonicReading {
    /// The harmonics were read.
    Read {
        /// Level of the fundamental in the frame's `scale` (dBFS or dB SPL), as the
        /// spectrum shows a tone at `f0` in tone-level mode: calibration and mic curve
        /// applied.
        fundamental: f64,
        /// Harmonics 2, 3, … in order, as far as their lobes lie below fs/2 (at most the
        /// 10th), in the band or not.
        harmonics: Vec<HarmonicLevel>,
        /// Total harmonic distortion in `band`: the power of the resolved harmonics there
        /// re the fundamental. `None` when it is not told from the noise: all the harmonics
        /// there together less than 6 dB above their floors, or under what a sample
        /// resolves. Then only `thd_bound` says anything. Neither is given where a harmonic with
        /// `other_tone` would move the figure by more than 0.1 dB.
        thd: Option<Db>,
        /// Upper limit of the distortion in `band`: every harmonic listed there, each at
        /// the larger of its level and its floor, re the fundamental; without `thd`, not
        /// below what a sample resolves (−144.4 dB). `None` when no harmonic lies in the band.
        thd_bound: Option<Db>,
    },
    /// The averaged spectrum still holds frames from before the sine last changed.
    Settling,
    /// The spectrum cannot be read for this sine.
    Unreadable {
        /// Why.
        reason: HarmonicUnreadable,
    },
}

/// Why a spectrum has no reading for the sine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarmonicUnreadable {
    /// A rectangular window reads a sine only on a bin: between bins its leakage covers
    /// every harmonic.
    RectangularOffBin,
    /// The frequency is too low for this FFT length: the lobes of DC, the sine and its
    /// harmonics leave no bins between them.
    TooLow,
    /// The sine's own lobe reaches fs/2.
    OutOfBand,
    /// No sine stands out of the noise at its frequency (its lobe holds less than 6 dB more
    /// than the noise around it would put there), or there is digital silence: nothing to refer
    /// harmonics to.
    NoFundamental,
    /// The sine's lobe is not one tone's at its frequency: another tone stands in or beside
    /// it, or the sine itself moves or is off its frequency. What it holds is no level of the
    /// sine.
    OtherTone,
}

/// One harmonic of the sine, re the fundamental; neither ratio is below
/// [`HARMONIC_DB_MIN`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarmonicLevel {
    /// Order k: the harmonic at k·`f0`.
    pub order: u8,
    /// Its level re the fundamental (dBc). When not `resolved` this is the floor's: the
    /// harmonic is below it, by how much is not known.
    pub level: Db,
    /// What its lobe would hold with no harmonic there (the noise or the fundamental's
    /// skirt around it), re the fundamental.
    pub floor: Db,
    /// `level` stands at least 6 dB above `floor`, and is the harmonic's own.
    pub resolved: bool,
    /// The lobe is not one tone's at the harmonic's frequency: another tone stands in or beside
    /// it. `level` is all it holds and no level of the harmonic, which is not `resolved`.
    pub other_tone: bool,
}

/// THD+N by sine fit, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ThdnReading {
    /// The fitted sine passed every gate.
    Read {
        /// Everything in `band` but the fitted sine and DC, re the sine; with a mic curve
        /// each frequency weighed as the spectrum's is. Not below [`HARMONIC_DB_MIN`].
        ratio: Db,
        /// The sine's frequency as fitted, in the input's clock.
        f_fit: Hz,
        /// The Cramér–Rao spread of `f_fit` (one σ) at the residual measured.
        f_fit_sigma: Hz,
        /// The share of the residual within ±4 bins of the sine (0…1): wander and
        /// modulation of the sine itself rather than distortion or broadband noise.
        close_in: f64,
    },
    /// No reading this frame.
    Unreadable {
        /// Why.
        reason: ThdnUnreadable,
    },
}

/// Why there is no THD+N.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ThdnUnreadable {
    /// A sine was fitted but did not hold still between fits.
    NotSteady {
        /// Where the latest fit found it.
        f_fit: Hz,
        /// How it moved.
        why: Unsteady,
    },
    /// A steady sine, further from the generator's frequency than two clocks' tolerance.
    OffNominal {
        /// Where it was found.
        f_fit: Hz,
    },
    /// Since the sine last changed too little has arrived for a fit of the new one alone.
    Settling,
    /// No sine near the generator's frequency on this input.
    NoSine,
    /// Fewer than 8 cycles of the sine fit in the FFT length.
    TooFewCycles,
    /// The sine lies outside the band, or too near fs/2 to fit.
    OutOfBand,
    /// A sine was fitted, but another tone in or beside its lobe or a harmonic's makes up
    /// enough of the residual to move the figure by more than 0.1 dB.
    OtherTone,
}

/// How a fitted sine moved between fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unsteady {
    /// Its frequency moved beyond its prediction and spread.
    FrequencyMoving,
    /// Its level moved beyond its spread.
    LevelMoving,
    /// Its frequency changes faster than any clock drifts.
    Sweeping,
}
