//! Progress of a multi-step operation the daemon runs for the operator (a set of sweeps):
//! what runs, which step it is on, how far it is and roughly how long is left.
//!
//! The daemon reports only the step in progress; the time within a step is the client's
//! own count since it saw that step begin, so the bar and the time left are estimates that
//! snap back to the truth at every step.

use ac2_proto::model::{SweepRun, SweepStatus};
use ac2_proto::units::Dbfs;

use crate::format;

/// One running operation as the progress strip shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// What runs: `sweep "Sweep 3"`.
    pub title: String,
    /// Where it is: `sweep 1 of 2`, `level 2 of 4 · −30.0 dBFS · sweep 1 of 1`,
    /// `analysing…`.
    pub step: String,
    /// How far, 0 … 1.
    pub fraction: f32,
    /// What it plays: `−20.0 dBFS`; a run of several levels while it analyses,
    /// `4 levels −40.0 … −10.0 dBFS`.
    pub detail: String,
    /// Time left while it plays: `about 4 s left`; `None` once nothing is left to play.
    pub remaining: Option<String>,
    /// The Stop button's hover: what a stop leaves of the run.
    pub stop_tip: &'static str,
}

/// Time left, rounded up to whole seconds: `about 4 s left`, `about 1 min 05 s left`,
/// `finishing` under half a second.
pub fn remaining(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.5 {
        return "finishing".into();
    }
    let s = seconds.ceil() as u64;
    if s < 60 {
        format!("about {s} s left")
    } else {
        format!("about {} min {:02} s left", s / 60, s % 60)
    }
}

/// A sweep's levels as one text: `−20.0 dBFS`; several, first and last as played,
/// `4 levels −40.0 … −10.0 dBFS`.
pub fn sweep_levels(levels: &[Dbfs]) -> String {
    match levels {
        [] => format::NO_VALUE.to_string(),
        [l] => format::dbfs(l.0),
        [first, .., last] => format!(
            "{} levels {} … {}",
            levels.len(),
            format::signed(first.0, 1),
            format::dbfs(last.0)
        ),
    }
}

/// A sweep run's progress, `in_step_s` seconds after the client saw its current step
/// begin; `None` once it is stored or failed.
pub fn sweep(run: &SweepRun, in_step_s: f64) -> Option<Progress> {
    let title = format!("sweep {:?}", run.name);
    let n = run.repeats.max(1);
    let levels = u8::try_from(run.levels.len().max(1)).unwrap_or(u8::MAX);
    let stop_tip = if levels > 1 {
        "Fades out and disarms; the finished levels are kept"
    } else {
        "Fades out, disarms and discards this run"
    };
    match run.status {
        SweepStatus::Playing { level, repeat } => {
            let lv = level.clamp(1, levels);
            let k = repeat.clamp(1, n);
            let level_db = run
                .levels
                .get(usize::from(lv - 1))
                .map_or(f64::NAN, |l| l.0);
            // Each repeat is the sweep and the silence its tail and room decay need.
            let period = (run.sweep_duration.0 + run.post_roll.0).max(0.0);
            let within = if period > 0.0 {
                (in_step_s.max(0.0) / period).min(1.0)
            } else {
                1.0
            };
            let total = f64::from(levels) * f64::from(n);
            let played = f64::from(lv - 1) * f64::from(n) + f64::from(k - 1);
            let fraction = ((played + within) / total) as f32;
            let left = (total - played - 1.0) * period + period * (1.0 - within);
            let step = if levels > 1 {
                format!(
                    "level {lv} of {levels} · {} · sweep {k} of {n}",
                    format::dbfs(level_db)
                )
            } else {
                format!("sweep {k} of {n}")
            };
            Some(Progress {
                title,
                detail: format::dbfs(level_db),
                step,
                fraction,
                remaining: Some(remaining(left)),
                stop_tip,
            })
        }
        SweepStatus::Analysing => Some(Progress {
            title,
            detail: sweep_levels(&run.levels),
            step: "analysing…".into(),
            fraction: 1.0,
            remaining: None,
            stop_tip,
        }),
        SweepStatus::Done { .. } | SweepStatus::Failed { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::{EssSpec, SweepFailure};
    use ac2_proto::units::{ClientId, Dbfs, Hz, Seconds, SweepId, TraceId, WallNs};

    fn run(status: SweepStatus) -> SweepRun {
        SweepRun {
            id: SweepId(1),
            meas: ac2_proto::units::MeasId(1),
            owner: ClientId("ui".into()),
            name: "Sweep 3".into(),
            reference_input: 0,
            measurement_inputs: vec![1],
            crosstalk_inputs: Vec::new(),
            outputs: vec![0],
            levels: vec![Dbfs(-20.0)],
            sweep: EssSpec {
                start: Hz(20.0),
                end: Hz(20_000.0),
                duration: Seconds(2.0),
                fade_in: Seconds(0.0),
                fade_out: Seconds(0.0),
            },
            sweep_duration: Seconds(2.0),
            post_roll: Seconds(1.0),
            repeats: 2,
            gate: None,
            lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
            resolution: ac2_proto::model::Resolution::FortyEighth,
            status,
            started_at: WallNs(0),
            clocks_lost: Vec::new(),
        }
    }

    #[test]
    fn steps_bar_and_time_left() {
        let p = sweep(
            &run(SweepStatus::Playing {
                level: 1,
                repeat: 1,
            }),
            0.0,
        )
        .expect("running");
        assert_eq!(p.title, "sweep \"Sweep 3\"");
        assert_eq!(p.step, "sweep 1 of 2");
        assert_eq!(p.fraction, 0.0);
        assert_eq!(p.remaining.as_deref(), Some("about 6 s left"));

        let p = sweep(
            &run(SweepStatus::Playing {
                level: 1,
                repeat: 1,
            }),
            1.5,
        )
        .expect("running");
        assert!((p.fraction - 0.25).abs() < 1e-6);
        assert_eq!(p.remaining.as_deref(), Some("about 5 s left"));

        let p = sweep(
            &run(SweepStatus::Playing {
                level: 1,
                repeat: 2,
            }),
            0.2,
        )
        .expect("running");
        assert_eq!(p.step, "sweep 2 of 2");
        assert_eq!(p.remaining.as_deref(), Some("about 3 s left"));

        // A step longer than planned (the mirror lags) holds at its end instead of running on.
        let p = sweep(
            &run(SweepStatus::Playing {
                level: 1,
                repeat: 2,
            }),
            9.0,
        )
        .expect("running");
        assert_eq!(p.fraction, 1.0);
        assert_eq!(p.remaining.as_deref(), Some("finishing"));

        let p = sweep(&run(SweepStatus::Analysing), 0.0).expect("running");
        assert_eq!(p.step, "analysing…");
        assert_eq!(p.remaining, None);

        assert_eq!(
            sweep(
                &run(SweepStatus::Done {
                    traces: vec![TraceId(4)]
                }),
                0.0
            ),
            None
        );
        assert_eq!(
            sweep(
                &run(SweepStatus::Failed {
                    reason: SweepFailure::Stopped,
                    msg: String::new(),
                    traces: Vec::new(),
                    missing: Vec::new(),
                }),
                0.0
            ),
            None
        );
        assert_eq!(p.detail, "\u{2212}20.0 dBFS");
    }

    /// A run of several levels says which level plays, at what level, and its sweep within
    /// it; the bar and the time left run over every level.
    #[test]
    fn a_run_of_several_levels_says_its_level() {
        let mut r = run(SweepStatus::Playing {
            level: 2,
            repeat: 1,
        });
        r.levels = vec![Dbfs(-40.0), Dbfs(-30.0), Dbfs(-20.0), Dbfs(-10.0)];
        r.repeats = 1;
        let p = sweep(&r, 0.0).expect("running");
        assert_eq!(
            p.step,
            "level 2 of 4 \u{b7} \u{2212}30.0 dBFS \u{b7} sweep 1 of 1"
        );
        assert_eq!(p.detail, "\u{2212}30.0 dBFS");
        assert!((p.fraction - 0.25).abs() < 1e-6);
        // Levels 2, 3 and 4 left, 3 s each.
        assert_eq!(p.remaining.as_deref(), Some("about 9 s left"));
        r.status = SweepStatus::Analysing;
        let p = sweep(&r, 0.0).expect("running");
        assert_eq!(p.detail, "4 levels \u{2212}40.0 \u{2026} \u{2212}10.0 dBFS");
        assert_eq!(sweep_levels(&[Dbfs(-20.0)]), "\u{2212}20.0 dBFS");
    }

    #[test]
    fn time_left_reads_in_whole_seconds() {
        assert_eq!(remaining(0.2), "finishing");
        assert_eq!(remaining(0.6), "about 1 s left");
        assert_eq!(remaining(58.2), "about 59 s left");
        assert_eq!(remaining(59.2), "about 1 min 00 s left");
        assert_eq!(remaining(65.0), "about 1 min 05 s left");
    }
}
