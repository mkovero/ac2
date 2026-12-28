//! The SPL meter: its settings, the measurement, and its logs and history.

use super::state::light_cue;
use crate::model::*;
use crate::units::*;

/// An SPL meter with two Leq windows, one limited.
pub fn spl_config() -> SplConfig {
    SplConfig {
        cue: Some(Box::new(light_cue())),
        input: 1,
        weighting: Weighting::A,
        time_weighting: TimeWeighting::Fast,
        peak_weighting: PeakWeighting::C,
        leq: LeqConfig {
            windows: vec![
                LeqWindow::minutes(1, Weighting::A),
                LeqWindow {
                    cue: None,
                    duration: Seconds(1800.0),
                    weighting: Weighting::A,
                    limit: Some(DbSpl(99.0)),
                    warn_margin: Db(3.0),
                },
            ],
            horizon: Seconds(60.0),
            peaks: PeakLimits {
                lcpeak: Some(PeakLimit {
                    cue: None,
                    limit: DbSpl(135.0),
                    warn_margin: Db(3.0),
                }),
                lafmax: None,
            },
        },
        position: Some(PositionCorrection {
            level: Db(2.5),
            peak: Db(1.5),
        }),
        bands: Some(Box::new(band_leq_config())),
    }
}

/// A band meter on the `finland-545-lf` limits with a transfer of every band status and a
/// §13 impulse correction in force.
pub fn band_leq_config() -> BandLeqConfig {
    let mut bands = [BandTransferBand::Missing; BAND_COUNT];
    bands[0] = BandTransferBand::Unchecked {
        attenuation: Db(20.0),
    };
    bands[1] = BandTransferBand::Clean {
        attenuation: Db(25.5),
    };
    bands[2] = BandTransferBand::Corrected {
        attenuation: Db(30.0),
        margin: Db(5.5),
    };
    bands[3] = BandTransferBand::Unusable { at_least: Db(35.0) };
    let mut cfg = BandLeqPreset::Finland545Lf.apply(None);
    cfg.windows.push(BandWindow {
        cue: Some(Box::new(light_cue())),
        band: Hz(1000.0),
        duration: Seconds(900.0),
        weighting: Weighting::A,
        limit: Some(DbSpl(30.5)),
        day_offset: None,
        warn_margin: Db(2.0),
    });
    BandLeqConfig {
        correction: BandCorrection {
            impulse: ImpulseCorrection::Plus5,
            tonal: TonalCorrection::None,
        },
        transfer: Some(BandTransferSet {
            place: "flat 4 bedroom".into(),
            measured_at: WallNs(1_789_500_000_000_000_000),
            origin: TransferOrigin::Measured,
            bands,
        }),
        ..cfg
    }
}

/// A running SPL meter.
pub fn spl_measurement() -> Measurement {
    Measurement {
        id: MeasId(4),
        config: MeasConfig {
            scope: crate::model::MeasScope::Session,
            name: "FOH SPL".into(),
            kind: MeasKind::Spl {
                config: spl_config(),
            },
            stimulus: None,
        },
        config_rev: Rev(40),
        edit_rev: Rev(40),
        rev: Rev(40),
        running: true,
        grid_id: None,
        colour: None,
        layout: None,
        offset: Db(0.0),
        polarity: Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

pub(super) fn spl_log() -> SplLog {
    SplLog {
        meas: MeasId(4),
        started_at: Some(WallNs(1_790_000_000_000_000_000)),
        windows: vec![
            LeqWindowState {
                duration: Seconds(60.0),
                weighting: Weighting::A,
                judgement: LeqJudgement::NoLimit,
                since: WallNs(1_790_000_000_000_000_000),
            },
            LeqWindowState {
                duration: Seconds(1800.0),
                weighting: Weighting::A,
                judgement: LeqJudgement::Over,
                since: WallNs(1_790_000_600_000_000_000),
            },
        ],
        peaks: PeakStates {
            lcpeak: LeqPeakState {
                judgement: LeqJudgement::Near,
                since: WallNs(1_790_000_500_000_000_000),
            },
            lafmax: LeqPeakState {
                judgement: LeqJudgement::NoLimit,
                since: WallNs(1_790_000_000_000_000_000),
            },
        },
        alarms: vec![
            LeqAlarm {
                at: WallNs(1_790_000_600_000_000_000),
                subject: AlarmSubject::Window {
                    duration: Seconds(1800.0),
                    weighting: Weighting::A,
                },
                kind: LeqAlarmKind::Over,
                level: DbSpl(99.25),
                limit: DbSpl(99.0),
                position: Some(Db(2.5)),
            },
            LeqAlarm {
                at: WallNs(1_790_000_610_000_000_000),
                subject: AlarmSubject::Peak {
                    quantity: PeakQuantity::LcPeak,
                },
                kind: LeqAlarmKind::Recovered,
                level: DbSpl(133.5),
                limit: DbSpl(135.0),
                position: None,
            },
            LeqAlarm {
                at: WallNs(1_790_000_620_000_000_000),
                subject: AlarmSubject::Band {
                    duration: Seconds(3600.0),
                    weighting: Weighting::Z,
                    nominal: Hz(63.0),
                },
                kind: LeqAlarmKind::Over,
                level: DbSpl(82.5),
                limit: DbSpl(80.0),
                position: None,
            },
            LeqAlarm {
                at: WallNs(1_790_000_630_000_000_000),
                subject: AlarmSubject::Predicted,
                kind: LeqAlarmKind::Over,
                level: DbSpl(26.5),
                limit: DbSpl(25.0),
                position: None,
            },
        ],
    }
}

pub(super) fn spl_history() -> SplHistory {
    SplHistory {
        meas: MeasId(4),
        windows: vec![
            LeqWindow::minutes(1, Weighting::A),
            LeqWindow {
                limit: Some(DbSpl(99.0)),
                ..LeqWindow::minutes(30, Weighting::A)
            },
        ],
        scale: LevelScale::DbSpl,
        step_s: 1,
        first_second: Some(0),
        last_second: Some(121),
        log_start: Some(WallNs(1_790_000_000_000_000_000)),
        log_until: Some(WallNs(1_790_000_122_000_000_000)),
        second: vec![120, 121],
        at: vec![
            WallNs(1_790_000_121_000_000_000),
            WallNs(1_790_000_122_000_000_000),
        ],
        leq: vec![vec![98.5, 99.75], vec![99.0, 99.25]],
        over: vec![vec![false, false], vec![false, true]],
    }
}

pub(super) fn spl_band_history() -> SplBandHistory {
    let id = |band, seconds, weighting| BandWindowId {
        band: Hz(band),
        duration: Seconds(seconds),
        weighting,
    };
    SplBandHistory {
        meas: MeasId(4),
        windows: vec![
            id(63.0, 3600.0, Weighting::Z),
            id(1000.0, 60.0, Weighting::A),
        ],
        scale: LevelScale::DbSpl,
        step_s: 1,
        first_second: Some(0),
        last_second: Some(121),
        log_start: Some(WallNs(1_790_000_000_000_000_000)),
        log_until: Some(WallNs(1_790_000_122_000_000_000)),
        second: vec![120, 121],
        at: vec![
            WallNs(1_790_000_121_000_000_000),
            WallNs(1_790_000_122_000_000_000),
        ],
        leq: vec![vec![91.5, 92.25], vec![70.0, 70.5]],
        limit: vec![vec![97.0, 92.0], vec![f32::NAN, f32::NAN]],
        over: vec![vec![false, true], vec![false, false]],
    }
}

pub(super) fn spl_band_log() -> SplBandLog {
    let mut levels = [None; BAND_COUNT];
    levels[0] = Some(71.25);
    levels[5] = Some(80.5);
    let mut average = [None; BAND_COUNT];
    average[0] = Some(DbSpl(70.75));
    average[5] = Some(DbSpl(80.0));
    SplBandLog {
        meas: MeasId(4),
        from: WallNs(1_789_500_000_000_000_000),
        until: WallNs(1_789_500_030_000_000_000),
        step: Some(10),
        average: BandLogAverage {
            seconds: 30,
            measured: Seconds(29.5),
            uncalibrated: 0,
            levels: Some(average),
        },
        rows: vec![BandLogSecond {
            second: 3_600,
            run: 2,
            start: WallNs(1_789_500_000_000_000_000),
            clock: LogClock::COUNTED_BACK,
            gap: Some(LogGap::Unknown),
            measured: Seconds(1.0),
            utc_offset_s: 10_800,
            period: Some(BandPeriod::Night),
            correction: Db(5.0),
            sensitivity: Some(Db(120.0)),
            levels,
        }],
    }
}

pub(super) fn spl_log_page() -> SplLogPage {
    SplLogPage {
        meas: MeasId(4),
        started_at: WallNs(1_790_000_000_000_000_000),
        curve: LogCurve::Applied {
            label: "90°".into(),
            fingerprint: "90b1c2d3e4f50617".into(),
        },
        from: 120,
        total: 122,
        rows: vec![
            SplLogRow {
                second: 120,
                run: 1,
                start: WallNs(1_790_000_120_000_000_000),
                clock: LogClock::CORRECTED,
                gap: Some(LogGap::Known),
                measured: Seconds(1.0),
                laeq: Dbfs(-26.5),
                lceq: Dbfs(-24.25),
                lzeq: Dbfs(-23.0),
                lcpeak: Dbfs(-8.5),
                lafmax: Dbfs(-18.25),
                sensitivity: Some(Db(120.0)),
                position: Some(PositionCorrection {
                    level: Db(2.5),
                    peak: Db(1.5),
                }),
            },
            SplLogRow {
                second: 121,
                run: 1,
                start: WallNs(1_790_000_121_000_000_000),
                clock: LogClock::NOT_CORRECTED_AGREES,
                gap: None,
                measured: Seconds(0.5),
                laeq: Dbfs(f64::NEG_INFINITY),
                lceq: Dbfs(-90.0),
                lzeq: Dbfs(-80.0),
                lcpeak: Dbfs(-70.0),
                lafmax: Dbfs(f64::NEG_INFINITY),
                sensitivity: None,
                position: None,
            },
        ],
    }
}
