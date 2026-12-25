//! A dynamics run's step table as served: its rows, and what they say taken together
//! ([`ac2_core::dynamics::judge`]).

use ac2_core::dynamics::Time;
use ac2_core::dynamics::judge::{
    Baseline, JudgedRow, JudgedStep, Judgement, LevelSays, Reduction, judge,
};
use ac2_proto::model::{
    DynamicsBaseline, DynamicsInfo, DynamicsInput, DynamicsJudged, DynamicsLevelJudged,
    DynamicsLevelSays, DynamicsReduction, DynamicsRow, DynamicsStepJudged, DynamicsTable,
    DynamicsTime,
};
use ac2_proto::units::{Db, Dbfs};

/// The step table of a run.
pub fn table(info: &DynamicsInfo, inputs: &[DynamicsInput]) -> DynamicsTable {
    let steps: Vec<JudgedStep> = info
        .steps
        .iter()
        .map(|s| JudgedStep {
            level_dbfs: s.level.0,
            burst_s: s.burst.0,
            recovered: s.recovered,
        })
        .collect();
    let judged = |i: &DynamicsInput| {
        let rows: Vec<JudgedRow> = i.rows.iter().map(row).collect();
        served(judge(&steps, &rows))
    };
    DynamicsTable {
        info: info.clone(),
        inputs: inputs.to_vec(),
        judged: inputs.iter().map(judged).collect(),
    }
}

fn row(r: &DynamicsRow) -> JudgedRow {
    JudgedRow {
        gr_end: r.gr_end.map(|g| g.0),
        gr_settled: r.gr_settled.map(|g| g.0),
        attack_tau: time(r.attack_tau),
        attack_2db: time(r.attack_2db),
        settle_0_5db: time(r.settle_0_5db),
        release_tau: time(r.release_tau),
        recovery_2db: time(r.recovery_2db),
        recovery_0_5db: time(r.recovery_0_5db),
        drift: r.drift.map(|d| d.0),
    }
}

fn time(t: DynamicsTime) -> Time {
    match t {
        DynamicsTime::Seconds { value } => Time::Seconds(value.0),
        DynamicsTime::WithinPeriod => Time::WithinPeriod,
        DynamicsTime::CantTell => Time::CantTell,
        DynamicsTime::NoGainReduction => Time::NoGainReduction,
    }
}

fn served(j: Judgement) -> DynamicsJudged {
    DynamicsJudged {
        steps: j
            .steps
            .into_iter()
            .map(|(b, flagged)| DynamicsStepJudged {
                baseline: match b {
                    Baseline::Steady => DynamicsBaseline::Steady,
                    Baseline::Moved(d) => DynamicsBaseline::Moved { drift: Db(d) },
                    Baseline::NotRecovered => DynamicsBaseline::NotRecovered,
                    Baseline::CantTell => DynamicsBaseline::CantTell,
                },
                flagged,
            })
            .collect(),
        levels: j
            .levels
            .into_iter()
            .map(|(level, says)| DynamicsLevelJudged {
                level: Dbfs(level),
                says: match says {
                    LevelSays::NoSignal => DynamicsLevelSays::NoSignal,
                    LevelSays::CantTell => DynamicsLevelSays::CantTell,
                    LevelSays::NoGainReduction => DynamicsLevelSays::NoGainReduction,
                    LevelSays::GainReduction => DynamicsLevelSays::GainReduction,
                },
            })
            .collect(),
        reduction: match j.reduction {
            Reduction::None => DynamicsReduction::None,
            Reduction::Ringing(above) => DynamicsReduction::Ringing { above: Db(above) },
            Reduction::Reached {
                gr_db,
                level_dbfs,
                settled,
            } => DynamicsReduction::Reached {
                gr: Db(gr_db),
                level: Dbfs(level_dbfs),
                settled,
            },
        },
    }
}
