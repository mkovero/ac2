//! A run armed (a sweep, a dynamics or a level-steps run), the same table for the three: what
//! ends it, what leaves it armed, and what the keys do in each phase. Whatever ends it, no
//! Enter plays it afterwards and the generator is as it was before.

use super::run_refused::{End, KINDS, OTHER, ended, shown, starts};
use super::stim_gens::stops;
use super::*;
use crate::conn::GenRef;
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::StimState;

/// The generator's own settings, which no run's touch.
const OWN: (Dbfs, u16) = (Dbfs(-30.0), 1);

fn answer(t: &mut T, id: MeasId, ev: StimEvent) -> Vec<Request> {
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(id),
        ev,
    })
}

fn failed(call: StimCall, why: StimRefusal) -> StimEvent {
    StimEvent::Failed {
        call,
        why,
        msg: "refused".into(),
    }
}

/// `call`'s measurement armed for a run by Space, its arm not answered yet.
fn arming(call: StimCall) -> (T, MeasId) {
    let (mut t, _, id) = shown(call);
    t.pink_at(OWN.0.0);
    t.st.rig.stimulus.outputs = vec![OWN.1];
    let r = t.key("Space");
    assert!(
        matches!(r.as_slice(), [Request::StimArm { meas: Some(m), .. }] if *m == id),
        "{call:?}: {r:?}"
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming, "{call:?}");
    (t, id)
}

/// The mirror showing the run's generator armed, as the daemon holds it.
fn mirrored(t: &mut T, id: MeasId) {
    let level = t.st.meas(id).and_then(|m| match &m.config.kind {
        MeasKind::Sweep { config } => Some(config.top_level()),
        MeasKind::Dynamics { config } => config.bursts.last().copied(),
        MeasKind::LevelSteps { config } => config.highest(),
        _ => None,
    });
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_run(id, level.expect("a level"), &[0]);
        s.generator.set_armed(true);
    });
}

fn armed(call: StimCall) -> (T, MeasId) {
    let (mut t, id) = arming(call);
    answer(&mut t, id, StimEvent::Armed(armed_reply()));
    mirrored(&mut t, id);
    still_armed(&t, id, call, "armed");
    (t, id)
}

/// The runs in `r`.
fn runs(r: &[Request]) -> Vec<MeasId> {
    r.iter()
        .filter_map(|x| match x {
            Request::Sweep { meas, .. }
            | Request::DynamicsRun { meas, .. }
            | Request::LevelStepsRun { meas } => Some(*meas),
            _ => None,
        })
        .collect()
}

/// What starts a sound in `r`.
fn sounds(r: &[Request]) -> bool {
    !runs(r).is_empty()
        || r.iter()
            .any(|x| matches!(x, Request::StimArm { .. } | Request::StimFire(_)))
}

fn still_armed(t: &T, id: MeasId, call: StimCall, what: &str) {
    assert_eq!(t.st.planned_meas(), Some(id), "{call:?}: {what}");
    assert_eq!(
        t.st.rig.stimulus.phase,
        StimPhase::Armed,
        "{call:?}: {what}"
    );
    assert_eq!(
        t.st.stim_state(),
        Some(StimState::Armed),
        "{call:?}: {what}"
    );
    assert_eq!(t.st.bar_gen(), GenRef::meas(id), "{call:?}: {what}");
}

/// Nothing set up: Enter plays no run, and the generator has its own level and outputs.
fn ended_clean(t: &mut T, call: StimCall, what: &str) {
    assert_eq!(t.st.planned_meas(), None, "{call:?}: {what}");
    assert!(!t.st.run_planned(), "{call:?}: {what}");
    assert!(!t.st.rig.sweep.arm_after_stop, "{call:?}: {what}");
    assert_eq!(t.st.rig.stimulus.level, OWN.0, "{call:?}: {what}");
    assert_eq!(t.st.rig.stimulus.outputs, [OWN.1], "{call:?}: {what}");
    assert_eq!(t.st.rig.stimulus.signal, Signal::Pink, "{call:?}: {what}");
    let r = t.key("Enter");
    assert!(runs(&r).is_empty(), "{call:?}: {what}: {r:?}");
}

type Act = fn(&mut T, MeasId, StimCall) -> Vec<Request>;

fn command(t: &mut T, c: CommandId) -> Vec<Request> {
    t.st.apply(Msg::Command(c), &t.keys.clone())
}

fn changed(t: &mut T, id: MeasId) -> Vec<Request> {
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == id);
        match &mut m.expect("it").config.kind {
            MeasKind::Sweep { config } => config.outputs = vec![1],
            MeasKind::Dynamics { config } => config.outputs = vec![1],
            MeasKind::LevelSteps { config } => config.outputs = vec![1],
            k => panic!("{k:?}"),
        }
    })
}

/// Each stop the operator sends disarms, and ends the set-up once it lands.
#[test]
fn every_stop_of_the_operator_ends_an_armed_run() {
    let stop_keys: [(&str, Act); 6] = [
        ("Space", |t, _, _| t.key("Space")),
        ("Escape", |t, _, _| t.key("Escape")),
        ("Shift+Escape", |t, _, _| t.key("Shift+Escape")),
        ("palette stop", |t, _, _| {
            command(t, CommandId::StimulusStop)
        }),
        ("badge", |t, _, _| {
            t.st.apply(Msg::Bar(BarMsg::Badge), &t.keys.clone())
        }),
        ("Space, then Escape", |t, _, _| {
            t.key("Space");
            t.key("Escape")
        }),
    ];
    for call in KINDS {
        for (what, stop) in stop_keys {
            let (mut t, id) = armed(call);
            let r = stop(&mut t, id, call);
            assert!(
                r.iter()
                    .any(|x| matches!(x, Request::StimStop | Request::StimStopGen(_))),
                "{call:?}: {what}: {r:?}"
            );
            assert!(!sounds(&r), "{call:?}: {what}: {r:?}");
            assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping, "{what}");
            // The stop on its way takes neither key.
            for key in ["Enter", "Space"] {
                assert!(t.key(key).is_empty(), "{call:?}: {what}: {key}");
            }
            t.remirror(|s| s.generator.set_armed(false));
            let r = answer(&mut t, id, StimEvent::Stopped(None));
            assert!(!sounds(&r), "{call:?}: {what}: {r:?}");
            assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{what}");
            ended_clean(&mut t, call, what);
        }
    }
}

/// Everything else that ends it: the stop it sends, if any, is its own generator's.
#[test]
fn everything_that_ends_an_armed_run() {
    // What happens, whether the app sends a stop for it, the phase after it.
    let ends: [(&str, Act, bool, StimPhase); 12] = [
        (
            "the lease lost",
            |t, id, _| {
                let r = answer(t, id, StimEvent::Lost("expired".into()));
                t.remirror(|s| s.generator.set_armed(false));
                r
            },
            false,
            StimPhase::Idle,
        ),
        (
            "disarmed by the daemon or another client",
            |t, _, _| t.remirror(|s| s.generator.set_armed(false)),
            false,
            StimPhase::Idle,
        ),
        (
            "the max lowered below it",
            |t, _, _| {
                t.remirror(|s| {
                    s.generator.max_level = Dbfs(-29.0);
                    s.generator.set_armed(false);
                })
            },
            false,
            StimPhase::Idle,
        ),
        (
            "the run refused as not armed",
            |t, id, call| {
                t.key("Enter");
                answer(t, id, failed(call, StimRefusal::NotArmed))
            },
            false,
            StimPhase::Idle,
        ),
        (
            "its measurement changed",
            |t, id, _| changed(t, id),
            true,
            StimPhase::Stopping,
        ),
        (
            "its measurement deleted",
            |t, id, _| t.remirror(|s| s.measurements.retain(|m| m.id != id)),
            true,
            // The bar has gone on to another generator; the stop is on its way all the same.
            StimPhase::Idle,
        ),
        (
            "a stop refused, nothing armed",
            |t, id, _| {
                t.key("Space");
                t.remirror(|s| s.generator.set_armed(false));
                answer(t, id, failed(StimCall::Stop, StimRefusal::Other))
            },
            false,
            StimPhase::Idle,
        ),
        (
            "a stop refused, still armed",
            |t, id, _| {
                t.key("Space");
                answer(t, id, failed(StimCall::Stop, StimRefusal::Other))
            },
            false,
            StimPhase::Armed,
        ),
        (
            "the link lost",
            |t, _, _| {
                t.conn(ConnEvent::Failed {
                    down: ac2_scene::chrome::RigDown::Unreachable,
                    target: "local daemon".into(),
                    error: "not responding".into(),
                    retry_in: std::time::Duration::from_secs(2),
                })
            },
            false,
            StimPhase::Idle,
        ),
        (
            "the link found again",
            |t, _, _| {
                t.remirror(|s| s.generator.set_armed(false));
                t.conn(ConnEvent::Connected {
                    target: "local daemon".into(),
                    server: "ac2d test".into(),
                    client_id: ClientId("c1".into()),
                    rig_id: RIG,
                    name: "test rig".into(),
                })
            },
            false,
            StimPhase::Idle,
        ),
        (
            "another daemon",
            |t, _, _| {
                let mut s = t.st.daemon().cloned().expect("a daemon state");
                s.generator.set_armed(false);
                t.conn(mirror_of(s, 2, Some("c1")))
            },
            false,
            StimPhase::Idle,
        ),
        (
            "the run a newer one replaced",
            |t, id, call| {
                run_followed(t, call, 3);
                t.st.rig.stimulus.phase = StimPhase::Idle;
                t.remirror(|s| {
                    s.generator.set_armed(false);
                    ended(s, call, id, 4, End::StreamClosed, "gone");
                })
            },
            false,
            StimPhase::Idle,
        ),
    ];
    for call in KINDS {
        for (what, act, stopped, phase) in &ends {
            let (mut t, id) = armed(call);
            let r = act(&mut t, id, call);
            assert!(!sounds(&r), "{call:?}: {what}: {r:?}");
            let sent = if *stopped {
                vec![GenRef::meas(id)]
            } else {
                Vec::new()
            };
            assert_eq!(stops(&r), sent, "{call:?}: {what}");
            assert_eq!(t.st.rig.stimulus.phase, *phase, "{call:?}: {what}");
            ended_clean(&mut t, call, what);
        }
    }
}

/// The run `n` of this app followed, as its start leaves it.
fn run_followed(t: &mut T, call: StimCall, n: u32) {
    match call {
        StimCall::SweepRun => t.st.rig.sweep.run = Some(SweepId(n)),
        StimCall::DynamicsRun => {
            t.st.rig.dynamics_run.run = Some(ac2_proto::units::DynamicsId(n));
        }
        _ => t.st.rig.steps_run.run = Some(ac2_proto::units::LevelStepsId(n)),
    }
}

/// Before the arm is answered: refused, its measurement changed, or stopped, the set-up ends,
/// and the late answer to the arm behind a stop arms nothing.
#[test]
fn an_arm_on_its_way_ends_the_same() {
    for call in KINDS {
        let (mut t, id) = arming(call);
        for key in ["Enter", "Space"] {
            assert!(t.key(key).is_empty(), "{call:?}: arming: {key}");
        }
        let r = answer(&mut t, id, failed(StimCall::Arm, StimRefusal::Other));
        assert!(r.is_empty(), "{call:?}: {r:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{call:?}");
        ended_clean(&mut t, call, "arm refused");

        let (mut t, id) = arming(call);
        let r = changed(&mut t, id);
        assert_eq!(stops(&r), [GenRef::meas(id)], "{call:?}: {r:?}");
        ended_clean(&mut t, call, "changed while arming");

        let (mut t, id) = arming(call);
        let r = t.key("Escape");
        assert!(matches!(r.as_slice(), [Request::StimStop]), "{call:?}");
        let r = answer(&mut t, id, StimEvent::Armed(armed_reply()));
        assert!(r.is_empty(), "{call:?}: {r:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping, "{call:?}");
        answer(&mut t, id, StimEvent::Stopped(None));
        ended_clean(&mut t, call, "stopped while arming");
    }
}

/// The run played: over, whichever way, its set-up is too, and its own generator stops.
#[test]
fn a_run_over_ends_its_set_up() {
    for call in KINDS {
        for end in [End::Stopped, End::StreamClosed, End::LeaseExpired] {
            let (mut t, _, id) = shown(call);
            t.pink_at(OWN.0.0);
            t.st.rig.stimulus.outputs = vec![OWN.1];
            starts(&mut t, call, id, 3);
            assert_eq!(t.st.planned_meas(), Some(id), "{call:?}");
            for key in ["Enter", "Space"] {
                assert!(t.key(key).is_empty(), "{call:?}: playing: {key}");
            }
            let r = t.remirror(|s| ended(s, call, id, 3, end, "over"));
            assert_eq!(stops(&r), [GenRef::meas(id)], "{call:?}: {r:?}");
            assert!(!sounds(&r), "{call:?}: {r:?}");
            t.remirror(|s| {
                s.generator.set_firing(false);
                s.generator.set_armed(false);
            });
            answer(&mut t, id, StimEvent::Stopped(None));
            assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{call:?}");
            ended_clean(&mut t, call, "over");
        }
    }
}

/// What leaves the run armed: the bar goes on showing it, Enter plays it, and Space disarms
/// it.
#[test]
fn what_leaves_a_run_armed() {
    let keeps: [(&str, Act); 8] = [
        ("another pane focused", |t, _, _| {
            t.go_and(PaneKind::Transfer)
        }),
        ("another measurement selected", |t, _, _| {
            t.st.select_meas_row(OTHER);
            t.remirror(|_| {})
        }),
        ("a window opened and closed", |t, _, _| {
            let mut r = command(t, CommandId::Palette);
            assert_ne!(t.st.overlay, Overlay::None);
            // The window has the keys.
            assert!(!t.st.stim_bar().badge.is_empty());
            assert_eq!(t.st.stim_keys(), ac2_scene::stim_bar::StimKeys::None);
            r.extend(t.key("Escape"));
            assert_eq!(t.st.overlay, Overlay::None);
            r
        }),
        ("another measurement changed", |t, _, _| changed(t, OTHER)),
        ("renamed", |t, id, _| {
            t.remirror(|s| {
                let m = s.measurements.iter_mut().find(|m| m.id == id);
                m.expect("it").config.name = "New name".into();
            })
        }),
        ("the run refused", |t, id, call| {
            assert_eq!(runs(&t.key("Enter")), [id]);
            for key in ["Enter", "Space"] {
                assert!(t.key(key).is_empty(), "{call:?}: asked: {key}");
            }
            answer(t, id, failed(call, StimRefusal::Other))
        }),
        ("the run not answered", |t, id, call| {
            assert_eq!(runs(&t.key("Enter")), [id]);
            answer(t, id, failed(call, StimRefusal::NoAnswer))
        }),
        ("another client's generator armed", |t, _, _| {
            t.remirror(|s| {
                let g = super::stim_gens::meas_gen(1, -20.0, &[1], false);
                s.generator.generators.push(g);
            })
        }),
    ];
    for call in KINDS {
        for (what, act) in keeps {
            for key in ["Enter", "Space"] {
                let (mut t, id) = armed(call);
                let level = t.st.stim_bar().level.text;
                let r = act(&mut t, id, call);
                assert!(
                    !sounds(&r) && stops(&r).is_empty(),
                    "{call:?}: {what}: {r:?}"
                );
                still_armed(&t, id, call, what);
                assert_eq!(t.st.stim_bar().level.text, level, "{call:?}: {what}");
                let r = t.key(key);
                if key == "Enter" {
                    assert_eq!(runs(&r), [id], "{call:?}: {what}: {r:?}");
                } else {
                    assert_eq!(stops(&r), [GenRef::meas(id)], "{call:?}: {what}: {r:?}");
                }
            }
        }
    }
}

/// A run armed in the place of another: one is set up, the last, and Enter plays it alone.
#[test]
fn a_run_armed_in_place_of_another_is_the_one_played() {
    let (mut t, _) = armed(StimCall::LevelStepsRun);
    t.remirror(|s| s.measurements.push(dynamics::measurement()));
    let mut out = Vec::new();
    t.st.arm_run(dynamics::MEAS, None, &mut out);
    answer(&mut t, dynamics::MEAS, StimEvent::Armed(armed_reply()));
    assert_eq!(t.st.planned_meas(), Some(dynamics::MEAS));
    let r = t.key("Enter");
    assert!(
        matches!(r.as_slice(), [Request::DynamicsRun { meas, .. }] if *meas == dynamics::MEAS),
        "{r:?}"
    );
    answer(
        &mut t,
        dynamics::MEAS,
        failed(StimCall::DynamicsRun, StimRefusal::NotArmed),
    );
    ended_clean(&mut t, StimCall::DynamicsRun, "in place");
}

/// A sweep asked for by a walk's capture while its generator's stop is on its way arms once
/// the stop has landed, as its measurement is stored then; a stop pressed meanwhile, a max
/// lowered below it or its measurement deleted drops it.
#[test]
fn a_sweep_waiting_on_a_stop_arms_once_it_lands_or_not_at_all() {
    let waits = ["as it was", "changed", "dropped", "max lowered", "deleted"];
    for what in waits {
        let dropped = !matches!(what, "as it was" | "changed");
        let (mut t, id) = armed(StimCall::SweepRun);
        assert_eq!(stops(&changed(&mut t, id)), [GenRef::meas(id)]);
        let mut out = Vec::new();
        t.st.space_sweep(&t.keys, &mut out);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(t.st.planned_meas(), Some(id));
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping);
        for key in ["Enter", "Space"] {
            assert!(t.key(key).is_empty(), "waiting: {key}");
        }
        t.st.apply(Msg::Bar(BarMsg::Level(-1)), &t.keys.clone());
        let mut level = "−50.0 dBFS";
        assert_eq!(t.st.stim_bar().level.text, level, "{what}");
        match what {
            "changed" => {
                t.remirror(|s| {
                    let m = s.measurements.iter_mut().find(|m| m.id == id);
                    if let MeasKind::Sweep { config } = &mut m.expect("it").config.kind {
                        config.levels = vec![Dbfs(-55.0)];
                        config.outputs = vec![0];
                    }
                });
                level = "−55.0 dBFS";
                assert_eq!(t.st.stim_bar().level.text, level);
            }
            "dropped" => {
                t.key("Escape");
            }
            "max lowered" => {
                t.remirror(|s| s.generator.max_level = Dbfs(-52.0));
            }
            "deleted" => {
                t.remirror(|s| s.measurements.retain(|m| m.id != id));
            }
            _ => {}
        }
        t.remirror(|s| s.generator.set_armed(false));
        let r = answer(&mut t, id, StimEvent::Stopped(None));
        if dropped {
            assert!(!sounds(&r), "{what}: {r:?}");
            if what == "max lowered" {
                let why =
                    ac2_scene::stim_rows::sweep_above_max("Sweep 1", Dbfs(-50.0), Dbfs(-52.0));
                assert_eq!(t.last_toast(), why);
                t.remirror(|s| s.generator.max_level = Dbfs(0.0));
                t.pink_at(OWN.0.0);
            }
            ended_clean(&mut t, StimCall::SweepRun, what);
            continue;
        }
        assert!(
            matches!(r.as_slice(), [Request::StimArm { meas: Some(m), .. }] if *m == id),
            "{r:?}"
        );
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming);
        assert_eq!(t.st.stim_bar().level.text, level);
        answer(&mut t, id, StimEvent::Armed(armed_reply()));
        still_armed(&t, id, StimCall::SweepRun, "after the stop");
    }
}

/// S on the last running transfer, or its deletion, leaves a run armed or playing alone: a
/// run is its own measurement, not the noise that transfer was measured with.
#[test]
fn stopping_the_last_transfer_leaves_a_run_alone() {
    const TRANSFER: MeasId = MeasId(1);
    for call in KINDS {
        for plays in [false, true] {
            for delete in [false, true] {
                let what = format!("{call:?}: plays {plays}, delete {delete}");
                let (mut t, id) = if plays {
                    let (mut t, _, id) = shown(call);
                    starts(&mut t, call, id, 3);
                    (t, id)
                } else {
                    armed(call)
                };
                t.put(PaneKind::Transfer);
                t.st.rig.selected = Some(TRANSFER);
                let phase = t.st.rig.stimulus.phase;
                assert!(t.st.meas(TRANSFER).expect("it").running, "{what}");
                let r = if delete {
                    let mut out = Vec::new();
                    t.st.ask_delete();
                    t.st.delete(true, &mut out);
                    out
                } else {
                    t.key("S")
                };
                let asked = r.iter().any(|x| {
                    matches!(
                        x,
                        Request::Call {
                            cmd: Command::MeasStop { meas } | Command::MeasDelete { meas, .. },
                            ..
                        } if *meas == TRANSFER
                    )
                });
                assert!(asked, "{what}: {r:?}");
                assert!(
                    !r.iter()
                        .any(|x| matches!(x, Request::StimStop | Request::StimStopGen(_))),
                    "{what}: {r:?}"
                );
                assert_eq!(t.st.rig.stimulus.phase, phase, "{what}");
                assert_eq!(t.st.planned_meas(), Some(id), "{what}");
            }
        }
    }
}

/// Armed, what Enter is said to play is the run's own signal, as the bar names it, never the
/// generator's.
#[test]
fn an_armed_run_names_its_own_signal() {
    for (call, signal) in [
        (StimCall::DynamicsRun, "sine 1000 Hz"),
        (StimCall::LevelStepsRun, "sine 1000 Hz"),
    ] {
        for mirror_too in [false, true] {
            let (mut t, id) = arming(call);
            answer(&mut t, id, StimEvent::Armed(armed_reply()));
            if mirror_too {
                mirrored(&mut t, id);
            }
            let (next, what) = t.st.stimulus_next().expect("armed");
            let (long, _) = ac2_scene::stimulus::hint(next, &what);
            assert!(
                long.starts_with(&format!("Enter fires: {signal} ")),
                "{call:?}: {long}"
            );
            let bar = t.st.stim_bar();
            assert_eq!(bar.signal.text, "Sine", "{call:?}");
            assert!(bar.hint_tip.contains(signal), "{call:?}: {}", bar.hint_tip);
        }
    }
}

/// The dynamics question of the rests open while its measurement's id came to name another
/// kind (a restart, a session loaded by another client): its answer arms nothing.
#[test]
fn a_rests_answer_arms_no_other_kind_of_run() {
    for call in [StimCall::SweepRun, StimCall::LevelStepsRun] {
        let (mut t, _) = dynamics::pane_with_run();
        t.key("Space");
        assert!(matches!(t.st.overlay, Overlay::Choose(_)));
        let (other, _, id) = shown(call);
        let kind = other.st.meas(id).expect("it").config.kind.clone();
        t.remirror(|s| {
            let m = s.measurements.iter_mut().find(|m| m.id == dynamics::MEAS);
            m.expect("it").config.kind = kind;
        });
        let r = t.st.apply(Msg::Choose(Some(1)), &t.keys.clone());
        assert!(!sounds(&r), "{call:?}: {r:?}");
        assert!(!t.st.run_planned(), "{call:?}");
    }
}
