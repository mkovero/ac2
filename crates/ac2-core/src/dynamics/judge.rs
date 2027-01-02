//! What one input's step rows say taken together: whether each step left the processor where
//! it found it, whether each level reduced its gain, and the largest gain reduction reached
//! (`docs/design/dynamics.md`, "Baseline check").

use super::Time;

/// The residual a rest that ends when the gain moves under `FLAT_DB` over
/// `FLAT_WINDOW_SECONDS` leaves on an exponential-in-dB tail, per second of the tail's
/// time constant.
pub const RESIDUAL_DB_PER_S: f64 = 0.05;
/// Above twice the expected residual plus this, a step's baseline moved.
pub const MOVED_MARGIN_DB: f64 = 0.1;
/// Gain reduction from which recovery to 0.5 dB gives the tail's time constant: nearer
/// 0.5 dB the logarithm goes to zero.
pub const TAIL_MIN_GR_DB: f64 = 1.0;
/// From this much gain above the baseline at a rest's end on, dB, no gain reduction is
/// claimed: the least a level is said to reduce its gain by. A processor that reduces gain
/// comes back to its baseline from below. An output above it may still ring with the burst, and
/// what rings on had not built up during the burst either: that shortfall would read as gain
/// reduction.
pub const RINGING_DB: f64 = 1.0;

/// What is judged of a step as every input has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JudgedStep {
    /// Burst level, dBFS.
    pub level_dbfs: f64,
    /// Burst length, s.
    pub burst_s: f64,
    /// The rest after it recovered (else it ended at the longest rest).
    pub recovered: bool,
}

/// What is judged of a step's row: the fields of [`super::StepRow`] of the same names.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs)]
pub struct JudgedRow {
    pub gr_end: Option<f64>,
    pub gr_settled: Option<f64>,
    pub attack_tau: Time,
    pub attack_2db: Time,
    pub settle_0_5db: Time,
    pub release_tau: Time,
    pub recovery_2db: Time,
    pub recovery_0_5db: Time,
    pub drift: Option<f64>,
}

/// Where a step's rest left the processor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Baseline {
    /// Within what its release leaves.
    Steady,
    /// Moved by this drift, dB.
    Moved(f64),
    /// The rest reached its longest without recovering from the burst's gain reduction.
    NotRecovered,
    /// No time constant at the level to judge by, or no signal at the rest's end.
    CantTell,
}

/// What a level's steps say of the processor's gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelSays {
    /// No step of it held a signal at its burst's end.
    NoSignal,
    /// Nothing in any of its steps times a gain reduction.
    CantTell,
    /// No step of it has an attack.
    NoGainReduction,
    /// A step of it has an attack.
    GainReduction,
}

/// The gain reduction of an input over every level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reduction {
    /// No level reduces gain.
    None,
    /// The path may still ring at a rest's end, this many dB above its baseline
    /// ([`RINGING_DB`] or more): no level's gain reduction can be told from its slow build-up.
    Ringing(f64),
    /// The largest reached.
    Reached {
        /// Gain reduction, dB.
        gr_db: f64,
        /// The level it was reached at, dBFS.
        level_dbfs: f64,
        /// A settled gain reduction; else no level that reduces gain has one, and this is the
        /// largest at a burst's end.
        settled: bool,
    },
}

/// One input's rows judged.
#[derive(Debug, Clone, PartialEq)]
pub struct Judgement {
    /// Per step: its baseline, and whether it compares with no other run's step: it moved, or
    /// the step before it did, so it started from the moved baseline.
    pub steps: Vec<(Baseline, bool)>,
    /// Every level played, dBFS, once each, the quietest first.
    pub levels: Vec<(f64, LevelSays)>,
    /// Over every level.
    pub reduction: Reduction,
}

/// Judges one input's rows (`rows[k]` is step `k` of `steps`).
pub fn judge(steps: &[JudgedStep], rows: &[JudgedRow]) -> Judgement {
    let base = baselines(steps, rows);
    let flags = flagged(&base);
    let (levels, reduction) = reduction(steps, rows);
    Judgement {
        steps: base.into_iter().zip(flags).collect(),
        levels,
        reduction,
    }
}

/// The tail time constant of each step's level: the longest of every step's release τ and
/// recovery-to-0.5 dB over `ln(GR end / 0.5 dB)` at that level.
fn tail_taus(steps: &[JudgedStep], rows: &[JudgedRow]) -> Vec<Option<f64>> {
    let at_level = |l: f64| {
        steps
            .iter()
            .zip(rows)
            .filter(|(s, _)| (s.level_dbfs - l).abs() < 1e-9)
            .flat_map(|(_, r)| {
                let release = match r.release_tau {
                    Time::Seconds(t) => Some(t),
                    _ => None,
                };
                let recovery = match r.recovery_0_5db {
                    Time::Seconds(t) => r
                        .gr_end
                        .filter(|g| *g >= TAIL_MIN_GR_DB)
                        .map(|g| t / (g / 0.5).ln()),
                    _ => None,
                };
                [release, recovery]
            })
            .flatten()
            .reduce(f64::max)
    };
    steps.iter().map(|s| at_level(s.level_dbfs)).collect()
}

/// Each step's baseline check.
fn baselines(steps: &[JudgedStep], rows: &[JudgedRow]) -> Vec<Baseline> {
    let taus = tail_taus(steps, rows);
    steps
        .iter()
        .zip(rows)
        .zip(taus)
        .map(|((s, r), tau)| {
            let Some(drift) = r.drift else {
                return Baseline::CantTell;
            };
            // A burst that took no gain away left nothing to recover from: its rest ran to the
            // longest because the readings never stood still, not because the gain was away.
            if !s.recovered && r.release_tau != Time::NoGainReduction {
                return Baseline::NotRecovered;
            }
            let Some(tau) = tau else {
                return Baseline::CantTell;
            };
            let limit = 2.0 * RESIDUAL_DB_PER_S * tau + MOVED_MARGIN_DB;
            if drift.abs() > limit {
                Baseline::Moved(drift)
            } else {
                Baseline::Steady
            }
        })
        .collect()
}

/// [`Judgement::steps`]' flags.
fn flagged(b: &[Baseline]) -> Vec<bool> {
    let moved = |b: &Baseline| matches!(b, Baseline::Moved(_));
    (0..b.len())
        .map(|i| moved(&b[i]) || (i > 0 && moved(&b[i - 1])))
        .collect()
}

/// Whether nothing in the step times a gain reduction: its attack never settled, and after the
/// burst no gain was seen to come back. An output that only builds up more slowly than the
/// burst lasts reads so too: at the burst's end it is short of its level, and from the first
/// period after it above it. A gain still [`RINGING_DB`] or more below its baseline at the rest's
/// end is a slow processor's on its way back, which no such output leaves.
fn untimed(r: &JudgedRow) -> bool {
    use Time::{CantTell, NoGainReduction, WithinPeriod};
    [r.attack_tau, r.attack_2db, r.settle_0_5db]
        .iter()
        .all(|t| *t == CantTell)
        && [r.release_tau, r.recovery_2db, r.recovery_0_5db]
            .iter()
            .all(|t| matches!(t, CantTell | WithinPeriod | NoGainReduction))
        && r.drift.is_none_or(|d| d > -RINGING_DB)
}

/// The median; the mean of the middle two of an even count.
fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    (n > 0).then(|| f64::midpoint(v[(n - 1) / 2], v[n / 2]))
}

/// The median drift after the longer half of one level's bursts, from (burst length, drift). A
/// path rings the more the longer it was driven, so the short bursts would hide it; the median,
/// since noise lifts single readings.
fn long_burst_drift(mut v: Vec<(f64, f64)>) -> Option<f64> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    median(v[v.len() / 2..].iter().map(|x| x.1).collect())
}

/// What each level says, and the gain reduction over all of them. A level counts as reducing
/// gain when any of its steps has an attack; levels where nothing is timed ([`untimed`]) are
/// "can't tell", as is every level of a path that may still ring at a rest's end
/// ([`RINGING_DB`]): how a path rings does not depend on the level. That is read from each
/// level's longer bursts ([`long_burst_drift`]).
fn reduction(steps: &[JudgedStep], rows: &[JudgedRow]) -> (Vec<(f64, LevelSays)>, Reduction) {
    let mut levels: Vec<f64> = steps.iter().map(|s| s.level_dbfs).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup();
    let at = |l: f64| {
        rows.iter()
            .zip(steps)
            .filter(move |(_, s)| s.level_dbfs == l)
    };
    let says = |l: f64| {
        if at(l).all(|(r, _)| r.gr_end.is_none()) {
            LevelSays::NoSignal
        } else if at(l).all(|(r, _)| untimed(r)) {
            LevelSays::CantTell
        } else if at(l).any(|(r, _)| r.gr_end.is_some() && r.attack_tau != Time::NoGainReduction) {
            LevelSays::GainReduction
        } else {
            LevelSays::NoGainReduction
        }
    };
    let levels: Vec<(f64, LevelSays)> = levels.into_iter().map(|l| (l, says(l))).collect();
    let reducing = || {
        levels
            .iter()
            .filter(|(_, s)| *s == LevelSays::GainReduction)
            .map(|(l, _)| *l)
    };
    let largest = |f: fn(&JudgedRow) -> Option<f64>| {
        reducing()
            .flat_map(|l| at(l).filter_map(move |(r, _)| Some((f(r)?, l))))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let above = levels
        .iter()
        .filter_map(|(l, _)| {
            long_burst_drift(
                at(*l)
                    .filter_map(|(r, s)| Some((s.burst_s, r.drift?)))
                    .collect(),
            )
        })
        .fold(0.0, f64::max);
    let settled = largest(|r| r.gr_settled);
    let reduction = match settled.or_else(|| largest(|r| r.gr_end)) {
        None => Reduction::None,
        Some(_) if above >= RINGING_DB => Reduction::Ringing(above),
        Some((gr_db, level_dbfs)) => Reduction::Reached {
            gr_db,
            level_dbfs,
            settled: settled.is_some(),
        },
    };
    (levels, reduction)
}

#[cfg(test)]
mod tests;
