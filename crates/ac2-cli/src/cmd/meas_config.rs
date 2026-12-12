//! A measurement's config from the `meas new` / `meas set` flags.

use ac2_proto::model::*;

use crate::CliError;
use crate::args::*;
use ac2_scene::unit_text::{InputChannel, SampleCount};

pub(super) fn weighting(w: WeightArg) -> Weighting {
    match w {
        WeightArg::A => Weighting::A,
        WeightArg::C => Weighting::C,
        WeightArg::Z => Weighting::Z,
    }
}

pub(super) fn time_weighting(t: TimeWeightArg) -> TimeWeighting {
    match t {
        TimeWeightArg::Fast => TimeWeighting::Fast,
        TimeWeightArg::Slow => TimeWeighting::Slow,
        TimeWeightArg::Impulse => TimeWeighting::Impulse,
    }
}

pub(crate) fn smoothing(f: FractionArg) -> Result<SmoothingFraction, CliError> {
    Ok(match f {
        FractionArg::F3 => SmoothingFraction::Third,
        FractionArg::F6 => SmoothingFraction::Sixth,
        FractionArg::F12 => SmoothingFraction::Twelfth,
        FractionArg::F24 => SmoothingFraction::TwentyFourth,
        FractionArg::F48 => SmoothingFraction::FortyEighth,
        FractionArg::F1 => return Err(CliError::Usage("smoothing is 1/3 … 1/48 octave".into())),
    })
}

fn band_fraction(f: FractionArg) -> Result<BandFraction, CliError> {
    Ok(match f {
        FractionArg::F1 => BandFraction::Octave,
        FractionArg::F3 => BandFraction::Third,
        FractionArg::F6 => BandFraction::Sixth,
        FractionArg::F12 => BandFraction::Twelfth,
        FractionArg::F24 => BandFraction::TwentyFourth,
        FractionArg::F48 => return Err(CliError::Usage("RTA bands are 1/1 … 1/24 octave".into())),
    })
}

/// A spectrum's `--resolution multi[:1/N]`, else one FFT of `--fft`.
fn spec_resolution(
    r: Option<ResolutionArg>,
    fft: Option<SampleCount>,
) -> Result<SpecResolution, CliError> {
    match (r, fft) {
        (Some(ResolutionArg::Multi(grid)), _) => Ok(SpecResolution::Multi { grid }),
        (Some(_), _) => Err(CliError::Usage(
            "a spectrum takes --resolution multi or multi:1/N (the multi-resolution bands), \
             or --fft for one FFT"
                .into(),
        )),
        (None, Some(n)) => Ok(SpecResolution::Fixed {
            fft_len: fft_len(n)?,
        }),
        (None, None) => Err(CliError::Usage("--fft or --resolution multi".into())),
    }
}

/// `--fft`: a length the daemon takes.
fn fft_len(n: SampleCount) -> Result<u32, CliError> {
    u32::try_from(n.0)
        .ok()
        .filter(|n| SpectrumConfig::fft_len_ok(*n))
        .ok_or_else(|| {
            CliError::Usage(format!(
                "--fft must be a power of two, {} … {} samples",
                SpectrumConfig::MIN_FFT_LEN,
                SpectrumConfig::MAX_FFT_LEN
            ))
        })
}

pub(crate) fn spec_level(l: SpecLevelArg) -> SpecLevel {
    match l {
        SpecLevelArg::Tone => SpecLevel::Tone,
        SpecLevelArg::Density => SpecLevel::Density,
    }
}

pub(crate) fn window(w: WindowArg) -> Window {
    match w {
        WindowArg::Hann => Window::Hann,
        WindowArg::Bh4 => Window::BlackmanHarris4,
        WindowArg::Flattop => Window::FlatTop,
        WindowArg::Rect => Window::Rectangular,
    }
}

/// Builds the measurement configuration of `meas new`, checking the kind's required inputs.
/// `st`: the daemon's state when an input named is another rig's ([`super::inputs::state_if`]).
pub fn meas_config(n: &MeasNew, st: Option<&State>) -> Result<MeasConfig, CliError> {
    let need = |c: &Option<InputChannel>, flag: &str| match c {
        Some(c) => super::inputs::resolve(c, st),
        None => Err(CliError::Usage(format!("{:?} needs --{flag}", n.kind))),
    };
    let refuse = |c: &Option<InputChannel>, flag: &str| match c {
        Some(_) => Err(CliError::Usage(format!(
            "--{flag} does not apply to {:?}",
            n.kind
        ))),
        None => Ok(()),
    };
    let meas_inputs = || match &n.measurement {
        Some(c) => super::inputs::resolve_list(c, st),
        None => Err(CliError::Usage(format!("{:?} needs --meas", n.kind))),
    };
    let sweep_only = [
        ("out", n.outputs.is_some()),
        (
            "level",
            matches!(n.level, Some(ac2_scene::unit_text::MeasLevel::Stimulus(_))),
        ),
        ("duration", n.duration.is_some()),
        ("repeats", n.repeats.is_some()),
        ("gate", n.gate.is_some()),
        ("tail", n.tail.is_some()),
        ("lf-harmonics", n.lf_harmonics.is_some()),
    ];
    let dynamics_only = [
        ("carrier", n.carrier.is_some()),
        ("onset", n.onset.is_some()),
        ("pilot", n.pilot.is_some()),
        ("bursts", n.bursts.is_some()),
        ("durations", n.durations.is_some()),
        ("rest-max", n.rest_max.is_some()),
    ];
    if n.kind != MeasKindArg::Dynamics
        && let Some((flag, _)) = dynamics_only.iter().find(|(_, given)| *given)
    {
        return Err(CliError::Usage(format!(
            "--{flag} applies to a dynamics measurement, not {:?}",
            n.kind
        )));
    }
    if n.kind != MeasKindArg::Sweep
        && let Some((flag, _)) = sweep_only
            .iter()
            .find(|(f, given)| *given && !(n.kind == MeasKindArg::Dynamics && *f == "out"))
    {
        let hint = if *flag == "level" && n.kind == MeasKindArg::Spectrum {
            " (a spectrum takes --level tone|density)"
        } else {
            ""
        };
        return Err(CliError::Usage(format!(
            "--{flag} applies to a sweep, not {:?}{hint}",
            n.kind
        )));
    }
    if n.kind != MeasKindArg::Spectrum
        && let Some(ac2_scene::unit_text::MeasLevel::Spectrum(l)) = n.level
    {
        return Err(CliError::Usage(format!(
            "--level {} applies to a spectrum, not {:?}",
            ac2_scene::format::spec_level(l),
            n.kind
        )));
    }
    if n.resolution.is_some()
        && !matches!(
            n.kind,
            MeasKindArg::Tf | MeasKindArg::Sweep | MeasKindArg::Spectrum
        )
    {
        return Err(CliError::Usage(format!(
            "--resolution applies to tf, sweep and spectrum, not {:?}",
            n.kind
        )));
    }
    if n.average.is_some() && !matches!(n.kind, MeasKindArg::Spectrum | MeasKindArg::Rta) {
        return Err(CliError::Usage(format!(
            "--average applies to spectrum and rta, not {:?}{}",
            n.kind,
            if n.kind == MeasKindArg::Tf {
                " (tf averages over --blocks)"
            } else {
                ""
            }
        )));
    }
    let kind = match n.kind {
        MeasKindArg::Dynamics => {
            refuse(&n.input, "input")?;
            if n.smooth.is_some() || n.start {
                return Err(CliError::Usage(
                    "a dynamics measurement has no smoothing and no job to start: `ac2 \
                     dynamics run` plays it"
                        .into(),
                ));
            }
            let usage = |m: &str| CliError::Usage(m.into());
            let carrier = n
                .carrier
                .map(|c| c.0)
                .ok_or_else(|| usage("dynamics needs --carrier, e.g. 1khz"))?;
            let config = DynamicsConfig {
                reference_input: need(&n.reference, "ref")?,
                measurement_inputs: meas_inputs()?,
                outputs: n
                    .outputs
                    .as_ref()
                    .map(|o| o.0.clone())
                    .ok_or_else(|| usage("dynamics needs --out"))?,
                carrier,
                onset: n.onset.unwrap_or_default().into(),
                pilot: n.pilot.map(|p| p.0).ok_or_else(|| {
                    usage("dynamics needs --pilot: the rest level, below the threshold")
                })?,
                bursts: n
                    .bursts
                    .as_ref()
                    .map(|b| b.iter().map(|l| l.0).collect())
                    .ok_or_else(|| usage("dynamics needs --bursts, e.g. -8dbfs,-5dbfs,0dbfs"))?,
                durations: n.durations.as_ref().map_or_else(
                    || {
                        ac2_core::dynamics::default_durations(carrier.0)
                            .into_iter()
                            .map(ac2_proto::units::Seconds)
                            .collect()
                    },
                    |d| d.iter().map(|t| t.0).collect(),
                ),
                rest_max: n.rest_max.map_or(
                    ac2_proto::units::Seconds(DynamicsConfig::DEFAULT_REST_MAX),
                    |t| t.0,
                ),
            };
            config.check_inputs().map_err(CliError::Usage)?;
            MeasKind::Dynamics { config }
        }
        MeasKindArg::Sweep => {
            refuse(&n.input, "input")?;
            if n.smooth.is_some() || n.start {
                return Err(CliError::Usage(
                    "a sweep measurement has no smoothing and no job to start: `ac2 sweep run` \
                     plays it"
                        .into(),
                ));
            }
            MeasKind::Sweep {
                config: super::ir::sweep_config(&super::ir::SweepFlags {
                    reference: need(&n.reference, "ref")?,
                    mics: meas_inputs()?,
                    outputs: n
                        .outputs
                        .as_ref()
                        .map(|o| o.0.clone())
                        .ok_or_else(|| CliError::Usage("sweep needs --out".into()))?,
                    level: match n.level {
                        Some(ac2_scene::unit_text::MeasLevel::Stimulus(l)) => l,
                        Some(ac2_scene::unit_text::MeasLevel::Spectrum(_)) => {
                            return Err(CliError::Usage(
                                "a sweep's --level is its RMS level, e.g. -50dbfs; tone and \
                                 density are a spectrum's"
                                    .into(),
                            ));
                        }
                        None => {
                            return Err(CliError::Usage(
                                "sweep needs --level: a sweep has no default level".into(),
                            ));
                        }
                    },
                    from: n.from.0,
                    to: n.to.0,
                    duration: n.duration.map_or(
                        ac2_proto::units::Seconds(ac2_proto::model::EssSpec::DEFAULT_DURATION_S),
                        |d| d.0,
                    ),
                    repeats: n.repeats.unwrap_or(1),
                    gate: n.gate.map(|g| g.0),
                    tail: n.tail.map(|t| t.0),
                    lf_harmonics: n.lf_harmonics.unwrap_or_default().into(),
                    resolution: n
                        .resolution
                        .map(ResolutionArg::columns)
                        .transpose()
                        .map_err(CliError::Usage)?
                        .unwrap_or_default(),
                })?,
            }
        }
        MeasKindArg::Tf => {
            refuse(&n.input, "input")?;
            if n.blocks == 0 {
                return Err(CliError::Usage("--blocks must be at least 1".into()));
            }
            MeasKind::Transfer {
                config: TransferConfig {
                    reference_input: need(&n.reference, "ref")?,
                    measurement_input: match meas_inputs()?.as_slice() {
                        [one] => *one,
                        _ => {
                            return Err(CliError::Usage(
                                "a tf measurement reads one --meas input".into(),
                            ));
                        }
                    },
                    averaging: TfAveraging::Fifo { blocks: n.blocks },
                    resolution: n
                        .resolution
                        .map(ResolutionArg::transfer)
                        .transpose()
                        .map_err(CliError::Usage)?
                        .unwrap_or_default(),
                    smoothing: n
                        .smooth
                        .map(|f| {
                            smoothing(f).map(|fraction| Smoothing {
                                fraction,
                                mode: if n.smooth_magnitude_only {
                                    SmoothingMode::Magnitude
                                } else {
                                    SmoothingMode::MagnitudePhase
                                },
                            })
                        })
                        .transpose()?,
                    depth: match n.fast_lf {
                        None => DepthPolicy::EqualConfidence,
                        Some(t) if t.0.0 > 0.0 => DepthPolicy::FastLf { max_settle_s: t.0 },
                        Some(_) => {
                            return Err(CliError::Usage("--fast-lf must be longer than 0".into()));
                        }
                    },
                    lf_window: if n.long_lf {
                        LfWindow::Long
                    } else {
                        LfWindow::Standard
                    },
                    peak: PeakMode::Off,
                },
            }
        }
        k => {
            refuse(&n.reference, "ref")?;
            if n.measurement.is_some() {
                return Err(CliError::Usage(format!(
                    "--meas does not apply to {:?}",
                    n.kind
                )));
            }
            let input = need(&n.input, "input")?;
            if n.smooth_magnitude_only {
                return Err(CliError::Usage(format!(
                    "--smooth-magnitude-only applies to tf, not {:?}",
                    n.kind
                )));
            }
            if n.smooth.is_some() && k != MeasKindArg::Spectrum {
                return Err(CliError::Usage(format!(
                    "--smooth applies to tf and spectrum, not {:?}{}",
                    n.kind,
                    if k == MeasKindArg::Rta {
                        " (RTA bands already are fractional-octave)"
                    } else {
                        ""
                    }
                )));
            }
            match k {
                MeasKindArg::Spectrum => {
                    let resolution = spec_resolution(n.resolution, Some(n.fft))?;
                    MeasKind::Spectrum {
                        config: SpectrumConfig {
                            resolution,
                            window: window(n.window),
                            smoothing: n.smooth.map(smoothing).transpose()?,
                            averaging: n.average.map_or(SpecAveraging::Off, |a| a.0),
                            level: match n.level {
                                Some(ac2_scene::unit_text::MeasLevel::Spectrum(l)) => l,
                                _ => SpecLevel::default_for(resolution),
                            },
                            ..SpectrumConfig::on_input(input)
                        },
                    }
                }
                MeasKindArg::Rta => {
                    if n.from.0.0 >= n.to.0.0 {
                        return Err(CliError::Usage("--from must be below --to".into()));
                    }
                    MeasKind::Rta {
                        config: RtaConfig {
                            f_lo: n.from.0,
                            f_hi: n.to.0,
                            weighting: weighting(n.weight.unwrap_or(WeightArg::Z)),
                            averaging: n.average.map_or(SpecAveraging::Off, |a| a.0),
                            ..RtaConfig::on_input(input, band_fraction(n.fraction)?)
                        },
                    }
                }
                _ => MeasKind::Spl {
                    config: SplConfig::on_input(
                        input,
                        weighting(n.weight.unwrap_or(WeightArg::A)),
                        time_weighting(n.time),
                    ),
                },
            }
        }
    };
    let mut kind = kind;
    if let Some(p) = n.peak {
        let Some(mode) = kind.peak_mut() else {
            return Err(CliError::Usage(format!(
                "--peak applies to tf, spectrum and rta, not {:?}",
                n.kind
            )));
        };
        *mode = p.into();
    }
    if n.name.trim().is_empty() {
        return Err(CliError::Usage("--name must not be empty".into()));
    }
    let stimulus = super::meas_stim::stimulus(&n.stim)?;
    super::meas_stim::fits(&kind, stimulus.as_ref())?;
    Ok(MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: n.name.clone(),
        kind,
        stimulus,
    })
}

/// What `meas set` changes.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MeasSet {
    pub(crate) average: Option<SpecAveraging>,
    pub(crate) blocks: Option<u32>,
    pub(crate) fft: Option<SampleCount>,
    pub(crate) window: Option<Window>,
    pub(crate) resolution: Option<ResolutionArg>,
    pub(crate) level: Option<SpecLevel>,
    pub(crate) style: Option<SpectrumStyle>,
    pub(crate) peak: Option<PeakMode>,
    pub(crate) span_s: Option<u32>,
    pub(crate) colours: Option<Colormap>,
}

impl MeasSet {
    /// Nothing of the configuration changes.
    pub(crate) fn is_empty(&self) -> bool {
        self.average.is_none()
            && self.blocks.is_none()
            && self.fft.is_none()
            && self.window.is_none()
            && self.resolution.is_none()
            && self.level.is_none()
            && self.style.is_none()
            && self.peak.is_none()
            && self.span_s.is_none()
            && self.colours.is_none()
    }
}

/// `meas set`: `config` with the averaging or Resolution changed.
pub(crate) fn meas_set(config: &MeasConfig, set: MeasSet) -> Result<MeasConfig, CliError> {
    if set.is_empty() {
        return Err(CliError::Usage(
            "say what changes: --average (spectrum, rta), --blocks (tf), --fft, --window or \
             --level (spectrum), --resolution (tf, sweep; bins for a tf; multi[:1/N] for a spectrum), \
             --peak (tf, spectrum, rta), --style, --span or --colours (spectrum, rta), \
             --stim or --no-stim (tf, spectrum, rta, spl), --colour or --offset"
                .into(),
        ));
    }
    let before = match &config.kind {
        MeasKind::Spectrum { config: c } => Some(c.resolution),
        _ => None,
    };
    let mut config = config.clone();
    let name = config.name.clone();
    let kind = match &config.kind {
        MeasKind::Transfer { .. } => "tf",
        MeasKind::Spectrum { .. } => "spectrum",
        MeasKind::Rta { .. } => "rta",
        MeasKind::Spl { .. } => "spl",
        MeasKind::Math { .. } => "math",
        MeasKind::Sweep { .. } => "sweep",
        MeasKind::Dynamics { .. } => "dynamics",
    };
    let not = |flag: &str, applies: &str| {
        Err(CliError::Usage(format!(
            "--{flag} applies to {applies}; {name} is a {kind} measurement"
        )))
    };
    if let Some(a) = set.average {
        match &mut config.kind {
            MeasKind::Spectrum { config: c } => c.averaging = a,
            MeasKind::Rta { config: c } => c.averaging = a,
            _ => return not("average", "spectrum and rta"),
        }
    }
    if let Some(b) = set.blocks {
        let MeasKind::Transfer { config: c } = &mut config.kind else {
            return not("blocks", "tf");
        };
        if b == 0 {
            return Err(CliError::Usage("--blocks must be at least 1".into()));
        }
        c.averaging = TfAveraging::Fifo { blocks: b };
    }
    if let Some(n) = set.fft {
        let MeasKind::Spectrum { config: c } = &mut config.kind else {
            return not("fft", "spectrum");
        };
        if set.resolution.is_some() {
            return Err(CliError::Usage(
                "--fft is one FFT, --resolution multi the bands: give one".into(),
            ));
        }
        c.resolution = SpecResolution::Fixed {
            fft_len: fft_len(n)?,
        };
    }
    if let Some(w) = set.window {
        let MeasKind::Spectrum { config: c } = &mut config.kind else {
            return not("window", "spectrum");
        };
        c.window = w;
    }
    if let Some(r) = set.resolution {
        match &mut config.kind {
            MeasKind::Transfer { config: c } => {
                c.resolution = r.transfer().map_err(CliError::Usage)?;
            }
            MeasKind::Sweep { config: c } => {
                c.resolution = r.columns().map_err(CliError::Usage)?;
            }
            MeasKind::Spectrum { config: c } => c.resolution = spec_resolution(Some(r), None)?,
            _ => return not("resolution", "tf, sweep and spectrum"),
        }
    }
    if let MeasKind::Spectrum { config: c } = &mut config.kind {
        // Between one FFT and the multi-resolution bands the level follows the new
        // resolution's default unless `--level` says otherwise (as the edit dialog does).
        let crossed = matches!(
            (before, c.resolution),
            (
                Some(SpecResolution::Fixed { .. }),
                SpecResolution::Multi { .. }
            ) | (
                Some(SpecResolution::Multi { .. }),
                SpecResolution::Fixed { .. }
            )
        );
        if crossed {
            c.level = SpecLevel::default_for(c.resolution);
        }
    }
    if let Some(l) = set.level {
        let MeasKind::Spectrum { config: c } = &mut config.kind else {
            return not("level", "spectrum");
        };
        c.level = l;
    }
    if let Some(p) = set.peak {
        let Some(mode) = config.kind.peak_mut() else {
            return not("peak", "tf, spectrum and rta");
        };
        *mode = p;
    }
    let display = set.style.is_some() || set.span_s.is_some() || set.colours.is_some();
    if display {
        let Some(d) = config.kind.display_mut() else {
            return not("style, --span and --colours", "spectrum and rta");
        };
        if let Some(s) = set.style {
            d.style = s;
        }
        if let Some(s) = set.span_s {
            if !SpectrumDisplay::SPANS_S.contains(&s) {
                return Err(CliError::Usage(format!(
                    "--span is one of {:?} seconds",
                    SpectrumDisplay::SPANS_S
                )));
            }
            d.spectrograph_span_s = s;
        }
        if let Some(c) = set.colours {
            d.spectrograph_colours = c;
        }
    }
    Ok(config)
}

/// Refuses a measurement whose job would read an input the open stream does not capture,
/// before anything is created: the daemon would refuse its start in the same words.
pub(crate) fn uncaptured(kind: &MeasKind, captured: &[u16]) -> Result<(), CliError> {
    let inputs: &[u16] = match kind {
        MeasKind::Spectrum { config } => &[config.input],
        MeasKind::Rta { config } => &[config.input],
        MeasKind::Spl { config } => &[config.input],
        MeasKind::Transfer { config } => &[config.reference_input, config.measurement_input],
        MeasKind::Math { .. } | MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } => &[],
    };
    match inputs.iter().find(|i| !captured.contains(i)) {
        Some(i) => Err(CliError::Usage(format!(
            "input {} is not captured by the audio I/O",
            i + 1
        ))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
