//! A live measurement's stimulus (`MeasConfig::stimulus`): kept and checked, never played.
//! A client arms it with `gen.arm`, where the generator checks it again against the stream
//! and the max level in force then.

use ac2_proto::ProtoError;
use ac2_proto::model::{MeasConfig, NoiseColour, StimSignal, StimSpec, output_source_name};

use super::Control;
use crate::conv;
use crate::util::{invalid, refused};

/// What needs no stream: a stimulus only on a kind measured with the plain generator, a
/// finite level at most full scale, outputs listed once each, each trim finite and at most
/// 0 dB (the level is the loudest any output gets, so admitting the level admits every
/// route), a period the generator builds.
pub(super) fn check_static(c: &MeasConfig) -> Result<(), ProtoError> {
    let Some(s) = &c.stimulus else {
        return Ok(());
    };
    if !c.kind.takes_stimulus() {
        return Err(invalid(
            "only a transfer, spectrum, RTA or SPL measurement keeps a stimulus: a sweep or \
             dynamics measurement plays its own, a math trace none",
        ));
    }
    let level = s.signal.level().0;
    if !(level.is_finite() && level <= 0.0) {
        return Err(invalid(
            "the stimulus level must be a finite dBFS value ≤ 0",
        ));
    }
    if s.routes.is_empty() {
        return Err(invalid("the stimulus has no output channels"));
    }
    for (i, r) in s.routes.iter().enumerate() {
        if s.routes[..i].iter().any(|o| o.output == r.output) {
            return Err(invalid(format!(
                "{} listed twice",
                output_source_name(r.output)
            )));
        }
        if !(r.trim.0.is_finite() && r.trim.0 <= 0.0) {
            return Err(invalid(format!(
                "the trim of {} must be a finite dB value ≤ 0, not {}",
                output_source_name(r.output),
                r.trim.0
            )));
        }
    }
    let (band, freq) = match s.signal {
        StimSignal::Noise { colour, band, .. } => {
            if let NoiseColour::PeriodicPink { period } = colour
                && !u64::try_from(period.0)
                    .is_ok_and(|p| p.is_power_of_two() && (1 << 10..=1 << 24).contains(&p))
            {
                return Err(invalid(
                    "a periodic noise's period is a power of two of 1024 … 16777216 samples",
                ));
            }
            (band, None)
        }
        StimSignal::Sine { freq, .. } => (None, Some(freq)),
    };
    let corners = band.iter().flat_map(|b| [b.highpass, b.lowpass]).flatten();
    for f in corners.chain(freq) {
        if !(f.0.is_finite() && f.0 > 0.0) {
            return Err(invalid("a stimulus frequency must be positive"));
        }
    }
    Ok(())
}

impl Control {
    /// What a stimulus set now (`meas.create`, or a `meas.update` that changes it) must fit:
    /// the open stream's outputs and half its rate, and the max level in force. One kept
    /// from before is not held to a max lowered since: the arm refuses it then.
    pub(super) fn check_stimulus_set(
        &self,
        old: Option<&StimSpec>,
        c: &MeasConfig,
    ) -> Result<(), ProtoError> {
        let Some(s) = c.stimulus.as_ref().filter(|s| Some(*s) != old) else {
            return Ok(());
        };
        let level = s.signal.level().0;
        if level > self.s.max_level_dbfs {
            return Err(refused(format!(
                "the stimulus level {level:.1} dBFS is above the max level {:.1} dBFS",
                self.s.max_level_dbfs
            )));
        }
        let Some(rt) = &self.stream else {
            return Ok(());
        };
        if let Some(r) = s.routes.iter().find(|r| r.output >= rt.output_channels) {
            return Err(invalid(format!(
                "stimulus: {} is not an output of the stream",
                output_source_name(r.output)
            )));
        }
        let settings = s.settings();
        let signal = conv::signal(settings.signal).ok_or_else(|| invalid("invalid signal"))?;
        ac2_core::generator::check_plain(
            &signal,
            &conv::band_limit(settings.band),
            f64::from(rt.sample_rate),
        )
        .map_err(|e| invalid(format!("stimulus: {e}")))
    }
}
