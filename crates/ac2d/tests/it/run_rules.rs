//! The rules every kind of run keeps alike, each asked of a sweep, a dynamics run and a
//! level-steps run on the rig of [`super::gen_runs`]: what stops, refuses or outlives a run
//! does not depend on what it measures.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_proto::model::{
    DynamicsConfig, DynamicsFailure, DynamicsOnset, DynamicsStatus, EssSpec, GenKind, GenWhich,
    LevelStepsConfig, LevelStepsFailure, LevelStepsStatus, MeasConfig, MeasKind, MeasScope,
    SweepConfig, SweepFailure, SweepStatus,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Seconds};
use ac2_proto::{
    Command, DataMessage, ErrorCode, ErrorDetail, GenMaxLevelArgs, LevelStepsRunArgs, ProtoError,
};

use super::gen_runs::{
    Held, Rig, Run, acquire, dynamics_run, key, outputs, owned, pink_on_2, start, start_with,
    state_of, stop, sweep_config, sweep_run,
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

fn max_level(c: &mut Client, dbfs: f64, confirm: Option<f64>) {
    c.ok(Command::GenMaxLevel(GenMaxLevelArgs {
        max_level: Dbfs(dbfs),
        confirm: confirm.map(Dbfs),
    }));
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

#[test]
fn a_run_stopped_while_armed_does_not_play() {
    for what in KINDS {
        let mut r = start(&format!("rules-armed-{what:?}"));
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        r.b.arm_meas(l.token, meas);
        // Anyone may stop it.
        stop(&mut r.a, key(meas));
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
        let e = what.run(&mut r.b, l, meas).unwrap_err();
        assert_eq!(e.detail, Some(ErrorDetail::NotArmed), "{what:?}: {e:?}");
        silent(&mut r, what);
        r.shutdown();
    }
}

/// An arm still waiting for a fade on its output is ended by a stop.
#[test]
fn a_run_stopped_while_its_arm_waits_does_not_arm() {
    for what in KINDS {
        let mut r = start(&format!("rules-arming-{what:?}"));
        let (la, l) = (acquire(&mut r.a), acquire(&mut r.b));
        let a = pink_on_2(&mut r.a, la, -20.0);
        let meas = what.create(&mut r.b, vec![0, 2]);
        run(&mut r.d, 0.1);
        stop(&mut r.a, key(a));
        // The device stands: the fade on output 2 has not ended.
        let arming = send_cmd(&mut r.b, arm_meas_cmd(l.token, meas));
        let stopping = send_cmd(
            &mut r.b,
            Command::GenStop {
                which: GenWhich::Gens {
                    gens: vec![key(meas)],
                },
            },
        );
        let mut waiting = vec![arming, stopping];
        while !waiting.is_empty() {
            let reply = r.b.recv(Duration::from_secs(10)).expect("a reply");
            assert_eq!(reply.result.is_ok(), reply.id == stopping, "{reply:?}");
            waiting.retain(|id| *id != reply.id);
        }
        run(&mut r.d, 0.1);
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
        silent(&mut r, what);
        r.shutdown();
    }
}

#[test]
fn a_stop_ends_a_playing_run() {
    for what in KINDS {
        for which in [GenWhich::All, GenWhich::Gens { gens: Vec::new() }] {
            let mut r = start(&format!("rules-stop-{what:?}-{}", which == GenWhich::All));
            let l = acquire(&mut r.b);
            let meas = what.create(&mut r.b, vec![0, 1]);
            r.b.arm_meas(l.token, meas);
            what.run(&mut r.b, l, meas).unwrap();
            run(&mut r.d, 0.3);
            match which {
                GenWhich::All => {
                    r.a.ok(Command::GenStop { which });
                }
                GenWhich::Gens { .. } => stop(&mut r.a, key(meas)),
            }
            let (end, _) = r.until_ended();
            let says = "the stimulus was stopped";
            assert_eq!(why(end), (Ended::Stopped, says.into()), "{what:?}");
            assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
            silent(&mut r, what);
            r.shutdown();
        }
    }
}

#[test]
fn a_max_level_lowered_below_a_run_disarms_or_ends_it() {
    for what in KINDS {
        let mut r = start(&format!("rules-max-{what:?}"));
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        let max = r.a.state().generator.max_level.0;
        r.b.arm_meas(l.token, meas);
        // Below the loudest level only.
        max_level(&mut r.a, LOUDEST - 1.0, None);
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
        let e = r.b.call(arm_meas_cmd(l.token, meas)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{what:?}: {e:?}");
        max_level(&mut r.a, max, Some(max));

        r.b.arm_meas(l.token, meas);
        what.run(&mut r.b, l, meas).unwrap();
        run(&mut r.d, 0.3);
        // At its loudest level it plays on.
        max_level(&mut r.a, LOUDEST, None);
        assert!(state_of(&mut r.a, key(meas)).unwrap().firing, "{what:?}");
        max_level(&mut r.a, LOUDEST - 1.0, None);
        let (end, _) = r.until_ended();
        let says = "the max level was lowered below the run's level";
        assert_eq!(why(end), (Ended::Stopped, says.into()), "{what:?}");
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
        silent(&mut r, what);
        r.shutdown();
    }
}

/// The measurement made louder than the maximum, or put on another generator's output, once
/// it is armed: refused as it fires, the arm and its claims kept, nothing sounding.
#[test]
fn a_run_edited_past_a_limit_after_its_arm_is_refused() {
    for what in KINDS {
        let mut r = start(&format!("rules-edit-{what:?}"));
        let (la, l) = (acquire(&mut r.a), acquire(&mut r.b));
        let a = pink_on_2(&mut r.a, la, -30.0);
        let meas = what.create(&mut r.b, vec![0, 1]);
        max_level(&mut r.a, LOUDEST, None);
        r.b.arm_meas(l.token, meas);
        let armed = |r: &mut Rig| {
            let s = state_of(&mut r.b, key(meas)).unwrap();
            assert!(s.armed && !s.firing, "{what:?}: {s:?}");
            assert_eq!(outputs(&s), vec![0, 1], "{what:?}");
        };

        let mut config = r.b.meas(meas).config;
        config.kind = what.config(vec![0, 2]);
        r.b.update(meas, config.clone()).unwrap();
        owned(&what.run(&mut r.b, l, meas).unwrap_err(), 2, key(a));
        armed(&mut r);

        config.kind = what.config(vec![0, 1]);
        match &mut config.kind {
            MeasKind::Sweep { config } => config.levels = vec![Dbfs(LOUDEST + 1.0)],
            MeasKind::Dynamics { config } => config.bursts[1] = Dbfs(LOUDEST + 1.0),
            MeasKind::LevelSteps { config } => config.levels[1] = Dbfs(LOUDEST + 1.0),
            other => panic!("{other:?}"),
        }
        r.b.update(meas, config).unwrap();
        let e = what.run(&mut r.b, l, meas).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{what:?}: {e:?}");
        assert!(
            e.msg
                .ends_with("-23.0 dBFS is above the max level -24.0 dBFS"),
            "{what:?}: {e:?}"
        );
        armed(&mut r);
        silent(&mut r, what);
        r.shutdown();
    }
}

/// The measurement edited while its run plays: taken, for the next run. This one plays on
/// with the levels and outputs it started with, and the next plays the new ones.
#[test]
fn an_edit_while_a_run_plays_is_for_the_next_run() {
    for what in KINDS {
        let mut r = start(&format!("rules-edit-playing-{what:?}"));
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        r.b.arm_meas(l.token, meas);
        what.run(&mut r.b, l, meas).unwrap();
        run(&mut r.d, 0.3);
        let under_way = |r: &mut Rig| {
            let st = r.b.state();
            let first = (
                st.sweep.map(|s| (s.id, s.levels, s.outputs)),
                st.dynamics.map(|d| (d.id, d.bursts, d.outputs)),
                st.level_steps.map(|s| (s.id, s.levels, s.outputs)),
            );
            (first, st.generator.generators)
        };
        let before = under_way(&mut r);

        let mut config = r.b.meas(meas).config;
        config.kind = what.config(vec![0]);
        let quieter = Dbfs(LOUDEST - 2.0);
        match &mut config.kind {
            MeasKind::Sweep { config } => config.levels = vec![quieter],
            MeasKind::Dynamics { config } => config.bursts[1] = quieter,
            MeasKind::LevelSteps { config } => config.levels[1] = quieter,
            other => panic!("{other:?}"),
        }
        r.b.update(meas, config).unwrap();
        assert_eq!(under_way(&mut r), before, "{what:?}");
        run(&mut r.d, 0.3);
        let s = state_of(&mut r.b, key(meas)).unwrap();
        assert!(s.firing, "{what:?}: {s:?}");
        stop(&mut r.b, key(meas));
        r.until_ended();

        r.b.arm_meas(l.token, meas);
        what.run(&mut r.b, l, meas).unwrap();
        let s = state_of(&mut r.b, key(meas)).unwrap();
        assert_eq!(outputs(&s), vec![0], "{what:?}");
        assert_eq!(s.kind, GenKind::Run { level: quieter }, "{what:?}");
        r.shutdown();
    }
}

#[test]
fn a_run_on_another_generators_output_is_not_armed() {
    let mut r = start("rules-owned");
    let (la, l) = (acquire(&mut r.a), acquire(&mut r.b));
    let a = pink_on_2(&mut r.a, la, -20.0);
    for what in KINDS {
        let meas = what.create(&mut r.b, vec![0, 2]);
        owned(
            &r.b.call(arm_meas_cmd(l.token, meas)).unwrap_err(),
            2,
            key(a),
        );
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
    }
    r.shutdown();
}

#[test]
fn a_closed_stream_ends_a_playing_run() {
    for what in KINDS {
        let mut r = start(&format!("rules-close-{what:?}"));
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        r.b.arm_meas(l.token, meas);
        what.run(&mut r.b, l, meas).unwrap();
        run(&mut r.d, 0.3);
        r.a.ok(Command::StreamClose);
        let end = std::iter::from_fn(|| r.evt.next(Duration::from_secs(10)))
            .find_map(|m| match m {
                DataMessage::Event(e) => Run::of(e.change).filter(|x| !x.active()),
                _ => None,
            })
            .expect("the run's end");
        let says = "the audio I/O closed";
        assert_eq!(why(end), (Ended::StreamClosed, says.into()), "{what:?}");
        assert!(state_of(&mut r.a, key(meas)).is_none(), "{what:?}");
        r.shutdown();
    }
}

/// While one run is under way every kind's run is refused, naming it, and its measurement
/// is not deleted.
#[test]
fn a_run_under_way_holds_off_every_other_and_its_measurements_deletion() {
    for what in KINDS {
        let mut r = start(&format!("rules-one-{what:?}"));
        let l = acquire(&mut r.b);
        let meas = what.create(&mut r.b, vec![0, 1]);
        r.b.arm_meas(l.token, meas);
        // Its own reference, so it needs no loopback output.
        let others = KINDS.map(|k| {
            let mut kind = k.config(vec![2]);
            match &mut kind {
                MeasKind::Sweep { config } => config.reference_input = 3,
                MeasKind::Dynamics { config } => config.reference_input = 3,
                MeasKind::LevelSteps { config } => config.reference_input = 3,
                other => panic!("{other:?}"),
            }
            let other = k.create(&mut r.b, vec![0, 1]);
            let config = MeasConfig {
                kind,
                ..r.b.meas(other).config
            };
            r.b.update(other, config).unwrap();
            (k, other)
        });
        what.run(&mut r.b, l, meas).unwrap();
        for (k, other) in others {
            r.b.arm_meas(l.token, other);
            let e = k.run(&mut r.b, l, other).unwrap_err();
            assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
            assert!(e.msg.starts_with("a run is under way, the "), "{e:?}");
            assert!(e.msg.contains(&format!("{what:?}")), "{e:?}");
            stop(&mut r.b, key(other));
            // Its output is free for the next once it has faded.
            run(&mut r.d, 0.02);
        }
        let e =
            r.b.call(Command::MeasDelete {
                meas,
                traces: ac2_proto::model::OwnedTraces::Delete,
            })
            .unwrap_err();
        assert!(e.msg.contains("is playing; stop it first"), "{e:?}");
        assert!(state_of(&mut r.b, key(meas)).unwrap().firing, "{what:?}");
        r.shutdown();
    }
}

/// The gate passes with no lease alive, or the output path drops the fire: the run ends, its
/// generator armed again with its claims, not firing.
#[test]
fn a_run_whose_fire_the_output_path_ends_is_left_armed() {
    for what in KINDS {
        for trip in [true, false] {
            let mut r = start(&format!("rules-path-{what:?}-{trip}"));
            let l = acquire(&mut r.b);
            let meas = what.create(&mut r.b, vec![0, 1]);
            r.b.arm_meas(l.token, meas);
            if trip {
                r.h.trip_next_fire();
            } else {
                r.h.overtake_next_fire();
            }
            what.run(&mut r.b, l, meas).unwrap();
            r.d.run_blocks(1);
            // The tripped gate passes 30 ms after the fire.
            std::thread::sleep(Duration::from_millis(80));
            r.d.run_blocks(1);
            let (end, _) = r.until_ended();
            let expect = if trip {
                (Ended::LeaseExpired, "the stimulus lease expired".into())
            } else {
                (Ended::Stopped, "the stimulus did not start".into())
            };
            assert_eq!(why(end), expect, "{what:?}");
            let s = state_of(&mut r.a, key(meas)).unwrap();
            assert!(s.armed && !s.firing, "{what:?}: {s:?}");
            assert_eq!(outputs(&s), vec![0, 1], "{what:?}");
            silent(&mut r, what);
            r.shutdown();
        }
    }
}

/// A run whose loopback reference would record silence is refused, at its arm and when an
/// edit after the arm took the loopback's output away.
#[test]
fn a_run_without_the_output_its_reference_records_is_refused() {
    for what in KINDS {
        let mut r = start(&format!("rules-loop-{what:?}"));
        let l = acquire(&mut r.b);
        let not_played = Some(ErrorDetail::ReferenceNotPlayed { output: 0 });
        let meas = what.create(&mut r.b, vec![1]);
        let e = r.b.call(arm_meas_cmd(l.token, meas)).unwrap_err();
        assert_eq!(e.detail, not_played, "{what:?}: {e:?}");
        let mut config = r.b.meas(meas).config;
        config.kind = what.config(vec![0, 1]);
        r.b.update(meas, config.clone()).unwrap();
        r.b.arm_meas(l.token, meas);
        config.kind = what.config(vec![1]);
        r.b.update(meas, config).unwrap();
        let e = what.run(&mut r.b, l, meas).unwrap_err();
        assert_eq!(e.detail, not_played, "{what:?}: {e:?}");
        let s = state_of(&mut r.b, key(meas)).unwrap();
        assert!(s.armed && !s.firing, "{what:?}: {s:?}");
        r.shutdown();
    }
}
