//! Checks and small helpers shared by the command handlers: limits, error builders, measurement and sweep validation.

use ac2_core::generator::GeneratorError;
use ac2_proto::grid::GridDef;
use ac2_proto::model::{
    DynamicsConfig, InputSetup, MeasConfig, MeasKind, MeasScope, Measurement, SpecAveraging,
    SpecResolution, SpectrumConfig, SweepConfig,
};
use ac2_proto::units::{EqSetId, MeasId, Rev, Seconds};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError};

use crate::conv;
use crate::jobs::{self, SmoothingChange};
use crate::util::{invalid, missing, perr, perr_detail};

use super::maths;

pub(super) const MAX_DELAY_S: f64 = 10.0;

/// Refuses a delay outside ±[`MAX_DELAY_S`] or not finite, whether typed or loaded from a
/// session: the aligner buffers the reference for the whole delay, and a larger one either
/// holds memory without bound or overflows the delay in samples.
pub(super) fn check_delay(what: &str, delay: Seconds) -> Result<(), ProtoError> {
    if delay.0.is_finite() && delay.0.abs() <= MAX_DELAY_S {
        Ok(())
    } else {
        Err(invalid(format!(
            "{what} must be finite and within ±{MAX_DELAY_S} s"
        )))
    }
}

/// A delay in samples at `fs`, fractions kept. Snapped to a millionth of a sample: a delay
/// given in seconds or built from fractional steps lands within float rounding of the value
/// meant, and a whole-sample delay must stay exactly whole (the engine then applies no phase
/// rotation at all). A millionth of a sample is 0.0002° at 20 kHz and 48 kHz.
pub(super) fn delay_samples(seconds: f64, fs: f64) -> f64 {
    (seconds * fs * 1e6).round() / 1e6
}
/// Largest difference between the fast and slow input mean squares a calibration accepts,
/// dB.
pub(super) const MAX_CAL_UNSETTLED_DB: f64 = 0.05;

/// Refuses a `delay.find` the finder could not run as asked: band edges or observation out
/// of range for `fs`. Sub-band observations are the operator's 2 / 4 / 8 s choice (D2).
pub(super) fn check_find(
    band: conv::FindBand,
    observation: Option<f64>,
    fs: f64,
) -> Result<(), ProtoError> {
    use ac2_core::delay::{Band, BandClass, FinderConfig};
    let inv = |m: String| Err(invalid(m));
    let core_band = match band {
        conv::FindBand::Auto => Band::FullRange,
        conv::FindBand::Band(b) => b,
    };
    let mut cfg = FinderConfig::new(fs, core_band);
    cfg.observation_s = observation;
    if let Err(e) = cfg.validate() {
        return inv(format!("delay finder: {e}"));
    }
    if let Some(s) = observation {
        if s > jobs::finder::MAX_OBSERVATION_S {
            return inv(format!(
                "observation {s} s is longer than {} s",
                jobs::finder::MAX_OBSERVATION_S
            ));
        }
        let sub = match band {
            conv::FindBand::Auto => false,
            conv::FindBand::Band(b) => b.class() == BandClass::Sub,
        };
        if sub && ![2.0, 4.0, 8.0].contains(&s) {
            return inv(format!(
                "sub-band observation must be 2, 4 or 8 s, not {s} s"
            ));
        }
    }
    Ok(())
}

/// `current` with `rows` replacing the rows of their channels, sorted by channel.
pub(super) fn upsert_inputs(current: &[InputSetup], rows: Vec<InputSetup>) -> Vec<InputSetup> {
    let mut out: Vec<InputSetup> = current
        .iter()
        .filter(|c| rows.iter().all(|r| r.channel != c.channel))
        .cloned()
        .collect();
    out.extend(rows);
    out.sort_by_key(|i| i.channel);
    out
}

/// A `meas.update` made on a configuration changed since: the client re-reads it rather
/// than overwrite the other edit.
pub(super) fn stale_meas(meas: MeasId, edit_rev: Rev) -> ProtoError {
    perr_detail(
        ErrorCode::Conflict,
        format!(
            "measurement {}'s configuration was changed since this edit was made (now at rev \
             {}); re-read it",
            meas.0, edit_rev.0
        ),
        ErrorDetail::StaleMeas { meas, edit_rev },
    )
}

/// A `meas.eq` `put` made on a set edited since: the client re-reads it rather than
/// overwrite the other edit.
pub(super) fn eq_conflict(name: &str, set: EqSetId, rev: u32) -> ProtoError {
    perr_detail(
        ErrorCode::Conflict,
        format!("{name} was edited since this edit was made (now at rev {rev}); re-read it"),
        ErrorDetail::EqConflict { set, rev },
    )
}

pub(super) fn not_found(meas: MeasId) -> ProtoError {
    missing(format!("no measurement {}", meas.0))
}

pub(super) fn lease_required() -> ProtoError {
    perr(
        ErrorCode::LeaseRequired,
        "this command needs the stimulus lease; the token is missing, stale or expired",
    )
}

pub(super) fn gen_err(e: GeneratorError) -> ProtoError {
    let code = match e {
        GeneratorError::WouldClip { .. } | GeneratorError::AboveCeiling { .. } => {
            ErrorCode::Refused
        }
        _ => ErrorCode::Invalid,
    };
    perr(code, e.to_string())
}

/// The name rule for a measurement name an operator gives (`meas.create`, `meas.update`).
/// A stored name is never held to it: a session or rig file kept from before still loads.
pub(crate) fn check_meas_name(c: &MeasConfig) -> Result<(), ProtoError> {
    ac2_traces::meta::check_name("measurement", &c.name, ac2_traces::meta::MAX_NAME)
        .map_err(invalid)
}

/// Checks a measurement configuration without a stream.
pub(crate) fn validate_meas(c: &MeasConfig) -> Result<(), ProtoError> {
    let inv = |m: &str| Err(invalid(m.to_owned()));
    if c.scope == MeasScope::Rig && !matches!(c.kind, MeasKind::Spl { .. }) {
        return inv("only an SPL meter can be the rig's");
    }
    if let Some(d) = c.kind.display()
        && !d.span_ok()
    {
        return inv(&format!(
            "spectrograph_span_s must be one of {:?}",
            ac2_proto::model::SpectrumDisplay::SPANS_S
        ));
    }
    match &c.kind {
        MeasKind::Transfer { config } => {
            if config.reference_input == config.measurement_input {
                return inv("reference and measurement must be different inputs");
            }
            if conv::tf_averaging(config.averaging).is_none() {
                return inv("invalid averaging");
            }
            if conv::depth(config.depth).is_none() {
                return inv("fast_lf max_settle_s must be a positive time");
            }
        }
        MeasKind::Spectrum { config } => {
            if let SpecResolution::Fixed { fft_len } = config.resolution
                && !SpectrumConfig::fft_len_ok(fft_len)
            {
                return inv(&format!(
                    "fft_len must be a power of two in {}..={}",
                    SpectrumConfig::MIN_FFT_LEN,
                    SpectrumConfig::MAX_FFT_LEN
                ));
            }
            if conv::spec_averaging(config.averaging).is_none() {
                return inv("invalid averaging");
            }
            if let SpecAveraging::Fifo { frames } = config.averaging {
                let values = config.resolution.fifo_values_per_frame();
                let most = SpecAveraging::MAX_SPECTRUM_FIFO_VALUES / values;
                if u64::from(frames) > most {
                    let what = match config.resolution {
                        SpecResolution::Fixed { fft_len } => format!("a {fft_len}-point spectrum"),
                        SpecResolution::Multi { .. } => "a multi-resolution spectrum".to_owned(),
                    };
                    return inv(&format!(
                        "{what} averages at most {most} FIFO frames \
                         (use exponential averaging for longer)"
                    ));
                }
            }
        }
        MeasKind::Rta { config } => {
            if !(config.f_lo.0.is_finite()
                && config.f_hi.0.is_finite()
                && config.f_lo.0 > 0.0
                && config.f_hi.0 > config.f_lo.0)
            {
                return inv("f_lo must be positive and below f_hi");
            }
            if conv::spec_averaging(config.averaging).is_none() {
                return inv("invalid averaging");
            }
            if let SpecAveraging::Fifo { frames } = config.averaging
                && frames > SpecAveraging::MAX_RTA_FIFO_FRAMES
            {
                return inv(&format!(
                    "an RTA averages at most {} FIFO frames (use exponential averaging for \
                     longer)",
                    SpecAveraging::MAX_RTA_FIFO_FRAMES
                ));
            }
        }
        MeasKind::Spl { config } => {
            config.check().map_err(invalid)?;
        }
        MeasKind::Math { config } => maths::validate(config)?,
        MeasKind::Sweep { config } => validate_sweep(config)?,
        MeasKind::Dynamics { config } => validate_dynamics(config)?,
        MeasKind::LevelSteps { config } => validate_level_steps(config)?,
    }
    super::meas_stimulus::check_static(c)
}

/// Checks of a level-steps measurement's settings that need no stream (each level against
/// the maximum, and the outputs against the stream, are checked at every run).
fn validate_level_steps(c: &ac2_proto::model::LevelStepsConfig) -> Result<(), ProtoError> {
    c.check_inputs().map_err(invalid)?;
    c.check_steps().map_err(invalid)?;
    if c.outputs.is_empty() {
        return Err(invalid("no output channels"));
    }
    for (i, o) in c.outputs.iter().enumerate() {
        if c.outputs[..i].contains(o) {
            return Err(invalid(format!("output {} listed twice", o + 1)));
        }
    }
    Ok(())
}

/// Checks of a dynamics measurement's settings that need no stream (the carrier's period
/// and the ceiling are checked at every run, at the stream's rate).
fn validate_dynamics(c: &DynamicsConfig) -> Result<(), ProtoError> {
    let inv = |m: String| Err(invalid(m));
    c.check_inputs().map_err(invalid)?;
    if c.outputs.is_empty() {
        return inv("no output channels".into());
    }
    for (i, o) in c.outputs.iter().enumerate() {
        if c.outputs[..i].contains(o) {
            return inv(format!("output {o} listed twice"));
        }
    }
    if !(c.carrier.0.is_finite() && c.carrier.0 >= ac2_core::dynamics::MIN_CARRIER_HZ) {
        return inv(format!(
            "the carrier must be at least {} Hz",
            ac2_core::dynamics::MIN_CARRIER_HZ
        ));
    }
    if !(c.pilot.0.is_finite() && c.pilot.0 <= 0.0) {
        return inv("the pilot must be a finite dBFS value ≤ 0".into());
    }
    let n = c.bursts.len();
    if !(1..=ac2_core::dynamics::MAX_LEVELS).contains(&n) {
        return inv(format!(
            "1 … {} burst levels",
            ac2_core::dynamics::MAX_LEVELS
        ));
    }
    if c.bursts
        .iter()
        .any(|b| !(b.0.is_finite() && b.0 <= 0.0 && b.0 > c.pilot.0))
    {
        return inv("every burst level must be a finite dBFS value ≤ 0, above the pilot".into());
    }
    let n = c.durations.len();
    if !(1..=ac2_core::dynamics::MAX_DURATIONS).contains(&n) {
        return inv(format!(
            "1 … {} burst lengths",
            ac2_core::dynamics::MAX_DURATIONS
        ));
    }
    let max = ac2_core::dynamics::MAX_BURST_SECONDS;
    if c.durations
        .iter()
        .any(|d| !(d.0.is_finite() && d.0 > 0.0 && d.0 <= max))
    {
        return inv(format!(
            "every burst lasts more than 0 s and at most {max} s"
        ));
    }
    // Checked again at every run, on the carrier as snapped to the stream's rate.
    let period_s = 1.0 / c.carrier.0;
    if let Some(d) = c
        .durations
        .iter()
        .find(|d| !ac2_core::dynamics::burst_long_enough(d.0, period_s))
    {
        return inv(ac2_core::dynamics::ProgrammeError::ShortBurst {
            duration_s: d.0,
            shortest_s: ac2_core::dynamics::shortest_burst_seconds(period_s),
            carrier_hz: c.carrier.0,
        }
        .to_string());
    }
    let (lo, hi) = (
        ac2_core::dynamics::REST_MIN_SECONDS,
        ac2_core::dynamics::REST_MAX_SECONDS,
    );
    if !(c.rest_max.0.is_finite() && (lo..=hi).contains(&c.rest_max.0)) {
        return inv(format!("the longest rest is {lo} … {hi} s"));
    }
    Ok(())
}

/// Checks of a sweep measurement's settings that need no stream (the stream's inputs,
/// outputs and rate, and the ceiling, are checked at every run).
fn validate_sweep(c: &SweepConfig) -> Result<(), ProtoError> {
    let inv = |m: String| Err(invalid(m));
    if let Err(e) = c.check_inputs() {
        return inv(e.to_string());
    }
    if c.outputs.is_empty() {
        return inv("no output channels".into());
    }
    for (i, o) in c.outputs.iter().enumerate() {
        if c.outputs[..i].contains(o) {
            return inv(format!("output {o} listed twice"));
        }
    }
    if !(1..=SweepConfig::MAX_REPEATS).contains(&c.repeats) {
        return inv(format!("repeats must be 1 … {}", SweepConfig::MAX_REPEATS));
    }
    if let Err(e) = c.check_levels() {
        return inv(e.to_string());
    }
    if let Some(i) = c.levels.iter().position(|l| l.0 > 0.0) {
        return inv(format!("level {}: a level must be ≤ 0 dBFS", i + 1));
    }
    if c.gate.is_some_and(|g| !(g.0.is_finite() && g.0 > 0.0)) {
        return inv("the gate must be a positive time".into());
    }
    if c.tail
        .is_some_and(|t| !(t.0.is_finite() && t.0 <= SweepConfig::MAX_TAIL.0))
    {
        return inv(format!(
            "the silence after each sweep is at most {} s",
            SweepConfig::MAX_TAIL.0
        ));
    }
    let s = c.sweep;
    let runs_up =
        s.start.0.is_finite() && s.end.0.is_finite() && s.start.0 > 0.0 && s.end.0 > s.start.0;
    let lasts = s.duration.0.is_finite() && s.duration.0 > 0.0;
    if !(runs_up && lasts) {
        return inv(
            "the sweep must run up from a positive start frequency, for a positive time".into(),
        );
    }
    Ok(())
}

/// The new configuration when `new` is `old` on the same input (an SPL meter): its
/// weightings and Leq windows change in place — the meter runs every weighting all along, so
/// its interval, its log and its windows carry on.
pub(super) fn spl_in_place(old: &MeasKind, new: &MeasKind) -> Option<ac2_proto::model::SplConfig> {
    match (old, new) {
        (MeasKind::Spl { config: a }, MeasKind::Spl { config: b }) if a.input == b.input => {
            Some(b.clone())
        }
        _ => None,
    }
}

/// Whether `new` is `old` with only how clients draw it changed (a spectrum or RTA
/// measurement's `display`, a transfer measurement's `peak`): nothing the daemon computes
/// depends on it, so the job, its averages and the config rev go on.
pub(super) fn display_only(old: &MeasKind, new: &MeasKind) -> bool {
    match (old, new) {
        (MeasKind::Spectrum { config: a }, MeasKind::Spectrum { config: b }) => {
            ac2_proto::model::SpectrumConfig {
                display: b.display,
                ..a.clone()
            } == *b
        }
        (MeasKind::Rta { config: a }, MeasKind::Rta { config: b }) => {
            ac2_proto::model::RtaConfig {
                display: b.display,
                ..a.clone()
            } == *b
        }
        (MeasKind::Transfer { config: a }, MeasKind::Transfer { config: b }) => {
            ac2_proto::model::TransferConfig {
                peak: b.peak,
                ..a.clone()
            } == *b
        }
        _ => false,
    }
}

/// The new smoothing when `new` is `old` with only the display smoothing changed (a
/// transfer or spectrum measurement); such an update is applied in place instead of
/// restarting the job.
pub(super) fn smoothing_only(old: &MeasKind, new: &MeasKind) -> Option<SmoothingChange> {
    match (old, new) {
        (MeasKind::Transfer { config: a }, MeasKind::Transfer { config: b })
            if ac2_proto::model::TransferConfig {
                smoothing: b.smoothing,
                peak: b.peak,
                ..a.clone()
            } == *b =>
        {
            Some(SmoothingChange::Transfer(b.smoothing))
        }
        (MeasKind::Spectrum { config: a }, MeasKind::Spectrum { config: b })
            if ac2_proto::model::SpectrumConfig {
                smoothing: b.smoothing,
                display: b.display,
                ..a.clone()
            } == *b =>
        {
            Some(SmoothingChange::Spectrum(b.smoothing))
        }
        (MeasKind::Math { config: a }, MeasKind::Math { config: b })
            if ac2_proto::model::MathConfig {
                smoothing: b.smoothing,
                ..a.clone()
            } == *b =>
        {
            Some(SmoothingChange::Transfer(b.smoothing))
        }
        _ => None,
    }
}

/// Refuses the job commands for a sweep measurement: it has no job, `sweep.run` plays it.
pub(super) fn not_a_sweep(m: &Measurement) -> Result<(), ProtoError> {
    if m.config.kind.is_job() {
        Ok(())
    } else {
        Err(invalid(format!(
            "{} is a sweep measurement: it has no job to start, stop or reset; \
             sweep.run plays it",
            m.config.name
        )))
    }
}

/// Grid of a transfer measurement; known without a stream.
pub(super) fn static_grid(kind: &MeasKind) -> Option<GridDef> {
    match kind {
        MeasKind::Transfer { config } => Some(GridDef::Log {
            ppo: config.grid().ppo,
            k_min: config.grid().k_min,
            k_max: config.grid().k_max,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use ac2_proto::model::{BandFraction, RtaConfig, SpectrumConfig};
    use ac2_proto::units::Seconds;

    use super::*;

    fn meas(kind: MeasKind) -> MeasConfig {
        MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "m".into(),
            kind,
            stimulus: None,
        }
    }

    #[test]
    fn spectrum_and_rta_averaging_is_bounded() {
        let spec = |fft_len, averaging| {
            validate_meas(&meas(MeasKind::Spectrum {
                config: SpectrumConfig {
                    resolution: SpecResolution::Fixed { fft_len },
                    averaging,
                    ..SpectrumConfig::on_input(0)
                },
            }))
        };
        let fifo = |frames| SpecAveraging::Fifo { frames };
        assert!(spec(65_536, fifo(511)).is_ok());
        assert!(spec(65_536, fifo(512)).is_err());
        assert!(spec(4096, fifo(8188)).is_ok());
        assert!(spec(4096, fifo(0)).is_err());
        let multi = |averaging| {
            validate_meas(&meas(MeasKind::Spectrum {
                config: SpectrumConfig {
                    resolution: SpecResolution::MULTI,
                    averaging,
                    ..SpectrumConfig::on_input(0)
                },
            }))
        };
        assert!(multi(fifo(128)).is_ok());
        assert!(multi(fifo(129)).is_err());
        let exp = |s| SpecAveraging::Exponential {
            time_constant: Seconds(s),
        };
        assert!(spec(65_536, exp(600.0)).is_ok());
        assert!(spec(65_536, exp(0.0)).is_err());
        let rta = |averaging| {
            validate_meas(&meas(MeasKind::Rta {
                config: RtaConfig {
                    averaging,
                    ..RtaConfig::on_input(0, BandFraction::Third)
                },
            }))
        };
        assert!(rta(fifo(SpecAveraging::MAX_RTA_FIFO_FRAMES)).is_ok());
        assert!(rta(fifo(SpecAveraging::MAX_RTA_FIFO_FRAMES + 1)).is_err());
        assert!(rta(exp(-1.0)).is_err());
    }
}
