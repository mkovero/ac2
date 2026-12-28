//! Conversions between wire types (`ac2-proto`) and the DSP / audio crates' own types. The
//! protocol mirrors them deliberately (so a change there cannot silently change the wire);
//! this module is the one boundary where they meet.

use ac2_audio as audio;
use ac2_core as core;
use ac2_proto::model as pm;
use ac2_proto::units::{Samples, WallNs};

pub(crate) fn band_fraction(f: pm::BandFraction) -> core::rta::BandFraction {
    match f {
        pm::BandFraction::Octave => core::rta::BandFraction::Octave,
        pm::BandFraction::Third => core::rta::BandFraction::Third,
        pm::BandFraction::Sixth => core::rta::BandFraction::Sixth,
        pm::BandFraction::Twelfth => core::rta::BandFraction::Twelfth,
        pm::BandFraction::TwentyFourth => core::rta::BandFraction::TwentyFourth,
    }
}

pub(crate) fn smoothing_fraction(f: pm::SmoothingFraction) -> core::smoothing::SmoothingFraction {
    use core::smoothing::SmoothingFraction as F;
    match f {
        pm::SmoothingFraction::Third => F::Third,
        pm::SmoothingFraction::Sixth => F::Sixth,
        pm::SmoothingFraction::Twelfth => F::Twelfth,
        pm::SmoothingFraction::TwentyFourth => F::TwentyFourth,
        pm::SmoothingFraction::FortyEighth => F::FortyEighth,
    }
}

pub(crate) fn smoothing(
    s: pm::Smoothing,
) -> (
    core::smoothing::SmoothingFraction,
    core::smoothing::SmoothingMode,
) {
    use core::smoothing::SmoothingMode as M;
    let f = smoothing_fraction(s.fraction);
    let m = match s.mode {
        pm::SmoothingMode::Magnitude => M::Magnitude,
        pm::SmoothingMode::MagnitudePhase => M::MagnitudePhase,
    };
    (f, m)
}

pub(crate) fn weighting(w: pm::Weighting) -> core::weighting::Weighting {
    match w {
        pm::Weighting::A => core::weighting::Weighting::A,
        pm::Weighting::C => core::weighting::Weighting::C,
        pm::Weighting::Z => core::weighting::Weighting::Z,
    }
}

pub(crate) fn time_weighting(t: pm::TimeWeighting) -> core::spl::TimeWeighting {
    match t {
        pm::TimeWeighting::Fast => core::spl::TimeWeighting::Fast,
        pm::TimeWeighting::Slow => core::spl::TimeWeighting::Slow,
        pm::TimeWeighting::Impulse => core::spl::TimeWeighting::Impulse,
    }
}

pub(crate) fn peak_weighting(p: pm::PeakWeighting) -> core::spl::PeakWeighting {
    match p {
        pm::PeakWeighting::C => core::spl::PeakWeighting::C,
        pm::PeakWeighting::Z => core::spl::PeakWeighting::Z,
    }
}

pub(crate) fn window(w: pm::Window) -> core::window::Window {
    match w {
        pm::Window::Hann => core::window::Window::Hann,
        pm::Window::BlackmanHarris4 => core::window::Window::BlackmanHarris4,
        pm::Window::FlatTop => core::window::Window::FlatTop,
        pm::Window::Rectangular => core::window::Window::Rectangular,
    }
}

fn harmonic_unreadable(u: core::harmonics::Unreadable) -> ac2_proto::frame::HarmonicUnreadable {
    use ac2_proto::frame::HarmonicUnreadable as W;
    use core::harmonics::Unreadable as U;
    match u {
        U::RectangularOffBin => W::RectangularOffBin,
        U::TooLow => W::TooLow,
        U::OutOfBand => W::OutOfBand,
        U::NoFundamental => W::NoFundamental,
    }
}

/// A power ratio in dB. A power of exactly zero (digital silence beside the sine) has no
/// level; the wire carries [`ac2_proto::frame::HARMONIC_DB_MIN`] for it, which no ratio of
/// f64 powers reaches otherwise.
fn harmonic_ratio_db(r: f64) -> ac2_proto::units::Db {
    ac2_proto::units::Db((10.0 * r.log10()).max(ac2_proto::frame::HARMONIC_DB_MIN))
}

/// The reading of the sine at `f0` as the frame carries it. `on_bin` is told apart from
/// the reading because a sine that cannot be read is on a bin or not all the same;
/// `reading` is `None` while the averaged spectrum still holds the sine before; `band` is
/// where THD and THD+N were summed; `lobe_kept` is the caller's to set, from the reading; `sensitivity_db` takes the fundamental from dBFS to
/// the frame's scale.
pub(crate) fn spec_harmonics(
    f0: f64,
    on_bin: bool,
    band: (f64, f64),
    reading: Option<Result<core::harmonics::Harmonics, core::harmonics::Unreadable>>,
    thd_n: Result<core::thdn::Thdn, core::thdn::ThdnUnreadable>,
    sensitivity_db: f64,
) -> ac2_proto::frame::SpecHarmonics {
    use ac2_proto::frame::{HarmonicLevel, HarmonicReading, SpecHarmonics};
    use ac2_proto::units::Db;
    // One rule for a figure or a bound with level steps, so that a sine reads the same in both.
    let thd = super::control::level_steps::step_level(core::level_steps::thd(&reading));
    let reading = match reading {
        None => HarmonicReading::Settling,
        Some(Ok(h)) => HarmonicReading::Read {
            fundamental: core::spectrum::power_dbfs(h.fundamental) + sensitivity_db,
            thd: match thd {
                pm::StepLevel::Db { value } => Some(value),
                _ => None,
            },
            thd_bound: match thd {
                pm::StepLevel::BelowFloor { bound } => Some(bound),
                _ => h.thd_bound.map(harmonic_ratio_db),
            },
            harmonics: h
                .harmonics
                .iter()
                .map(|x| {
                    let level = harmonic_ratio_db(x.power / h.fundamental);
                    let floor = harmonic_ratio_db(x.floor / h.fundamental);
                    HarmonicLevel {
                        order: u8::try_from(x.order).unwrap_or(u8::MAX),
                        level,
                        floor,
                        resolved: x.resolved,
                        below: core::harmonics::below(
                            level.0,
                            (!x.resolved).then_some(floor.0),
                            pm::DistortionCurve::SAMPLE_LIMIT_DB,
                        )
                        .map(Db),
                    }
                })
                .collect(),
        },
        Some(Err(u)) => HarmonicReading::Unreadable {
            reason: harmonic_unreadable(u),
        },
    };
    SpecHarmonics {
        f0: ac2_proto::units::Hz(f0),
        on_bin,
        band: pm::FreqRange {
            lo_hz: ac2_proto::units::Hz(band.0),
            hi_hz: ac2_proto::units::Hz(band.1),
        },
        reading,
        thd_n: thdn_reading(thd_n),
        lobe_kept: false,
        louder: Vec::new(),
    }
}

/// THD+N by sine fit as the frame carries it.
pub(crate) fn thdn_reading(
    r: Result<core::thdn::Thdn, core::thdn::ThdnUnreadable>,
) -> ac2_proto::frame::ThdnReading {
    use ac2_proto::frame::{ThdnReading, ThdnUnreadable as W, Unsteady as WU};
    use ac2_proto::units::Hz;
    use core::thdn::{ThdnUnreadable as U, Unsteady};
    let reason = match r {
        Ok(t) => {
            let ratio = harmonic_ratio_db(t.ratio);
            let limit = pm::DistortionCurve::SAMPLE_LIMIT_DB;
            return ThdnReading::Read {
                ratio,
                below: core::harmonics::below(ratio.0, None, limit).map(ac2_proto::units::Db),
                f_fit: Hz(t.f_fit),
                f_fit_sigma: Hz(t.f_fit_sigma),
                close_in: t.close_in,
            };
        }
        Err(U::NotSteady { f_fit, why }) => W::NotSteady {
            f_fit: Hz(f_fit),
            why: match why {
                Unsteady::FrequencyMoving => WU::FrequencyMoving,
                Unsteady::LevelMoving => WU::LevelMoving,
                Unsteady::Sweeping => WU::Sweeping,
            },
        },
        Err(U::OffNominal { f_fit }) => W::OffNominal { f_fit: Hz(f_fit) },
        Err(U::Settling) => W::Settling,
        Err(U::NoSine) => W::NoSine,
        Err(U::TooFewCycles) => W::TooFewCycles,
        Err(U::OutOfBand) => W::OutOfBand,
    };
    ThdnReading::Unreadable { reason }
}

pub(crate) fn spec_level(l: pm::SpecLevel) -> core::spectrum::SpectrumLevel {
    match l {
        pm::SpecLevel::Tone => core::spectrum::SpectrumLevel::Tone,
        pm::SpecLevel::Density => core::spectrum::SpectrumLevel::Density,
    }
}

/// TF averaging; `None` when the values are out of range.
pub(crate) fn tf_averaging(a: pm::TfAveraging) -> Option<core::mtw::Averaging> {
    match a {
        pm::TfAveraging::Fifo { blocks } if blocks >= 1 => {
            Some(core::mtw::Averaging::Fifo { blocks })
        }
        pm::TfAveraging::Exponential { time_constant }
            if time_constant.0.is_finite() && time_constant.0 > 0.0 =>
        {
            Some(core::mtw::Averaging::Exponential {
                time_constant_s: time_constant.0,
            })
        }
        _ => None,
    }
}

/// Spectrum averaging; `None` when the values are out of range.
pub(crate) fn spec_averaging(a: pm::SpecAveraging) -> Option<core::spectrum::Averaging> {
    match a {
        pm::SpecAveraging::Off => Some(core::spectrum::Averaging::Off),
        pm::SpecAveraging::Fifo { frames } if frames >= 1 => {
            Some(core::spectrum::Averaging::Fifo {
                frames: frames as usize,
            })
        }
        pm::SpecAveraging::Exponential { time_constant }
            if time_constant.0.is_finite() && time_constant.0 > 0.0 =>
        {
            Some(core::spectrum::Averaging::Exponential {
                time_constant_s: time_constant.0,
            })
        }
        _ => None,
    }
}

pub(crate) fn band_limit(b: Option<pm::BandLimit>) -> core::generator::BandLimit {
    match b {
        None => core::generator::BandLimit::NONE,
        Some(b) => core::generator::BandLimit {
            highpass_hz: b.highpass.map(|h| h.0),
            lowpass_hz: b.lowpass.map(|h| h.0),
            order: match b.order {
                pm::FilterOrder::Second => core::generator::FilterOrder::Second,
                pm::FilterOrder::Fourth => core::generator::FilterOrder::Fourth,
            },
        },
    }
}

pub(crate) fn ess(s: pm::EssSpec) -> core::generator::EssConfig {
    core::generator::EssConfig {
        start_hz: s.start.0,
        end_hz: s.end.0,
        duration_s: s.duration.0,
        fade_in_s: s.fade_in.0,
        fade_out_s: s.fade_out.0,
    }
}

pub(crate) fn lf_harmonics(l: pm::LfHarmonics) -> core::sweep::LfHarmonics {
    match l {
        pm::LfHarmonics::Standard => core::sweep::LfHarmonics::Standard,
        pm::LfHarmonics::Fine => core::sweep::LfHarmonics::Fine,
    }
}

/// Generator signal; `None` for a negative or oversized period.
pub(crate) fn signal(s: pm::Signal) -> Option<core::generator::Signal> {
    use core::generator::Signal as S;
    Some(match s {
        pm::Signal::White => S::White,
        pm::Signal::Pink => S::Pink,
        pm::Signal::PeriodicPink { period } => S::PeriodicPink {
            period: usize::try_from(period.0).ok()?,
        },
        pm::Signal::Sine { freq, .. } => S::Sine { freq_hz: freq.0 },
    })
}

pub(crate) fn device_selector(d: &pm::DeviceSelector) -> audio::DeviceSelector {
    match d {
        pm::DeviceSelector::Default => audio::DeviceSelector::Default,
        pm::DeviceSelector::Id { id } => audio::DeviceSelector::Id(audio::DeviceId(id.0.clone())),
    }
}

pub(crate) fn clock(c: audio::ClockRelation) -> pm::ClockRelation {
    match c {
        audio::ClockRelation::SingleCallback => pm::ClockRelation::SingleCallback,
        audio::ClockRelation::Unknown => pm::ClockRelation::Unknown,
    }
}

fn direction(d: &audio::DirectionCaps) -> pm::DirectionInfo {
    pm::DirectionInfo {
        max_channels: d.max_channels,
        rates_hz: d
            .rates
            .iter()
            .map(|r| pm::RangeU32 {
                min: r.min,
                max: r.max,
            })
            .collect(),
        buffer_frames: d.buffer_frames.map(|b| pm::RangeU32 {
            min: b.min,
            max: b.max,
        }),
        default_rate_hz: d.default_rate,
        default_buffer_frames: d.default_buffer,
        channel_names: d.channel_names.clone(),
        system_default: d.system_default,
        spare_channels: d.spare_channels,
    }
}

pub(crate) fn reset_reason(r: audio::ResetReason) -> pm::DriverResetReason {
    match r {
        audio::ResetReason::ResetRequest => pm::DriverResetReason::ResetRequest,
        audio::ResetReason::ResyncRequest => pm::DriverResetReason::ResyncRequest,
        audio::ResetReason::BufferSizeChange => pm::DriverResetReason::BufferSizeChange,
        audio::ResetReason::RateChange => pm::DriverResetReason::RateChange,
        audio::ResetReason::ClockLost => pm::DriverResetReason::ClockLost,
    }
}

/// The driver's latency statement in frames (ASIO); `None` for the other forms, which
/// state no frame counts of the device's own.
pub(crate) fn stated_latency(l: &audio::StaticLatency) -> Option<pm::StatedLatency> {
    match *l {
        audio::StaticLatency::Frames {
            input,
            output,
            driver_buffering,
        } => Some(pm::StatedLatency {
            input_frames: input,
            output_frames: output,
            driver_buffering: driver_buffering.map(|b| pm::DriverBuffering {
                input_frames: b.input,
                output_frames: b.output,
            }),
        }),
        audio::StaticLatency::PortRanges { .. } | audio::StaticLatency::Unknown => None,
    }
}

/// The one latency a backend states per direction, in frames; `None` when it states none.
/// Port ranges state one where every port used has the same: over a wider range each path
/// has its own, and which one an input took is not known. Zero is a port nobody gave a
/// latency, not a converter without one.
pub(crate) fn device_latency(l: &audio::StaticLatency) -> Option<pm::DeviceLatency> {
    match *l {
        audio::StaticLatency::Frames { input, output, .. } => Some(pm::DeviceLatency {
            input_frames: input,
            output_frames: output,
            stamps_at_converter: false,
        }),
        audio::StaticLatency::PortRanges { capture, playback } => {
            let one = |r: audio::FrameRange| (r.min == r.max && r.max > 0).then_some(r.max);
            Some(pm::DeviceLatency {
                input_frames: one(capture)?,
                output_frames: one(playback)?,
                stamps_at_converter: true,
            })
        }
        audio::StaticLatency::Unknown => None,
    }
}

pub(crate) fn backend_kind(k: audio::BackendKind) -> pm::BackendKind {
    match k {
        audio::BackendKind::Jack => pm::BackendKind::Jack,
        audio::BackendKind::CoreAudio => pm::BackendKind::CoreAudio,
        audio::BackendKind::Fake => pm::BackendKind::Fake,
        audio::BackendKind::Replay => pm::BackendKind::Replay,
        audio::BackendKind::Asio => pm::BackendKind::Asio,
    }
}

pub(crate) fn device_info(c: &audio::DeviceCaps) -> pm::DeviceInfo {
    pm::DeviceInfo {
        backend: backend_kind(c.backend),
        host: c.host.clone(),
        id: pm::DeviceId(c.id.0.clone()),
        name: c.name.clone(),
        input: c.input.as_ref().map(direction),
        output: c.output.as_ref().map(direction),
        duplex_clock: clock(c.duplex_clock),
        index: match c.index {
            audio::IndexExactness::Exact => pm::IndexExactness::Exact,
            audio::IndexExactness::Estimated => pm::IndexExactness::Estimated,
        },
        clock_sources: c
            .clock_sources
            .iter()
            .map(|k| pm::ClockSource {
                name: k.name.clone(),
                current: k.current,
            })
            .collect(),
        notes: c.notes.clone(),
    }
}

pub(crate) fn timing_state(s: core::timing::TimingState) -> pm::TimingState {
    use core::timing::TimingState as T;
    match s {
        T::NoStimulus => pm::TimingState::NoStimulus,
        T::Sweeping => pm::TimingState::Sweeping,
        T::Acquiring => pm::TimingState::Acquiring,
        T::Locked { offset } => pm::TimingState::Locked {
            offset: Samples(offset),
        },
        T::Jumped { from, to } => pm::TimingState::Jumped {
            from: Samples(from),
            to: Samples(to),
        },
        T::Lost => pm::TimingState::Lost,
    }
}

pub(crate) fn last_lock(l: core::timing::LastLock, at: WallNs) -> pm::LastLock {
    pm::LastLock {
        epoch: l.epoch,
        offset: Samples(l.offset),
        at_sample: ac2_proto::units::SampleIndex(l.at_capture_sample),
        at,
    }
}

/// MTW ladder of a transfer measurement's longest window.
pub(crate) fn ladder(w: pm::LfWindow) -> core::mtw::Ladder {
    match w {
        pm::LfWindow::Standard => core::mtw::Ladder::Standard,
        pm::LfWindow::Long => core::mtw::Ladder::LongLf,
    }
}

/// MTW depth policy; `None` when the span cap is not a positive finite time.
pub(crate) fn depth(d: pm::DepthPolicy) -> Option<core::mtw::DepthPolicy> {
    match d {
        pm::DepthPolicy::EqualConfidence => Some(core::mtw::DepthPolicy::EqualConfidence),
        pm::DepthPolicy::FastLf { max_settle_s }
            if max_settle_s.0.is_finite() && max_settle_s.0 > 0.0 =>
        {
            Some(core::mtw::DepthPolicy::FastLf {
                max_settle_s: max_settle_s.0,
            })
        }
        pm::DepthPolicy::FastLf { .. } => None,
    }
}

/// A requested finder band: one band, or auto (full → mid → sub).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FindBand {
    Auto,
    Band(core::delay::Band),
}

pub(crate) fn finder_band(b: pm::FinderBand) -> FindBand {
    use core::delay::Band;
    match b {
        pm::FinderBand::Full => FindBand::Band(Band::FullRange),
        pm::FinderBand::Mid => FindBand::Band(Band::Mid),
        pm::FinderBand::Sub => FindBand::Band(Band::Sub),
        pm::FinderBand::Custom { lo_hz, hi_hz } => FindBand::Band(Band::Custom {
            lo_hz: lo_hz.0,
            hi_hz: hi_hz.0,
        }),
        pm::FinderBand::Auto => FindBand::Auto,
    }
}

/// The finding `delay.find` answers when the generator stopped within the audio it would
/// read: no estimate, no evidence, no candidates.
pub(crate) fn generator_stopped(
    meas: ac2_proto::units::MeasId,
    band: core::delay::Band,
    observation_s: f64,
    at: WallNs,
) -> pm::DelayFinding {
    pm::DelayFinding {
        meas,
        outcome: pm::DelayOutcome::NoEstimate {
            reasons: vec![pm::NoEstimateReason::GeneratorStopped],
        },
        confidence: pm::DelayConfidence {
            psr_db: None,
            psr_acq_db: None,
            band_snr_db: None,
            excited_fraction: None,
            uncertainty_samples: None,
            pulse_width_samples: None,
            period: None,
        },
        band: delay_band(band),
        observation: ac2_proto::units::Seconds(observation_s),
        candidates: Vec::new(),
        found_at: at,
    }
}

fn delay_band(b: core::delay::Band) -> pm::DelayBand {
    use core::delay::Band;
    match b {
        Band::FullRange => pm::DelayBand::Full,
        Band::Mid => pm::DelayBand::Mid,
        Band::Sub => pm::DelayBand::Sub,
        Band::Custom { lo_hz, hi_hz } => pm::DelayBand::Custom {
            lo_hz: ac2_proto::units::Hz(lo_hz),
            hi_hz: ac2_proto::units::Hz(hi_hz),
        },
    }
}

fn arrival(a: &core::delay::Arrival, fs: f64) -> pm::DelayArrival {
    use ac2_proto::units::{Db, Degrees, Seconds};
    pm::DelayArrival {
        delay: Seconds(a.delay_frac / fs),
        delay_samples: a.delay_frac,
        level: Db(a.level_db),
        phase: Degrees(a.phase_deg),
        uncertainty_samples: a.uncertainty,
        misfit: a.misfit,
        refined: a.refined,
    }
}

fn no_estimate_reason(r: core::delay::NoEstimateReason) -> pm::NoEstimateReason {
    use core::delay::NoEstimateReason as R;
    match r {
        R::NoReference => pm::NoEstimateReason::NoReference,
        R::NoSignal => pm::NoEstimateReason::NoSignal,
        R::ObservationTooShort => pm::NoEstimateReason::ObservationTooShort,
        R::InsufficientOverlap => pm::NoEstimateReason::InsufficientOverlap,
        R::InsufficientExcitation => pm::NoEstimateReason::InsufficientExcitation,
        R::PeriodicExcitation { period } => pm::NoEstimateReason::PeriodicExcitation {
            period: Samples(i64::try_from(period).unwrap_or(i64::MAX)),
        },
        R::LowPsr => pm::NoEstimateReason::LowPsr,
        R::LowPrecision => pm::NoEstimateReason::LowPrecision,
        R::PeakAtSearchEdge => pm::NoEstimateReason::PeakAtSearchEdge,
        R::LowBandSnr => pm::NoEstimateReason::LowBandSnr,
    }
}

fn ambiguity_reason(r: core::delay::AmbiguityReason) -> pm::AmbiguityReason {
    use core::delay::AmbiguityReason as R;
    match r {
        R::BorderlineLevel => pm::AmbiguityReason::BorderlineLevel,
        R::CloseArrivals => pm::AmbiguityReason::CloseArrivals,
        R::MergedLobe => pm::AmbiguityReason::MergedLobe,
        R::OutsideRefinement => pm::AmbiguityReason::OutsideRefinement,
    }
}

/// Wire form of a finder result on transfer measurement `meas` at sample rate `fs`. Values
/// the finder did not reach before refusing are NaN in the core record and nil on the wire.
pub(crate) fn delay_finding(
    meas: ac2_proto::units::MeasId,
    r: &core::delay::FinderResult,
    fs: f64,
    found_at: WallNs,
) -> pm::DelayFinding {
    use ac2_proto::units::{Db, Seconds};
    use core::delay::Outcome;
    let finite = |v: f64| v.is_finite().then_some(v);
    let outcome = match &r.outcome {
        Outcome::Accepted { first, strongest } => pm::DelayOutcome::Accepted {
            first: arrival(first, fs),
            strongest: arrival(strongest, fs),
        },
        Outcome::Ambiguous {
            reasons,
            ranked,
            strongest,
        } => pm::DelayOutcome::Ambiguous {
            reasons: reasons.iter().copied().map(ambiguity_reason).collect(),
            ranked: ranked.iter().map(|a| arrival(a, fs)).collect(),
            strongest: arrival(strongest, fs),
        },
        Outcome::NoEstimate { reasons } => pm::DelayOutcome::NoEstimate {
            reasons: reasons.iter().copied().map(no_estimate_reason).collect(),
        },
    };
    let c = &r.confidence;
    pm::DelayFinding {
        meas,
        outcome,
        confidence: pm::DelayConfidence {
            psr_db: finite(c.psr_db).map(Db),
            psr_acq_db: finite(c.psr_acq_db).map(Db),
            band_snr_db: finite(c.band_snr_db).map(Db),
            excited_fraction: finite(c.excited_fraction),
            uncertainty_samples: r.pick().and_then(|a| finite(a.uncertainty)),
            pulse_width_samples: finite(c.pulse_width),
            period: c
                .period
                .map(|p| Samples(i64::try_from(p).unwrap_or(i64::MAX))),
        },
        band: delay_band(r.band),
        observation: Seconds((r.meas_window.end - r.meas_window.start) as f64 / fs),
        candidates: r
            .candidates
            .iter()
            .take(pm::MAX_FINDING_CANDIDATES)
            .map(|a| arrival(a, fs))
            .collect(),
        found_at,
    }
}

// The wire's band table is the core's.
const _: () = assert!(pm::BAND_COUNT == core::band_leq::BANDS);
const _: () = assert!(pm::LF_BAND_COUNT == core::band_leq::LF_BANDS);

pub(crate) fn band_period(p: core::band_leq::Period) -> pm::BandPeriod {
    match p {
        core::band_leq::Period::Day => pm::BandPeriod::Day,
        core::band_leq::Period::Night => pm::BandPeriod::Night,
    }
}

pub(crate) fn band_transfer_band(b: core::band_leq::BandTransfer) -> pm::BandTransferBand {
    use ac2_proto::units::Db;
    use core::band_leq::BandTransfer as T;
    use pm::BandTransferBand as P;
    match b {
        T::Unchecked { attenuation_db } => P::Unchecked {
            attenuation: Db(attenuation_db),
        },
        T::Clean { attenuation_db } => P::Clean {
            attenuation: Db(attenuation_db),
        },
        T::Corrected {
            attenuation_db,
            margin_db,
        } => P::Corrected {
            attenuation: Db(attenuation_db),
            margin: Db(margin_db),
        },
        T::Unusable { at_least_db } => P::Unusable {
            at_least: Db(at_least_db),
        },
        T::Missing => P::Missing,
    }
}

pub(crate) fn band_transfer(t: &pm::BandTransferSet) -> core::band_leq::Transfer {
    use core::band_leq::BandTransfer as T;
    use pm::BandTransferBand as P;
    core::band_leq::Transfer::from_bands(t.bands.map(|b| match b {
        P::Unchecked { attenuation } => T::Unchecked {
            attenuation_db: attenuation.0,
        },
        P::Clean { attenuation } => T::Clean {
            attenuation_db: attenuation.0,
        },
        P::Corrected {
            attenuation,
            margin,
        } => T::Corrected {
            attenuation_db: attenuation.0,
            margin_db: margin.0,
        },
        P::Unusable { at_least } => T::Unusable {
            at_least_db: at_least.0,
        },
        P::Missing => T::Missing,
    }))
}

/// A stamp clock's line on the system clock, as the wire states it.
pub(crate) fn stamp_map(l: ac2_core::clock_map::StampLine) -> pm::StampMap {
    pm::StampMap {
        epoch_stamp_ns: l.epoch_stamp_ns,
        system_ns: l.system_ns,
        ppm: l.ppm,
    }
}

/// The span of a mic curve's points: where the correction is the mic's measured response
/// (outside it the curve is held at its end value).
pub(crate) fn mic_range(c: &core::mic_curve::Correction) -> pm::FreqRange {
    pm::FreqRange {
        lo_hz: ac2_proto::units::Hz(c.curve().f_lo()),
        hi_hz: ac2_proto::units::Hz(c.curve().f_hi()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_core::harmonics::{Harmonic, Harmonics};
    use ac2_proto::frame::HarmonicReading;
    use ac2_proto::model::StepLevel;

    /// H2 at `h2` over a floor of -90 dB in each of the nine orders, in powers re the sine.
    fn over_floor(h2_db: f64) -> Harmonics {
        let floor = 1e-9;
        let h2 = 10f64.powf(h2_db / 10.0);
        Harmonics {
            f0: 1000.0,
            on_bin: true,
            fundamental: 1.0,
            harmonics: (2..=10)
                .map(|order| Harmonic {
                    order,
                    power: if order == 2 { h2 } else { floor },
                    floor,
                    resolved: order == 2,
                })
                .collect(),
            thd: h2,
            thd_bound: Some(h2 + 8.0 * floor),
            thd_clear: h2 + 8.0 * floor > 9.0 * floor * 4.0,
        }
    }

    /// The same sine reads the same THD in a spectrum as in level steps: a bound while one
    /// harmonic barely clears its floor, a figure once all of them together do, and never
    /// under what a sample resolves.
    #[test]
    fn a_spectrums_thd_is_a_figure_where_level_steps_is() {
        let mut digital = over_floor(-60.0);
        (digital.thd, digital.thd_bound) = (1e-15, Some(2e-15));
        let mut silent = over_floor(-60.0);
        (silent.thd, silent.thd_bound, silent.thd_clear) = (0.0, Some(0.0), false);
        for (h, figure) in [
            (over_floor(-83.0), false),
            (over_floor(-60.0), true),
            (digital, false),
            (silent, false),
        ] {
            let reading = Some(Ok(h));
            let step =
                crate::control::level_steps::step_level(ac2_core::level_steps::thd(&reading));
            let s = spec_harmonics(
                1000.0,
                true,
                (20.0, 20_000.0),
                reading,
                Err(ac2_core::thdn::ThdnUnreadable::Settling),
                0.0,
            );
            let HarmonicReading::Read { thd, thd_bound, .. } = s.reading else {
                panic!("{:?}", s.reading)
            };
            match step {
                StepLevel::Db { value } => assert_eq!((thd, figure), (Some(value), true)),
                StepLevel::BelowFloor { bound } => {
                    assert_eq!((thd, thd_bound, figure), (None, Some(bound), false));
                }
                StepLevel::CantTell => panic!("read"),
            }
        }
    }
}
