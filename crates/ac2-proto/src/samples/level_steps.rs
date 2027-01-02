//! Level-steps measurements, runs and traces.

use crate::model::*;
use crate::units::*;

use super::builders::edit;
use super::traces::trace_meta;

pub(super) fn level_steps_config() -> LevelStepsConfig {
    LevelStepsConfig {
        reference_input: 10,
        measurement_inputs: vec![4, 5],
        outputs: vec![4, 5],
        frequencies: vec![Hz(1000.0), Hz(100.0)],
        levels: vec![Dbfs(-40.0), Dbfs(-20.0), Dbfs(-3.0)],
        dwell: Seconds(2.0),
    }
}

/// A level-steps measurement: settings only, never running.
pub fn level_steps_measurement() -> Measurement {
    Measurement {
        id: MeasId(13),
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "Rack L steps".into(),
            kind: MeasKind::LevelSteps {
                config: level_steps_config(),
            },
            stimulus: None,
        },
        config_rev: Rev(71),
        edit_rev: Rev(71),
        rev: Rev(71),
        running: false,
        grid_id: None,
        colour: Some(ColourFamily::Neutral),
        layout: None,
        offset: Db(0.0),
        polarity: Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

pub(super) fn level_steps_run() -> LevelStepsRun {
    LevelStepsRun {
        id: LevelStepsId(3),
        meas: MeasId(13),
        owner: ClientId("alice".into()),
        name: "Run 1".into(),
        reference_input: 10,
        measurement_inputs: vec![4, 5],
        outputs: vec![4, 5],
        played: vec![Hz(999.755_859_375), Hz(99.609_375)],
        levels: vec![Dbfs(-40.0), Dbfs(-20.0), Dbfs(-3.0)],
        dwell: Seconds(2.0),
        status: LevelStepsStatus::Done { trace: TraceId(16) },
        started_at: WallNs(1_790_000_000_000_000_000),
        clocks_lost: Vec::new(),
    }
}

pub(super) fn level_steps_playing() -> LevelStepsRun {
    LevelStepsRun {
        status: LevelStepsStatus::Playing { step: 2, steps: 6 },
        ..level_steps_run()
    }
}

pub(super) fn level_steps_failed() -> LevelStepsRun {
    LevelStepsRun {
        status: LevelStepsStatus::Failed {
            reason: LevelStepsFailure::Stopped,
            msg: "stopped".into(),
            trace: Some(TraceId(16)),
        },
        ..level_steps_run()
    }
}

pub(super) fn level_steps_meta() -> TraceMeta {
    TraceMeta {
        id: TraceId(16),
        edit: TraceEdit {
            owner: TraceOwner::Meas { meas: MeasId(13) },
            ..edit()
        },
        kind: TraceKind::LevelSteps,
        source: TraceSource::LevelSteps {
            meas: MeasId(13),
            meas_name: "Rack L steps".into(),
            run: LevelStepsId(3),
            number: 1,
            epoch: StreamEpoch(2),
        },
        depth: None,
        lf_window: None,
        spectrum: None,
        cal: CalState::Uncalibrated,
        ..trace_meta()
    }
}

/// A level-steps table: two inputs, the run stopped after three of its six steps.
pub fn level_steps_data() -> LevelStepsData {
    let row = |level: f64, thd: StepLevel, clipped| LevelStepRow {
        reference: Dbfs(level),
        measured: Dbfs(level - 28.0),
        gain: Db(-28.0),
        thd,
        thd_n: StepLevel::Db { value: Db(-60.5) },
        clipped,
    };
    let rows = vec![
        row(-40.0, StepLevel::BelowFloor { bound: Db(-92.0) }, false),
        row(-20.0, StepLevel::Db { value: Db(-71.25) }, false),
        LevelStepRow {
            thd_n: StepLevel::CantTell,
            ..row(-3.0, StepLevel::CantTell, true)
        },
    ];
    LevelStepsData {
        info: LevelStepsInfo {
            sample_rate_hz: Hz(48_000.0),
            fft: 16384,
            band: FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            dwell: Seconds(2.0),
            reference_input: 10,
            planned: 6,
            steps: [-40.0, -20.0, -3.0]
                .into_iter()
                .map(|l| LevelStep {
                    freq: Hz(999.755_859_375),
                    level: Dbfs(l),
                })
                .collect(),
        },
        inputs: vec![
            LevelStepsInput {
                input: 4,
                name: "Input 5".into(),
                kind: SweepInputKind::Line,
                remote: false,
                rows: rows.clone(),
            },
            LevelStepsInput {
                input: 32769,
                name: "pupu in 6".into(),
                kind: SweepInputKind::Line,
                remote: true,
                rows,
            },
        ],
    }
}
