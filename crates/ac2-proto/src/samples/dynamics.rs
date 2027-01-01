//! Dynamics measurements, runs and traces.

use crate::model::*;
use crate::units::*;

use super::builders::edit;
use super::traces::trace_meta;

pub(super) fn dynamics_config() -> DynamicsConfig {
    DynamicsConfig {
        reference_input: 6,
        measurement_inputs: vec![4, 5],
        outputs: vec![2, 3, 4],
        carrier: Hz(1000.0),
        onset: DynamicsOnset::Zero,
        pilot: Dbfs(-33.0),
        bursts: vec![Dbfs(-8.0), Dbfs(0.0)],
        durations: vec![Seconds(0.001), Seconds(0.1)],
        rest_max: Seconds(30.0),
    }
}

/// A dynamics measurement: settings only, never running.
pub fn dynamics_measurement() -> Measurement {
    Measurement {
        id: MeasId(12),
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "Studer VCA".into(),
            kind: MeasKind::Dynamics {
                config: dynamics_config(),
            },
            stimulus: None,
        },
        config_rev: Rev(70),
        edit_rev: Rev(70),
        rev: Rev(70),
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

pub(super) fn dynamics_run() -> DynamicsRun {
    DynamicsRun {
        id: DynamicsId(2),
        meas: MeasId(12),
        owner: ClientId("alice".into()),
        name: "Run 1".into(),
        reference_input: 6,
        measurement_inputs: vec![4, 5],
        outputs: vec![2, 3, 4],
        carrier: Hz(1000.0),
        onset: DynamicsOnset::Peak,
        pilot: Dbfs(-33.0),
        bursts: vec![Dbfs(-8.0), Dbfs(0.0)],
        durations: vec![Seconds(0.001), Seconds(0.1)],
        rest_max: Seconds(30.0),
        rests_from: Some(TraceId(14)),
        longest: Seconds(124.1),
        status: DynamicsStatus::Done { trace: TraceId(15) },
        started_at: WallNs(1_790_000_000_000_000_000),
        clocks_lost: Vec::new(),
    }
}

pub(super) fn dynamics_failed() -> DynamicsRun {
    DynamicsRun {
        status: DynamicsStatus::Failed {
            reason: DynamicsFailure::PilotNotBelowThreshold,
            msg: "pilot is not below threshold".into(),
        },
        rests_from: None,
        ..dynamics_run()
    }
}

pub(super) fn dynamics_playing() -> DynamicsRun {
    DynamicsRun {
        status: DynamicsStatus::Playing {
            step: 3,
            steps: 4,
            phase: DynamicsPhase::Rest,
        },
        ..dynamics_run()
    }
}

pub(super) fn dynamics_meta() -> TraceMeta {
    TraceMeta {
        id: TraceId(15),
        edit: TraceEdit {
            owner: TraceOwner::Meas { meas: MeasId(12) },
            ..edit()
        },
        kind: TraceKind::Dynamics,
        source: TraceSource::Dynamics {
            meas: MeasId(12),
            meas_name: "Studer VCA".into(),
            run: DynamicsId(2),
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

fn harmonics(first: DynamicsLevel) -> DynamicsHarmonics {
    DynamicsHarmonics {
        h: [
            first,
            DynamicsLevel::BelowFloor,
            DynamicsLevel::CantTell,
            DynamicsLevel::BelowFloor,
        ],
        thd: first,
    }
}

pub fn dynamics_data() -> DynamicsData {
    let level = |v| DynamicsLevel::Db { value: Db(v) };
    let row = DynamicsRow {
        gr_end: Some(Db(7.5)),
        gr_settled: Some(Db(8.0)),
        settled: true,
        attack_tau: DynamicsTime::Seconds {
            value: Seconds(0.0018),
        },
        attack_2db: DynamicsTime::WithinPeriod,
        settle_0_5db: DynamicsTime::CantTell,
        overshoot: Some(DynamicsOvershoot {
            level: Db(3.25),
            at: Seconds(0.00025),
            reference: Db(0.125),
        }),
        release_tau: DynamicsTime::Seconds {
            value: Seconds(2.75),
        },
        recovery_2db: DynamicsTime::NoGainReduction,
        recovery_0_5db: DynamicsTime::Seconds {
            value: Seconds(9.5),
        },
        harmonics: DynamicsWindows {
            attack: harmonics(level(-41.5)),
            settled: harmonics(DynamicsLevel::BelowFloor),
            release: harmonics(level(-60.0)),
            rest: harmonics(DynamicsLevel::CantTell),
        },
        thump_start: DynamicsThump {
            peak: level(-38.0),
            rms: DynamicsLevel::BelowFloor,
        },
        thump_end: DynamicsThump {
            peak: DynamicsLevel::CantTell,
            rms: DynamicsLevel::CantTell,
        },
        drift: Some(Db(-0.0625)),
    };
    let h_db = [-40.5, f32::NAN, -70.0, f32::NAN];
    let mut edges = DynamicsEdges::default();
    edges.start.push(-0.05, 0.0, h_db, Some(-40.25));
    edges.start.push(0.00025, 4.5, h_db, Some(-40.25));
    edges.end.push(0.5, 1.25, h_db, Some(-40.25));
    DynamicsData {
        info: DynamicsInfo {
            sample_rate_hz: Hz(48_000.0),
            carrier: Hz(1000.0),
            period: 48,
            onset: DynamicsOnset::Peak,
            pilot: Dbfs(-33.0),
            bursts: vec![Dbfs(-8.0)],
            durations: vec![Seconds(0.001)],
            rest_max: Seconds(30.0),
            replayed: false,
            reference_input: 6,
            steps: vec![DynamicsStep {
                level: Dbfs(-8.0),
                burst: Seconds(0.001),
                rest: Seconds(4.5),
                recovered: true,
            }],
        },
        inputs: vec![DynamicsInput {
            input: 4,
            name: "VCA L".into(),
            delay: Some(Seconds(0.0000625)),
            g0: Some(Db(-0.25)),
            rows: vec![row],
        }],
        envelopes: vec![vec![edges]],
    }
}

/// The sample run's table, `judged` as the daemon works it out from its one step.
pub fn dynamics_table() -> DynamicsTable {
    let d = dynamics_data();
    DynamicsTable {
        info: d.info,
        inputs: d.inputs,
        judged: vec![DynamicsJudged {
            steps: vec![DynamicsStepJudged {
                baseline: DynamicsBaseline::Steady,
                flagged: false,
            }],
            levels: vec![DynamicsLevelJudged {
                level: Dbfs(-8.0),
                says: DynamicsLevelSays::GainReduction,
            }],
            reduction: DynamicsReduction::Reached {
                gr: Db(8.0),
                level: Dbfs(-8.0),
                settled: true,
            },
        }],
    }
}

/// Every word a judgement can have. Its shape alone: no run of one step says all of them.
pub(super) fn dynamics_table_in_every_word() -> DynamicsTable {
    use DynamicsBaseline as B;
    use DynamicsLevelSays as L;
    let judged = |reduction| DynamicsJudged {
        steps: [
            (B::Moved { drift: Db(-0.85) }, true),
            (B::NotRecovered, true),
            (B::CantTell, false),
        ]
        .map(|(baseline, flagged)| DynamicsStepJudged { baseline, flagged })
        .to_vec(),
        levels: [
            (-26.0, L::NoSignal),
            (-20.0, L::CantTell),
            (-14.0, L::NoGainReduction),
            (-8.0, L::GainReduction),
        ]
        .map(|(l, says)| DynamicsLevelJudged {
            level: Dbfs(l),
            says,
        })
        .to_vec(),
        reduction,
    };
    let mut t = dynamics_table();
    t.inputs.push(t.inputs[0].clone());
    t.judged = vec![
        judged(DynamicsReduction::None),
        judged(DynamicsReduction::Ringing { above: Db(2.875) }),
    ];
    t
}
