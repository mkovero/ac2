//! Every frame kind.

use super::builders::*;
use super::state::*;
use crate::frame::{
    AudioCentre, AudioHealth, BandLeqFrame, BandLeqMeta, BandWindowState, BinLayout, BinStage,
    BinsFrame, BinsMeta, Busiest, ClipFlags, DaemonHealth, Frame, FrameData, FrameStamp,
    GONIO_POINTS, GenSummary, GonioFrame, GonioPair, HarmonicLevel, HarmonicReading, HoldFrame,
    HoldMeta, HoldReading, IrFrame, IrMeta, KaMeta, LeqFlags, LeqFrame, LeqMeta, LeqPeak, LeqRun,
    LevelAbsence, LevelsFrame, LevelsMark, LevelsMeta, LoadOwner, LoudnessSource,
    LoudnessSourceMeta, MathQuantity, MathState, MeterPair, NoTone, NoiseReading, OperandState,
    OperandStatus, PairLevels, PreviewLevelsFrame, PreviewLevelsMeta, ProtectionFlags, QuietSide,
    RemoteLevelState, RemoteLevels, RtaCentre, RtaFrame, RtaMeta, SourceLevelsFrame,
    SourceLevelsMeta, SourceLoudness, SpecBand, SpecBands, SpecFrame, SpecHarmonics, SpecMeta,
    SpecNoise, SplFrame, SplMeta, StreamLevelsFrame, StreamLevelsMeta, TfFrame, TfMeta,
    ThdnReading, ThreadLoad, TimingMeta, TimingWindow, ValidityMask,
};
use crate::grid::GridDef;
use crate::model::*;
use crate::topic::HoldKind;
use crate::units::*;

/// A pair's loudness 45 s after its reset: integrated passed the gate, LRA still settling.
fn pair_loudness() -> SourceLoudness {
    SourceLoudness {
        momentary: Lufs(-23.25),
        short_term: Lufs(-22.75),
        integrated: Some(Lufs(-23.0)),
        range: Some(Db(6.25)),
        max_momentary: Lufs(-18.5),
        max_short_term: Lufs(-20.125),
        max_true_peak: Dbtp(-1.25),
        duration: Seconds(45.0),
    }
}

/// The pair 0 + 1 as a loudness source, reset 45 s before the sample frames.
fn pair_source() -> LoudnessSourceMeta {
    LoudnessSourceMeta {
        source: LoudnessSource::Pair { left: 0, right: 1 },
        since: WallNs(1_789_999_955_000_000_000),
    }
}

const PAIR_01: MeterPair = MeterPair { left: 0, right: 1 };

/// The stamp the sample frames carry (with the kind's grid).
pub fn stamp(grid: Option<GridDef>) -> FrameStamp {
    FrameStamp {
        seq: 1234,
        audio_sample: SampleIndex(48_000 * 3600),
        stream_epoch: StreamEpoch(2),
        daemon_incarnation: DaemonIncarnation(0x5eed_5eed_5eed_5eed),
        config_rev: Rev(40),
        config_applied_at: SampleIndex(48_000 * 3500),
        capture_wall_ns: WallNs(1_790_000_000_123_456_789),
        grid_id: grid.map(|g| g.id()),
        protection: ProtectionFlags::WEAK_REFERENCE,
    }
}

/// A 480-column TF frame of a math trace averaging four operands, two of them included.
/// Columns 0..4 are thinned and 470.. out of band (NaN). Values are exactly representable
/// so other languages can rebuild them bit for bit.
pub fn tf_frame() -> Frame {
    let n = 480;
    let valid = |i: usize| (4..470).contains(&i);
    let val = |i: usize, v: f32| if valid(i) { v } else { f32::NAN };
    Frame {
        stamp: stamp(Some(log_grid())),
        data: FrameData::Tf(TfFrame {
            meas: MeasId(1),
            meta: TfMeta {
                peaks: Some(Box::new(curve_peaks())),
                delay: Seconds(0.0125),
                nudged: Seconds(0.0),
                smoothing: Some(Smoothing {
                    fraction: SmoothingFraction::Sixth,
                    mode: SmoothingMode::Magnitude,
                }),
                mic_curve: true,
                mic_range: Some(crate::model::FreqRange {
                    lo_hz: crate::units::Hz(20.0),
                    hi_hz: crate::units::Hz(20_000.0),
                }),
                settling: Some(crate::model::FreqRange {
                    lo_hz: crate::units::Hz(7.8125),
                    hi_hz: crate::units::Hz(68.0),
                }),
                filled: 0.625,
                coherence: Some(crate::frame::MedianCoherence {
                    median: Some(0.8125),
                }),
                unresolved: Some(vec![
                    BinRange {
                        lo_hz: Hz(31.25),
                        hi_hz: Hz(135.5),
                        bin_hz: Hz(0.9765625),
                    },
                    BinRange {
                        lo_hz: Hz(1625.0),
                        hi_hz: Hz(3250.0),
                        bin_hz: Hz(23.4375),
                    },
                ]),
                bins: Some(Box::new(bin_layout())),
                math: Some(Box::new(MathState {
                    operands: vec![
                        OperandState {
                            operand: Operand::Meas { meas: MeasId(2) },
                            status: OperandStatus::Included,
                        },
                        OperandState {
                            operand: Operand::Trace { trace: TraceId(7) },
                            status: OperandStatus::Included,
                        },
                        OperandState {
                            operand: Operand::Meas { meas: MeasId(4) },
                            status: OperandStatus::Refused {
                                protection: ProtectionFlags::NO_SIGNAL,
                            },
                        },
                        OperandState {
                            operand: Operand::Meas { meas: MeasId(5) },
                            status: OperandStatus::Stopped,
                        },
                    ],
                    quantity: MathQuantity::Operands,
                    phase: PhaseBasis::SharedTimeBase,
                    align: Some(Box::new(AlignState {
                        outcome: AlignOutcome::Fit {
                            fit: AlignFit {
                                best: AlignCandidate {
                                    delay: Seconds(0.004_21),
                                    delayed: AlignSide::B,
                                    inverted: false,
                                    residual_deg: 12.5,
                                    score: 0.97,
                                },
                                other_polarity: Some(AlignCandidate {
                                    delay: Seconds(0.009_8),
                                    delayed: AlignSide::B,
                                    inverted: true,
                                    residual_deg: 41.0,
                                    score: 0.61,
                                }),
                                runner_up: None,
                                before: Summation {
                                    mean_db: -7.9,
                                    worst_db: -21.0,
                                },
                                after: Summation {
                                    mean_db: -0.3,
                                    worst_db: -1.25,
                                },
                                columns: 48,
                            },
                        },
                    })),
                    range: Some(RangeSpread::Percentiles { positions: 8 }),
                })),
                stale: vec![
                    StaleRange {
                        lo_hz: Hz(31.25),
                        hi_hz: Hz(500.0),
                        age: StaleAge::Since {
                            newest: WallNs(1_789_999_988_000_000_000),
                        },
                    },
                    StaleRange {
                        lo_hz: Hz(500.0),
                        hi_hz: Hz(1000.0),
                        age: StaleAge::AtCapture { age: Seconds(12.5) },
                    },
                ],
            },
            // On the wire's grids (hundredths of a dB and degree, ten-thousandths of γ²), so
            // they decode to themselves.
            mag: (0..n)
                .map(|i| val(i, (3 * i as i32 - 600) as f32 / 100.0))
                .collect(),
            phase: (0..n)
                .map(|i| val(i, ((i * 15) % 720) as f32 * 0.5 - 180.0))
                .collect(),
            coh: (0..n)
                .map(|i| val(i, ((i % 41) * 250) as f32 / 10_000.0))
                .collect(),
            validity: (0..n)
                .map(|i| {
                    if i < 4 {
                        ValidityMask::THINNED
                    } else if i >= 470 {
                        ValidityMask::OUT_OF_BAND
                    } else {
                        ValidityMask::NONE
                    }
                })
                .collect(),
            align: Some(AlignCurves {
                phase_before: (0..n)
                    .map(|i| val(i, ((i * 7) % 360) as f32 - 180.0))
                    .collect(),
                phase_after: (0..n).map(|i| val(i, (i % 21) as f32 - 10.0)).collect(),
                sum_before: (0..n).map(|i| val(i, -((i % 60) as f32) / 2.0)).collect(),
                sum_after: (0..n).map(|i| val(i, -((i % 5) as f32) / 4.0)).collect(),
            }),
            // NaN where a position is below the band's coherence or a column has no value.
            range: Some(RangeBand {
                lo: (0..n)
                    .map(|i| val(i, (3 * i as i32 - 900) as f32 / 100.0))
                    .collect(),
                hi: (0..n)
                    .map(|i| val(i, (3 * i as i32 - 300) as f32 / 100.0))
                    .collect(),
                coh: (0..n)
                    .map(|i| val(i, ((i % 37) * 250) as f32 / 10_000.0))
                    .collect(),
            }),
            group_delay: Some(
                (0..n)
                    .map(|i| val(i, ((i % 50) as f32 - 10.0) / 1024.0))
                    .collect(),
            ),
            // One turn down every 40 columns, one up at 200.
            phase_turns: Some(
                (0..n)
                    .map(|i| i32::from(i >= 200) - i as i32 / 40)
                    .collect(),
            ),
        }),
    }
}

/// Two peaks, a dip and a comb.
fn curve_peaks() -> crate::model::CurvePeaks {
    let at = |hz, column| crate::model::PeakAt {
        freq: Hz(hz),
        column,
    };
    crate::model::CurvePeaks {
        max: vec![at(1002.5, 2), at(125.25, 1)],
        min: vec![at(500.0, 0)],
        comb: Some(Hz(996.75)),
    }
}

/// The stages of a transfer at the `bins` resolution at 48 kHz, standard ladder.
pub fn bin_layout() -> BinLayout {
    let stage = |first_bin, bins, bin_hz| BinStage {
        first_bin,
        bins,
        bin_hz: Hz(bin_hz),
    };
    let blend = |lo, hi| crate::model::FreqRange {
        lo_hz: Hz(lo),
        hi_hz: Hz(hi),
    };
    BinLayout {
        stages: vec![
            stage(88, 1756, 11.718_75),
            stage(88, 189, 2.929_687_5),
            stage(1, 207, 0.976_562_5),
        ],
        blends: vec![blend(812.5, 1023.75), blend(203.125, 256.0)],
    }
}

/// Sixteen bins of stage 1 of [`bin_layout`]'s measurement; bins 3 and 9 without a
/// reference (NaN). Values on the wire's grids, as [`tf_frame`]'s.
pub fn bins_frame() -> Frame {
    let n = 16;
    let val = |i: usize, v: f32| if i == 3 || i == 9 { f32::NAN } else { v };
    Frame {
        stamp: stamp(None),
        data: FrameData::Bins(BinsFrame {
            meas: MeasId(1),
            meta: BinsMeta {
                stage: 1,
                factor: 4,
                sample_rate_hz: Hz(12_000.0),
                bin_hz: Hz(2.929_687_5),
                first_bin: 88,
                hop: Samples(4096),
                delay: Seconds(0.0125),
                nudged: Seconds(0.0),
                mic_curve: true,
                mic_range: Some(crate::model::FreqRange {
                    lo_hz: Hz(20.0),
                    hi_hz: Hz(20_000.0),
                }),
                blocks: 12,
                eff_avg: 9.5,
            },
            mag: (0..n)
                .map(|i| val(i, (25 * i as i32 - 300) as f32 / 100.0))
                .collect(),
            phase: (0..n)
                .map(|i| val(i, (i * 23 % 360) as f32 - 180.0))
                .collect(),
            coh: (0..n)
                .map(|i| val(i, (9_000 + 61 * i) as f32 / 10_000.0))
                .collect(),
        }),
    }
}

/// A band over eight columns of [`frames`]' spectrum; column 5 has taken no level (NaN).
fn hold_frame(grid: GridDef) -> Frame {
    let from = |top: f32| {
        let level = |i| {
            if i == 5 {
                f32::NAN
            } else {
                top - i as f32 * 0.25
            }
        };
        (0..8).map(level).collect::<Vec<_>>()
    };
    Frame {
        stamp: stamp(Some(grid)),
        data: FrameData::Hold(HoldFrame {
            meas: MeasId(5),
            meta: HoldMeta {
                hold: HoldKind::MinMax,
                reading: Some(HoldReading {
                    scale: LevelScale::Dbfs,
                    level: Some(SpecLevel::Density),
                    cal: CalStatus::Uncalibrated,
                    mic_curve: false,
                }),
                blank_below: None,
            },
            hi: from(-20.0),
            lo: Some(from(-90.0)),
        }),
    }
}

/// One frame of every kind.
pub fn frames() -> Vec<Frame> {
    let mut g = grids();
    let log_bins = g.remove(3);
    let bands = g.remove(1);
    vec![
        tf_frame(),
        bins_frame(),
        hold_frame(log_bins.clone()),
        Frame {
            stamp: stamp(None),
            data: FrameData::Ir(IrFrame {
                meas: MeasId(1),
                meta: IrMeta {
                    sample_rate_hz: Hz(48_000.0),
                    t0: Seconds(-0.005),
                    dt: Seconds(1.0 / 12_000.0),
                    inserted_delay: Seconds(0.0125),
                    peak: crate::model::IrPeak {
                        amplitude: Some(1.0),
                        etc: Some(Db(0.0)),
                    },
                    stale: Some(StaleAge::Since {
                        newest: WallNs(1_789_999_988_000_000_000),
                    }),
                },
                linear: vec![0.0, 0.5, -1.0, 0.3, 1.0e-3, -0.0],
                etc: Some(vec![-60.0, -6.0, 0.0, -12.0, -200.0, -200.0]),
            }),
        },
        Frame {
            stamp: stamp(Some(bands.clone())),
            data: FrameData::Rta(RtaFrame {
                meas: MeasId(3),
                meta: RtaMeta {
                    peaks: Some(Box::new(crate::model::CurvePeaks {
                        comb: None,
                        ..curve_peaks()
                    })),
                    fraction: BandFraction::Third,
                    weighting: Some(Weighting::Z),
                    scale: LevelScale::DbSpl,
                    cal: CalStatus::Verified {
                        calibrated_at: WallNs(1_789_000_000_000_000_000),
                        basis: CalBasis::Acoustic {
                            calibrator_level: DbSpl(94.0),
                        },
                    },
                    mic_curve: true,
                    mic_range: Some(crate::model::FreqRange {
                        lo_hz: crate::units::Hz(20.0),
                        hi_hz: crate::units::Hz(20_000.0),
                    }),
                    math: None,
                    centre: Some(RtaCentre {
                        age: Seconds(0.0085),
                        cycles: 3.125,
                        hop: Seconds(0.0170625),
                    }),
                },
                level: vec![f32::NAN, 74.5, 61.25],
                validity: vec![
                    ValidityMask::INSUFFICIENT_RESOLUTION,
                    ValidityMask::NONE,
                    ValidityMask::NONE,
                ],
            }),
        },
        Frame {
            stamp: stamp(Some(log_bins)),
            data: FrameData::Spec(SpecFrame {
                meas: MeasId(5),
                meta: SpecMeta {
                    peaks: None,
                    window: Window::Hann,
                    scale: LevelScale::Dbfs,
                    cal: CalStatus::Uncalibrated,
                    mic_curve: false,
                    mic_range: None,
                    smoothing: Some(SmoothingFraction::Sixth),
                    level: SpecLevel::Density,
                    math: Some(Box::new(MathState {
                        range: None,
                        operands: vec![
                            OperandState {
                                operand: Operand::Meas { meas: MeasId(3) },
                                status: OperandStatus::Included,
                            },
                            OperandState {
                                operand: Operand::Trace { trace: TraceId(8) },
                                status: OperandStatus::Mismatch,
                            },
                        ],
                        quantity: MathQuantity::LevelDifference,
                        phase: PhaseBasis::NoPhase,
                        align: None,
                    })),
                    bands: Some(Box::new(SpecBands {
                        bands: vec![
                            SpecBand {
                                window: Seconds(0.6826666666666666),
                                hop: Seconds(0.08533333333333333),
                                sole: Hz(202.875),
                                age: Some(Seconds(0.0)),
                            },
                            SpecBand {
                                window: Seconds(0.021333333333333333),
                                hop: Seconds(0.010666666666666666),
                                sole: Hz(6492.0),
                                age: None,
                            },
                        ],
                        unresolved: Unresolved {
                            resolution: Resolution::FortyEighth,
                            ranges: vec![FreqRange {
                                lo_hz: crate::units::Hz(7.8125),
                                hi_hz: Hz(101.5),
                            }],
                        },
                    })),
                    centres: vec![AudioCentre {
                        at: Hz(202.875),
                        age: Seconds(0.3413333333333333),
                        hop: Seconds(0.0853125),
                    }],
                    harmonics: Some(Box::new(SpecHarmonics {
                        f0: Hz(1000.0),
                        on_bin: false,
                        band: crate::model::FreqRange {
                            lo_hz: Hz(20.0),
                            hi_hz: Hz(20_000.0),
                        },
                        reading: HarmonicReading::Read {
                            fundamental: -12.5,
                            harmonics: vec![
                                HarmonicLevel {
                                    order: 2,
                                    level: Db(-80.25),
                                    floor: Db(-112.0),
                                    resolved: true,
                                    below: None,
                                },
                                HarmonicLevel {
                                    order: 3,
                                    level: Db(-110.5),
                                    floor: Db(-110.5),
                                    resolved: false,
                                    below: Some(Db(-110.5)),
                                },
                            ],
                            thd: Some(Db(-80.25)),
                            thd_bound: Some(Db(-80.0)),
                        },
                        lobe_kept: true,
                        louder: vec![crate::frame::LouderBin {
                            order: 2,
                            at: FreqRange {
                                lo_hz: Hz(1998.0),
                                hi_hz: Hz(1998.75),
                            },
                        }],
                        thd_n: ThdnReading::Read {
                            ratio: Db(-74.5),
                            f_fit: Hz(1000.25),
                            f_fit_sigma: Hz(0.5e-6),
                            close_in: 0.125,
                            below: None,
                        },
                    })),
                    // Every optional field set, to carry each on the wire; a daemon sends
                    // at most one of `harmonics`, `no_tone` and `noise`.
                    no_tone: Some(NoTone::SeveralTones),
                    noise: Some(Box::new(SpecNoise {
                        band: FreqRange {
                            lo_hz: Hz(20.0),
                            hi_hz: Hz(20_000.0),
                        },
                        reading: NoiseReading::Read { level: -98.25 },
                    })),
                },
                level: vec![-120.0, -20.0, f32::INFINITY, f32::NAN],
            }),
        },
        Frame {
            stamp: stamp(None),
            data: FrameData::Spl(SplFrame {
                meas: MeasId(4),
                meta: SplMeta {
                    scale: LevelScale::DbSpl,
                    weighting: Weighting::A,
                    time_weighting: TimeWeighting::Fast,
                    peak_weighting: PeakWeighting::C,
                    level: 94.1,
                    lmax: 101.3,
                    lmin: 40.2,
                    leq: 92.0,
                    lpeak: 112.7,
                    duration: Seconds(60.0),
                    cal: CalStatus::Verified {
                        calibrated_at: WallNs(1_789_000_000_000_000_000),
                        basis: CalBasis::Acoustic {
                            calibrator_level: DbSpl(114.0),
                        },
                    },
                    mic_curve: true,
                    position: Some(PositionCorrection {
                        level: Db(2.5),
                        peak: Db(1.5),
                    }),
                },
            }),
        },
        Frame {
            stamp: stamp(None),
            data: FrameData::Leq(Box::new(LeqFrame {
                meas: MeasId(4),
                meta: LeqMeta {
                    scale: LevelScale::DbSpl,
                    cal: CalStatus::Verified {
                        calibrated_at: WallNs(1_789_000_000_000_000_000),
                        basis: electrical_basis(),
                    },
                    mic_curve: false,
                    horizon: Seconds(60.0),
                    logged: 1800,
                    run: Some(LeqRun {
                        started_at: WallNs(1_790_000_000_000_000_000),
                        until: WallNs(1_790_001_810_000_000_000),
                        measured: Seconds(1790.0),
                        gaps: Seconds(20.0),
                        trimmed: false,
                        laeq: 97.8,
                        lceq: 110.25,
                        lzeq: 112.5,
                    }),
                    lcpeak: Some(LeqPeak {
                        level: 133.5,
                        judgement: LeqJudgement::Near,
                    }),
                    lafmax: None,
                    position: Some(PositionCorrection {
                        level: Db(2.5),
                        peak: Db(1.5),
                    }),
                },
                leq: vec![96.5, 99.25, 101.5],
                elapsed: vec![60.0, 1800.0, 600.0],
                measured: vec![60.0, 1790.0, 600.0],
                allowed: vec![f32::NAN, f32::NAN, 99.5],
                recover: vec![f32::NAN, 412.0, f32::NAN],
                least: vec![96.5, 99.25, 93.75],
                over_in: vec![f32::NAN, f32::NAN, 1948.5],
                flags: vec![
                    LeqFlags::NONE,
                    LeqFlags::LIMIT
                        .with(LeqFlags::JUDGED)
                        .with(LeqFlags::OVER)
                        .with(LeqFlags::CANNOT_RECOVER)
                        .with(LeqFlags::INCOMPLETE),
                    LeqFlags::LIMIT
                        .with(LeqFlags::JUDGED)
                        .with(LeqFlags::NEAR)
                        .with(LeqFlags::ON_COURSE),
                ],
            })),
        },
        Frame {
            stamp: stamp(None),
            data: FrameData::BandLeq(Box::new(band_leq_frame())),
        },
        Frame {
            stamp: stamp(None),
            data: FrameData::Levels(LevelsFrame {
                meas: MeasId(1),
                meta: LevelsMeta {
                    channels: vec![0, 1],
                },
                peak: vec![-0.1, -18.0],
                rms: vec![-12.0, -30.5],
                clip: vec![ClipFlags::CLIP.with(ClipFlags::HELD), ClipFlags::NONE],
            }),
        },
        Frame {
            stamp: FrameStamp {
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::StreamLevels(StreamLevelsFrame {
                meta: StreamLevelsMeta {
                    channels: vec![0, 1, 2, REMOTE_BASE, REMOTE_BASE + 1],
                    ballistic: Ballistic::Type1,
                    pairs: vec![PAIR_01],
                    sources: vec![
                        pair_source(),
                        LoudnessSourceMeta {
                            source: LoudnessSource::Input { channel: 2 },
                            since: WallNs(1_790_000_000_000_000_000),
                        },
                    ],
                    remote: vec![
                        RemoteLevels {
                            channel: REMOTE_BASE,
                            state: RemoteLevelState::Live {
                                reads: Detector::Vu,
                                face: MeterFace::Dbu {
                                    full_scale: Dbu(18.0),
                                },
                            },
                        },
                        RemoteLevels {
                            channel: REMOTE_BASE + 1,
                            state: RemoteLevelState::Absent {
                                reason: LevelAbsence::NoStream,
                            },
                        },
                    ],
                },
                pair_levels: vec![PairLevels {
                    correlation: Some(0.875),
                    quiet: None,
                }],
                loudness: vec![
                    pair_loudness(),
                    SourceLoudness {
                        momentary: Lufs(f64::NEG_INFINITY),
                        short_term: Lufs(f64::NEG_INFINITY),
                        integrated: None,
                        range: None,
                        max_momentary: Lufs(f64::NEG_INFINITY),
                        max_short_term: Lufs(f64::NEG_INFINITY),
                        max_true_peak: Dbtp(f64::NEG_INFINITY),
                        duration: Seconds(0.0),
                    },
                ],
                peak: vec![-6.0, -0.0625, f32::NEG_INFINITY, -9.0, f32::NAN],
                rms: vec![-18.5, -3.25, f32::NEG_INFINITY, -21.0, f32::NAN],
                clip: vec![
                    ClipFlags::NONE,
                    ClipFlags::HELD,
                    ClipFlags::NONE,
                    ClipFlags::NONE,
                    ClipFlags::NONE,
                ],
                ppm: vec![-7.5, -1.25, f32::NEG_INFINITY, -8.5, f32::NAN],
                true_peak: vec![-5.75, 0.5, f32::NEG_INFINITY, -8.5, f32::NAN],
                max: vec![-2.0, 0.25, f32::NEG_INFINITY, 0.75, f32::NAN],
                overs: vec![0, 3, 0, 2, 0],
            }),
        },
        Frame {
            stamp: FrameStamp {
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::StreamGonio(gonio_frame()),
        },
        Frame {
            stamp: FrameStamp {
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::SourceLevels(SourceLevelsFrame {
                meta: SourceLevelsMeta {
                    channels: vec![0, 1],
                    ballistic: Ballistic::Type1,
                    pairs: vec![PAIR_01],
                    sources: vec![pair_source()],
                    reads: vec![Detector::Type1, Detector::TruePeak],
                    faces: vec![
                        MeterFace::Dbfs,
                        MeterFace::DbSpl {
                            full_scale: DbSpl(127.5),
                        },
                    ],
                    sample_rate_hz: 96_000,
                    mark: Some(LevelsMark {
                        sample: SampleIndex(4_800_256),
                        system_ns: 1_790_000_000_123_456_789,
                        breaks: 1,
                        moves: 1,
                    }),
                },
                pair_levels: vec![PairLevels {
                    correlation: Some(0.875),
                    quiet: None,
                }],
                loudness: vec![pair_loudness()],
                peak: vec![-6.0, -0.0625],
                rms: vec![-18.5, -3.25],
                clip: vec![ClipFlags::NONE, ClipFlags::HELD],
                ppm: vec![-7.5, -1.25],
                true_peak: vec![-5.75, 0.5],
                max: vec![-2.0, 0.25],
                overs: vec![0, 3],
            }),
        },
        Frame {
            stamp: FrameStamp {
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::PreviewGonio(gonio_frame()),
        },
        Frame {
            stamp: FrameStamp {
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::PreviewLevels(PreviewLevelsFrame {
                meta: PreviewLevelsMeta {
                    backend: BackendKind::Jack,
                    device: DeviceId("jack".into()),
                    channels: vec![0, 1],
                    inputs: vec![
                        PreviewInput {
                            channel: 0,
                            kind: InputKind::Line,
                        },
                        PreviewInput {
                            channel: 1,
                            kind: InputKind::Line,
                        },
                    ],
                    pairs: vec![Pair {
                        left: 0,
                        right: 1,
                        name: None,
                    }],
                    ballistic: Ballistic::TruePeak,
                    sources: vec![pair_source()],
                },
                pair_levels: vec![PairLevels {
                    correlation: None,
                    quiet: Some(QuietSide::Both),
                }],
                loudness: vec![pair_loudness()],
                peak: vec![-12.0, -40.5],
                rms: vec![-20.0, -52.25],
                clip: vec![ClipFlags::NONE, ClipFlags::CLIP],
                ppm: vec![-11.75, -40.25],
                true_peak: vec![-11.75, -40.25],
                max: vec![-3.0, -38.0],
                overs: vec![1, 0],
            }),
        },
        Frame {
            stamp: stamp(None),
            data: FrameData::Timing(TimingMeta {
                status: timing(),
                window: Some(TimingWindow {
                    capture_start: SampleIndex(96_000),
                    offset: Some(Samples(312)),
                    psr: Some(Db(24.0)),
                    loopback: Dbfs(-20.5),
                    stimulus: Dbfs(-20.0),
                }),
            }),
        },
        Frame {
            stamp: FrameStamp {
                grid_id: None,
                protection: ProtectionFlags::NONE,
                ..stamp(None)
            },
            data: FrameData::Ka(KaMeta {
                rev: Rev(40),
                daemon_wall_ns: WallNs(1_790_000_000_123_456_789),
                timing: TimingState::Locked {
                    offset: Samples(312),
                },
                generator: GenSummary {
                    armed: true,
                    firing: true,
                },
                health: DaemonHealth {
                    host: "pupu".into(),
                    cpu: Some(0.25),
                    memory: Some(142_000_128),
                    audio: Some(AudioHealth {
                        load: Some(0.125),
                        peak: Some(0.5),
                        xruns: 3,
                        fanout: Some(ThreadLoad {
                            load: 0.25,
                            peak: Some(0.625),
                        }),
                        jobs: Some(ThreadLoad {
                            load: 0.375,
                            peak: None,
                        }),
                        queue: Some(0.0625),
                        busiest: Some(Busiest {
                            owner: LoadOwner::Job,
                            share: 0.375,
                        }),
                        lost_blocks: 12,
                        dropped_blocks: 5,
                        late_handoffs: 2,
                        discontinuities: 4,
                        last_discontinuity: Some(WallNs(1_790_000_000_000_000_000)),
                    }),
                },
            }),
        },
    ]
}

/// A band meter's frame at night, three windows (50 and 63 Hz LZeq 60 min, 1 kHz LAeq 15
/// min): 63 Hz over and cannot recover, 50 Hz on course, 1 kHz under its limit.
/// A goniometer frame of one pair: a mono 1 kHz tone (every point on the vertical axis) at a
/// pair magnitude of −6 dBFS, the picker's phase walking the tone.
pub fn gonio_frame() -> GonioFrame {
    let points = (0..GONIO_POINTS)
        .map(|i| {
            let phase = i as f64 * 2.0 * std::f64::consts::PI * 7.0 / GONIO_POINTS as f64;
            [0, (127.0 * phase.sin()).round() as i8]
        })
        .collect();
    GonioFrame {
        pairs: vec![GonioPair {
            left: 0,
            right: 1,
            gain_dbfs: -6.0,
            points,
        }],
    }
}

pub(super) fn band_leq_frame() -> BandLeqFrame {
    let nan = f32::NAN;
    let judged = LeqFlags::LIMIT.with(LeqFlags::JUDGED);
    BandLeqFrame {
        meas: MeasId(4),
        meta: BandLeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Verified {
                calibrated_at: WallNs(1_789_000_000_000_000_000),
                basis: electrical_basis(),
            },
            mic_curve: true,
            horizon: Seconds(60.0),
            correction: Db(5.0),
            limits_from: BandLimitPlace::Transferred,
            windows: vec![
                BandWindowState {
                    band: Hz(50.0),
                    duration: Seconds(3600.0),
                    weighting: Weighting::Z,
                    elapsed: Seconds(1800.0),
                    measured: Seconds(1790.0),
                    period: Some(BandPeriod::Night),
                    period_after_horizon: Some(BandPeriod::Night),
                    severity: Some(0),
                },
                BandWindowState {
                    band: Hz(63.0),
                    duration: Seconds(3600.0),
                    weighting: Weighting::Z,
                    elapsed: Seconds(1800.0),
                    measured: Seconds(1790.0),
                    period: None,
                    period_after_horizon: None,
                    severity: Some(1),
                },
                BandWindowState {
                    band: Hz(1000.0),
                    duration: Seconds(900.0),
                    weighting: Weighting::A,
                    elapsed: Seconds(900.0),
                    measured: Seconds(900.0),
                    period: Some(BandPeriod::Night),
                    period_after_horizon: Some(BandPeriod::Day),
                    severity: None,
                },
            ],
            predicted: Some(PredictedLeq {
                duration: Seconds(3600.0),
                estimate: 23.5,
                at_most: 27.25,
                limit: Some(DbSpl(25.0)),
                judgement: LeqJudgement::Near,
            }),
        },
        leq: vec![58.0, 62.5, 40.0],
        limit: vec![60.0, 58.0, 46.5],
        allowed: vec![59.5, nan, 49.0],
        recover: vec![nan, 412.0, nan],
        flags: vec![
            judged.with(LeqFlags::NEAR).with(LeqFlags::ON_COURSE),
            judged.with(LeqFlags::OVER).with(LeqFlags::CANNOT_RECOVER),
            judged,
        ],
    }
}
