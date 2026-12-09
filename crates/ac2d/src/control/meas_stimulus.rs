//! A live measurement's stimulus (`MeasConfig::stimulus`): kept and checked, never played.
//! A client arms it with `gen.arm`, where the generator checks it again against the stream
//! and the max level in force then.

use ac2_proto::ProtoError;
use ac2_proto::model::{MeasConfig, MeasSignal, MeasStimulus};

use super::Control;
use crate::conv;
use crate::util::{invalid, refused};

/// What needs no stream: a stimulus only on a kind measured with the plain generator, a
/// finite level at most full scale, outputs listed once each, a band on a noise only, a
/// period the generator builds.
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
    if !(s.level.0.is_finite() && s.level.0 <= 0.0) {
        return Err(invalid(
            "the stimulus level must be a finite dBFS value ≤ 0",
        ));
    }
    if s.outputs.is_empty() {
        return Err(invalid("the stimulus has no output channels"));
    }
    for (i, o) in s.outputs.iter().enumerate() {
        if s.outputs[..i].contains(o) {
            return Err(invalid(format!("stimulus output {o} listed twice")));
        }
    }
    if s.band.is_some() && !s.signal.noise() {
        return Err(invalid("a band limit applies to a noise only, not a sine"));
    }
    if let MeasSignal::PeriodicPink { period } = s.signal
        && !u64::try_from(period.0)
            .is_ok_and(|p| p.is_power_of_two() && (1 << 10..=1 << 24).contains(&p))
    {
        return Err(invalid(
            "a periodic noise's period is a power of two of 1024 … 16777216 samples",
        ));
    }
    let corners = s
        .band
        .iter()
        .flat_map(|b| [b.highpass, b.lowpass])
        .flatten();
    let freqs = corners.chain(match s.signal {
        MeasSignal::Sine { freq, .. } => Some(freq),
        _ => None,
    });
    for f in freqs {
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
        old: Option<&MeasStimulus>,
        c: &MeasConfig,
    ) -> Result<(), ProtoError> {
        let Some(s) = c.stimulus.as_ref().filter(|s| Some(*s) != old) else {
            return Ok(());
        };
        if s.level.0 > self.s.ceiling_dbfs {
            return Err(refused(format!(
                "the stimulus level {:.1} dBFS is above the max level {:.1} dBFS",
                s.level.0, self.s.ceiling_dbfs
            )));
        }
        let Some(rt) = &self.stream else {
            return Ok(());
        };
        if let Some(o) = s.outputs.iter().find(|o| **o >= rt.output_channels) {
            return Err(invalid(format!(
                "stimulus output {o} is not an output of the stream"
            )));
        }
        let signal = conv::signal(s.signal.signal()).ok_or_else(|| invalid("invalid signal"))?;
        ac2_core::generator::check_plain(
            &signal,
            &conv::band_limit(s.band),
            f64::from(rt.sample_rate),
        )
        .map_err(|e| invalid(format!("stimulus: {e}")))
    }
}
