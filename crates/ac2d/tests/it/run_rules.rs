//! The rules every kind of run keeps alike, each asked of a sweep, a dynamics run and a
//! level-steps run on the rig of [`super::gen_runs`]: what stops, refuses or outlives a run
//! does not depend on what it measures.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_proto::model::{
    DynamicsConfig, DynamicsFailure, DynamicsOnset, DynamicsStatus, EssSpec, LevelStepsConfig,
    LevelStepsFailure, LevelStepsStatus, MeasConfig, MeasKind, MeasScope, SweepConfig,
    SweepFailure, SweepStatus,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Seconds};
use ac2_proto::{Command, DataMessage, LevelStepsRunArgs, ProtoError};

use super::gen_runs::{
    Held, Rig, Run, acquire, dynamics_run, key, start_with, state_of, sweep_config, sweep_run,
};
use crate::common::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Sweep,
    Dynamics,
    LevelSteps,
}

const KINDS: [Kind; 3] = [Kind::Sweep, Kind::Dynamics, Kind::LevelSteps];

/// The loudest level every run here plays.
const LOUDEST: f64 = -24.0;

impl Kind {
    /// A run of this kind several seconds long, at most [`LOUDEST`], on `outputs`.
    fn config(self, outputs: Vec<u16>) -> MeasKind {
        match self {
            Self::Sweep => MeasKind::Sweep {
                config: SweepConfig {
                    sweep: EssSpec::with_fades(Hz(100.0), Hz(5000.0), Seconds(5.0)),
                    ..sweep_config(LOUDEST, outputs)
                },
            },
            Self::Dynamics => MeasKind::Dynamics {
                config: DynamicsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![2],
                    outputs,
                    carrier: Hz(1000.0),
                    onset: DynamicsOnset::Zero,
                    pilot: Dbfs(-40.0),
                    bursts: vec![Dbfs(-30.0), Dbfs(LOUDEST)],
                    durations: vec![Seconds(1.0), Seconds(2.0)],
                    rest_max: Seconds(2.0),
                },
            },
            // The shortest dwell at the fewest levels: a new frequency every second.
            Self::LevelSteps => MeasKind::LevelSteps {
                config: LevelStepsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![2],
                    outputs,
                    frequencies: (1..=8).map(|i| Hz(500.0 * f64::from(i))).collect(),
                    levels: vec![Dbfs(-30.0), Dbfs(LOUDEST)],
                    dwell: Seconds(LevelStepsConfig::DWELL_MIN),
                },
            },
        }
    }

    fn create(self, c: &mut Client, outputs: Vec<u16>) -> MeasId {
        c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: format!("{self:?}"),
                kind: self.config(outputs),
                stimulus: None,
            },
        })
        .id
    }

    /// Fires the run of `meas`.
    fn run(self, c: &mut Client, l: Held, meas: MeasId) -> Result<(), ProtoError> {
        match self {
            Self::Sweep => sweep_run(c, l, meas).map(drop),
            Self::Dynamics => dynamics_run(c, l, meas).map(drop),
            Self::LevelSteps => c
                .call(Command::LevelStepsRun(LevelStepsRunArgs {
                    lease_token: l.token,
                    meas,
                    name: None,
                }))
                .map(drop),
        }
    }
}

/// Why a run ended early, by the reasons every kind has.
#[derive(Debug, PartialEq)]
enum Ended {
    Stopped,
    LeaseExpired,
    StreamClosed,
}

/// Why `r`, which ended early, did, and what it says.
#[track_caller]
fn why(r: Run) -> (Ended, String) {
    match r {
        Run::Sweep(r) => match r.status {
            SweepStatus::Failed { reason, msg, .. } => match reason {
                SweepFailure::Stopped => (Ended::Stopped, msg),
                SweepFailure::LeaseExpired => (Ended::LeaseExpired, msg),
                SweepFailure::StreamClosed => (Ended::StreamClosed, msg),
                other => panic!("{other:?}: {msg}"),
            },
            other => panic!("{other:?}"),
        },
        Run::Dynamics(r) => match r.status {
            DynamicsStatus::Failed { reason, msg } => match reason {
                DynamicsFailure::Stopped => (Ended::Stopped, msg),
                DynamicsFailure::LeaseExpired => (Ended::LeaseExpired, msg),
                DynamicsFailure::StreamClosed => (Ended::StreamClosed, msg),
                other => panic!("{other:?}: {msg}"),
            },
            other => panic!("{other:?}"),
        },
        Run::LevelSteps(r) => match r.status {
            LevelStepsStatus::Failed { reason, msg, .. } => match reason {
                LevelStepsFailure::Stopped => (Ended::Stopped, msg),
                LevelStepsFailure::LeaseExpired => (Ended::LeaseExpired, msg),
                LevelStepsFailure::StreamClosed => (Ended::StreamClosed, msg),
                other => panic!("{other:?}: {msg}"),
            },
            other => panic!("{other:?}"),
        },
    }
}

/// The run's outputs carry nothing.
#[track_caller]
fn silent(r: &mut Rig, what: Kind) {
    let (p0, _) = r.now();
    assert_eq!(p0, f32::NEG_INFINITY, "{what:?} still sounds");
}

/// The client that fired the run is gone: it sends nothing more, and the run ends once its
/// lease does, however the run changes what it plays meanwhile.
#[test]
fn a_run_ends_with_the_lease_of_a_client_that_is_gone() {
    for what in KINDS {
        let mut r = start_with(&format!("rules-gone-{what:?}"), config);
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        r.b.arm_meas(l.token, meas);
        what.run(&mut r.b, l, meas).unwrap();
        let fired = Instant::now();
        let end = 'gone: loop {
            // The lease expires on the clock: the device keeps its pace.
            while end_sample(&r.d) as f64 / f64::from(FS) < fired.elapsed().as_secs_f64() + 0.1 {
                run(&mut r.d, 0.02);
            }
            while let Some(DataMessage::Event(e)) = r.evt.next(Duration::from_millis(5)) {
                if let Some(end) = Run::of(e.change).filter(|x| !x.active()) {
                    break 'gone end;
                }
            }
            // The lease lasts 1.5 s from the run's command, the last thing its client sent; a
            // level-steps run is at a new frequency by then.
            assert!(
                fired.elapsed() < Duration::from_millis(2300),
                "{what:?} plays on, its client gone"
            );
        };
        assert_eq!(why(end).0, Ended::LeaseExpired, "{what:?}");
        let s = state_of(&mut r.a, key(meas)).unwrap();
        assert!(s.armed && !s.firing, "{what:?}: {s:?}");
        silent(&mut r, what);
        r.shutdown();
    }
}
