//! The stimulus flags of `meas new` / `meas set` as the measurement's stimulus, checked
//! without a daemon as far as the flags go (the daemon checks the rest against the stream
//! and the max level).

use ac2_proto::model::{
    BandLimit, FilterOrder, MeasKind, NoiseColour, Route, StimSignal, StimSpec,
};
use ac2_proto::units::Samples;

use crate::CliError;
use crate::args::{SlopeArg, StimArgs, StimSignalArg};

fn usage(m: &str) -> CliError {
    CliError::Usage(m.into())
}

/// The stimulus the flags give, every output at the level; `None` without `--stim`.
pub(crate) fn stimulus(a: &StimArgs) -> Result<Option<StimSpec>, CliError> {
    let Some(kind) = a.stim else {
        return Ok(None);
    };
    let (Some(level), Some(outputs)) = (a.stim_level, a.stim_out.as_ref()) else {
        return Err(usage(
            "--stim needs --stim-level and --stim-out: there is no default level",
        ));
    };
    if outputs.0.is_empty() {
        return Err(usage("--stim-out needs at least one channel"));
    }
    if a.stim_period.is_some() && kind != StimSignalArg::PeriodicPink {
        return Err(usage("--stim-period applies to periodic-pink only"));
    }
    if a.stim_freq.is_some() && kind != StimSignalArg::Sine {
        return Err(usage("--stim-freq applies to sine only"));
    }
    if a.stim_as_typed && kind != StimSignalArg::Sine {
        return Err(usage("--stim-as-typed applies to sine only"));
    }
    let colour = match kind {
        StimSignalArg::Pink => Some(NoiseColour::Pink),
        StimSignalArg::White => Some(NoiseColour::White),
        StimSignalArg::PeriodicPink => {
            let p = a
                .stim_period
                .ok_or_else(|| usage("periodic-pink needs --stim-period"))?
                .0;
            if !(1024..=(1 << 24)).contains(&p) || (p & (p - 1)) != 0 {
                return Err(usage(
                    "--stim-period must be a power of two, 1024 … 16777216 samples",
                ));
            }
            Some(NoiseColour::PeriodicPink { period: Samples(p) })
        }
        StimSignalArg::Sine => None,
    };
    let band = match (a.stim_hp, a.stim_lp) {
        (None, None) => {
            if a.stim_slope.is_some() {
                return Err(usage("--stim-slope needs --stim-hp or --stim-lp"));
            }
            None
        }
        _ if colour.is_none() => {
            return Err(usage("--stim-hp/--stim-lp apply to noise signals only"));
        }
        (hp, lp) => {
            if let (Some(h), Some(l)) = (hp, lp)
                && h.0.0 >= l.0.0
            {
                return Err(usage("--stim-hp must be below --stim-lp"));
            }
            Some(BandLimit {
                highpass: hp.map(|f| f.0),
                lowpass: lp.map(|f| f.0),
                order: match a.stim_slope.unwrap_or(SlopeArg::Db24) {
                    SlopeArg::Db12 => FilterOrder::Second,
                    SlopeArg::Db24 => FilterOrder::Fourth,
                },
            })
        }
    };
    let signal = match colour {
        Some(colour) => StimSignal::Noise {
            colour,
            band,
            level: level.0,
        },
        None => StimSignal::Sine {
            freq: a
                .stim_freq
                .ok_or_else(|| usage("sine needs --stim-freq"))?
                .0,
            // A sine is bin-locked unless asked otherwise, as in the app: a spectrum
            // reads it without leakage unless its own clock says the lock cannot apply.
            on_bin: !a.stim_as_typed,
            level: level.0,
        },
    };
    Ok(Some(StimSpec {
        signal,
        routes: outputs.0.iter().copied().map(Route::unity).collect(),
    }))
}

/// Refuses a stimulus on a kind that keeps none, before anything is sent.
pub(crate) fn fits(kind: &MeasKind, s: Option<&StimSpec>) -> Result<(), CliError> {
    if s.is_some() && !kind.takes_stimulus() {
        return Err(usage(
            "--stim applies to tf, spectrum, rta and spl: a sweep or dynamics measurement \
             plays its own stimulus, a math trace none",
        ));
    }
    Ok(())
}
