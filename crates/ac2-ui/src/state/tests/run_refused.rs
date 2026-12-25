//! A run that was refused, failed or was stopped says why in its panes' heading until its next run, the
//! same for a sweep, a dynamics and a level-steps measurement.

use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{
    DynamicsFailure, DynamicsStatus, GenAction, GenAudit, GenKey, LevelStepsFailure,
    LevelStepsStatus,
};
use ac2_proto::samples::OneGen;

pub(super) const KINDS: [StimCall; 3] = [
    StimCall::SweepRun,
    StimCall::DynamicsRun,
    StimCall::LevelStepsRun,
];

/// A second measurement of the same kind, to choose instead.
pub(super) const OTHER: MeasId = MeasId(40);

fn measured(call: StimCall) -> (Measurement, PaneKind) {
    match call {
        StimCall::SweepRun => (fixtures::sweep_measurement(), PaneKind::Distortion),
        StimCall::DynamicsRun => (dynamics::measurement(), PaneKind::Dynamics),
        _ => (level_steps::measurement(), PaneKind::Distortion),
    }
}

/// A pane on the measurement whose run `call` is, focused.
pub(super) fn shown(call: StimCall) -> (T, PaneId, MeasId) {
    let mut t = T::new();
    let (m, kind) = measured(call);
    let id = m.id;
    let mut other = m.clone();
    other.id = OTHER;
    other.config.name = "Other".into();
    let mut s = daemon_state();
    s.measurements.extend([m, other]);
    s.generator.set_owner(Some(ClientId("c1".into())));
    t.conn(mirror(s));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    show(&mut t, p, kind, id);
    (t, p, id)
}

pub(super) fn show(t: &mut T, p: PaneId, kind: PaneKind, m: MeasId) {
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = kind;
    v.meas = Some(m);
    t.st.rig.selected = Some(m);
}

fn heading(t: &T, p: PaneId) -> String {
    t.st.pane_heading(p, std::time::Instant::now())
}

fn failed(call: StimCall) -> StimEvent {
    StimEvent::Failed {
        call,
        why: StimRefusal::Other,
        msg: "input 3 is not captured".into(),
    }
}

const SAYS: &str = "run refused: stimulus: input 3 is not captured";

/// Refused at its arm, and refused when Enter sends it: said until the next one.
#[test]
fn every_refused_run_says_why_on_its_pane_until_the_next() {
    for call in KINDS {
        let (mut t, p, id) = shown(call);
        let answer = |t: &mut T, ev| {
            t.conn(ConnEvent::StimFor {
                r#gen: GenRef::meas(id),
                ev,
            });
        };
        t.key("Space");
        answer(&mut t, failed(StimCall::Arm));
        assert!(
            heading(&t, p).ends_with(SAYS),
            "{call:?}: {}",
            heading(&t, p)
        );
        t.key("Space");
        assert!(!heading(&t, p).contains("refused"), "{call:?}");
        answer(&mut t, StimEvent::Armed(armed_reply()));
        t.key("Enter");
        answer(&mut t, failed(call));
        assert!(
            heading(&t, p).ends_with(SAYS),
            "{call:?}: {}",
            heading(&t, p)
        );
        t.key("Enter");
        assert!(!heading(&t, p).contains("refused"), "{call:?}");
    }
}

/// A level above the max: the arm is refused here, and the pane keeps saying so.
#[test]
fn a_run_above_the_max_says_so_on_its_pane() {
    for call in KINDS {
        let (mut t, p, _) = shown(call);
        t.remirror(|s| s.generator.max_level = Dbfs(-60.0));
        let r = t.key("Space");
        assert!(r.is_empty(), "{call:?}: {r:?}");
        let h = heading(&t, p);
        assert!(
            h.ends_with(&format!("run refused: {}", t.last_toast())) && h.contains("−60.0 dBFS"),
            "{call:?}: {h}"
        );
    }
}

/// The answer to an arm that comes once another measurement is armed instead reaches the
/// pane of the one refused, and only it.
#[test]
fn a_refusal_answered_late_reaches_its_own_pane() {
    for call in KINDS {
        let (mut t, p, id) = shown(call);
        let (_, kind) = measured(call);
        t.key("Space");
        t.st.rig.stimulus.phase = StimPhase::Arming;
        t.st.end_any_plan();
        show(&mut t, p, kind, OTHER);
        t.st.follow_shown_gen();
        t.conn(ConnEvent::StimFor {
            r#gen: GenRef::meas(id),
            ev: failed(StimCall::Arm),
        });
        assert!(!heading(&t, p).contains("refused"), "{call:?}");
        show(&mut t, p, kind, id);
        assert!(
            heading(&t, p).ends_with(SAYS),
            "{call:?}: {}",
            heading(&t, p)
        );
    }
}

/// How a run ended before its programme did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum End {
    StreamClosed,
    LeaseExpired,
    Stopped,
}

/// A run of `meas`, the daemon's `n`th, that ended so.
pub(super) fn ended(s: &mut State, call: StimCall, meas: MeasId, n: u32, end: End, msg: &str) {
    use ac2_proto::model::SweepFailure;
    let msg = msg.to_owned();
    match call {
        StimCall::SweepRun => {
            let mut r = sweep_run(SweepStatus::Failed {
                reason: match end {
                    End::StreamClosed => SweepFailure::StreamClosed,
                    End::LeaseExpired => SweepFailure::LeaseExpired,
                    End::Stopped => SweepFailure::Stopped,
                },
                msg,
                traces: Vec::new(),
            });
            (r.id, r.meas) = (SweepId(n), meas);
            s.sweep = Some(r);
        }
        StimCall::DynamicsRun => {
            let mut r = dynamics::run(DynamicsStatus::Failed {
                reason: match end {
                    End::StreamClosed => DynamicsFailure::StreamClosed,
                    End::LeaseExpired => DynamicsFailure::LeaseExpired,
                    End::Stopped => DynamicsFailure::Stopped,
                },
                msg,
            });
            (r.id, r.meas) = (ac2_proto::units::DynamicsId(n), meas);
            s.dynamics = Some(r);
        }
        _ => {
            let mut r = level_steps::run(LevelStepsStatus::Failed {
                reason: match end {
                    End::StreamClosed => LevelStepsFailure::StreamClosed,
                    End::LeaseExpired => LevelStepsFailure::LeaseExpired,
                    End::Stopped => LevelStepsFailure::Stopped,
                },
                msg,
                trace: None,
            });
            (r.id, r.meas) = (ac2_proto::units::LevelStepsId(n), meas);
            s.level_steps = Some(r);
        }
    }
}

/// This app's run `n` of the measurement ends so.
fn own_run_ends(t: &mut T, call: StimCall, meas: MeasId, n: u32, end: End, msg: &str) {
    match call {
        StimCall::SweepRun => t.st.rig.sweep.run = Some(SweepId(n)),
        StimCall::DynamicsRun => {
            t.st.rig.dynamics_run.run = Some(ac2_proto::units::DynamicsId(n));
        }
        _ => t.st.rig.steps_run.run = Some(ac2_proto::units::LevelStepsId(n)),
    }
    t.remirror(|s| ended(s, call, meas, n, end, msg));
}

/// Failed once it had started: a lost stream and a client that went quiet are no stop.
#[test]
fn every_failed_run_says_why_on_its_pane() {
    for call in KINDS {
        for (end, msg) in [
            (End::StreamClosed, "the stream closed"),
            (End::LeaseExpired, "the stimulus lease expired"),
        ] {
            let (mut t, p, id) = shown(call);
            own_run_ends(&mut t, call, id, 3, end, msg);
            assert!(
                heading(&t, p).ends_with(&format!("run failed: {msg}")),
                "{call:?}: {}",
                heading(&t, p)
            );
            t.st.run_again(id);
            assert!(!heading(&t, p).contains("failed"), "{call:?}");
        }
    }
}

const BY_STOP: &str = "the stimulus was stopped";

/// This app's run 3 of the measurement plays.
fn playing(call: StimCall) -> (T, PaneId, MeasId) {
    let (mut t, p, id) = shown(call);
    starts(&mut t, call, id, 3);
    (t, p, id)
}

/// This app's run `n` of `id` starts, the stimulus with it.
pub(super) fn starts(t: &mut T, call: StimCall, id: MeasId, n: u32) {
    let ev = match call {
        StimCall::SweepRun => {
            let mut r = sweep_run(SweepStatus::Playing {
                level: 1,
                repeat: 1,
            });
            (r.id, r.meas) = (SweepId(n), id);
            StimEvent::SweepStarted(Box::new(r))
        }
        StimCall::DynamicsRun => {
            let mut r = dynamics::run(DynamicsStatus::Playing {
                step: 1,
                steps: 2,
                phase: ac2_proto::model::DynamicsPhase::Burst,
            });
            (r.id, r.meas) = (ac2_proto::units::DynamicsId(n), id);
            StimEvent::DynamicsStarted(Box::new(r))
        }
        _ => {
            let mut r = level_steps::run(LevelStepsStatus::Playing { step: 1, steps: 3 });
            (r.id, r.meas) = (ac2_proto::units::LevelStepsId(n), id);
            StimEvent::LevelStepsStarted(Box::new(r))
        }
    };
    // Set up, so the bar shows the measurement's generator, and played.
    t.key("Space");
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(id),
        ev: StimEvent::Armed(armed_reply()),
    });
    t.remirror(|s| {
        s.generator.set_armed(true);
        s.generator.set_firing(true);
        s.generator.set_meas(id);
        match &ev {
            StimEvent::SweepStarted(r) => s.sweep = Some((**r).clone()),
            StimEvent::DynamicsStarted(r) => s.dynamics = Some((**r).clone()),
            StimEvent::LevelStepsStarted(r) => s.level_steps = Some((**r).clone()),
            _ => {}
        }
    });
    t.st.rig.stimulus.phase = StimPhase::FireRequested;
    t.st.run_asked(id);
    t.conn(ConnEvent::Stimulus(ev));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing, "{call:?}");
}

/// The run ends as [`playing`] left it followed.
fn ends(t: &mut T, call: StimCall, meas: MeasId, msg: &str) {
    t.remirror(|s| ended(s, call, meas, 3, End::Stopped, msg));
}

/// The generator's last stop, by `client`.
fn audit(client: &str, r#gen: Option<GenKey>) -> Option<GenAudit> {
    Some(GenAudit {
        action: GenAction::Stop,
        client: Some(ClientId(client.into())),
        r#gen,
        at: ac2_proto::units::WallNs(0),
    })
}

/// The answer to this app's stop: the generator as the daemon had it once it ran.
fn stop_taken(last: Option<GenAudit>) -> ConnEvent {
    let mut g = taken();
    g.last_action = last;
    ConnEvent::Stimulus(StimEvent::Stopped(Some(g)))
}

fn says_stopped(t: &T, p: PaneId, call: StimCall, why: &str) {
    let h = heading(t, p);
    assert!(
        h.ends_with(&format!("run stopped: {why}")) && !h.contains("failed"),
        "{call:?}: {h}"
    );
}

/// Stopped by anything but this app: no failure, and why stays in the heading.
#[test]
fn a_run_stopped_by_others_says_why_on_its_pane() {
    for call in KINDS {
        for why in [
            BY_STOP,
            "the max level was lowered below the run's level",
            "a session was loaded",
            "the daemon is shutting down",
            "the stimulus did not start",
        ] {
            let (mut t, p, id) = playing(call);
            ends(&mut t, call, id, why);
            says_stopped(&t, p, call, why);
            let said = t.last_toast();
            assert!(
                said.ends_with(&format!("stopped: {why}")),
                "{call:?}: {said}"
            );
            // It ends as the others do: a newer run by any client.
            t.remirror(|s| ended(s, call, id, 4, End::Stopped, "stopped"));
            assert!(!heading(&t, p).contains("stopped"), "{call:?}");
        }
    }
}

/// This app's own stop leaves nothing in the heading, whichever of its answer and the
/// run's end comes first.
#[test]
fn a_run_this_app_stopped_leaves_no_heading() {
    for call in KINDS {
        for answer_first in [false, true] {
            let (mut t, p, id) = playing(call);
            let r = t.key("Escape");
            assert!(
                r.iter().any(|x| matches!(x, Request::StimStop)),
                "{call:?}: {r:?}"
            );
            let answer = stop_taken(audit("c1", None));
            if answer_first {
                t.conn(answer);
                ends(&mut t, call, id, BY_STOP);
            } else {
                ends(&mut t, call, id, BY_STOP);
                assert!(!heading(&t, p).contains("stopped"), "{call:?}");
                t.conn(answer);
            }
            t.remirror(|_| {});
            let h = heading(&t, p);
            assert!(
                !h.contains("stopped") && !h.contains("failed"),
                "{call:?}: {h}"
            );
        }
    }
}

/// This app's stop sent while something else ended the run: that reason stays said.
#[test]
fn a_stop_of_this_app_that_came_second_hides_no_other_reason() {
    for call in KINDS {
        let key = |id| Some(GenKey::Meas { meas: id });
        // Its own reason, though the daemon took this app's stop too.
        let (mut t, p, id) = playing(call);
        t.key("Escape");
        let why = "the max level was lowered below the run's level";
        ends(&mut t, call, id, why);
        t.conn(stop_taken(audit("c1", None)));
        says_stopped(&t, p, call, why);
        // Another client's stop was there first, of this generator or of all.
        for of in [None, key(id)] {
            let (mut t, p, id) = playing(call);
            t.key("Escape");
            ends(&mut t, call, id, BY_STOP);
            t.conn(stop_taken(audit("other", of)));
            says_stopped(&t, p, call, BY_STOP);
        }
        // Another client's stop of another generator is not this run's.
        let (mut t, p, id) = playing(call);
        t.key("Escape");
        ends(&mut t, call, id, BY_STOP);
        t.conn(stop_taken(audit("other", key(OTHER))));
        assert!(!heading(&t, p).contains("stopped"), "{call:?}");
        // This app's stop failed: it is not known to have ended anything.
        let (mut t, p, id) = playing(call);
        t.key("Escape");
        ends(&mut t, call, id, BY_STOP);
        t.conn(ConnEvent::Stimulus(StimEvent::Failed {
            call: StimCall::Stop,
            why: StimRefusal::Other,
            msg: "stop: no answer".into(),
        }));
        says_stopped(&t, p, call, BY_STOP);
    }
}

/// A stop of an earlier run is not one of the next.
#[test]
fn a_stop_counts_only_for_the_run_it_was_sent_in() {
    for call in KINDS {
        let (mut t, p, id) = playing(call);
        t.key("Escape");
        ends(&mut t, call, id, BY_STOP);
        t.conn(stop_taken(audit("c1", None)));
        starts(&mut t, call, id, 4);
        t.remirror(|s| ended(s, call, id, 4, End::Stopped, BY_STOP));
        says_stopped(&t, p, call, BY_STOP);
        t.st.run_again(id);
        assert!(!heading(&t, p).contains("stopped"), "{call:?}");
    }
}

/// Refused at its arm, on a mirror that already lists an older run of it.
fn refused(call: StimCall) -> (T, PaneId, MeasId) {
    let (mut t, p, id) = shown(call);
    t.remirror(|s| ended(s, call, id, 3, End::Stopped, "stopped"));
    t.key("Space");
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(id),
        ev: failed(StimCall::Arm),
    });
    // The daemon's next word, with nothing of this measurement in it.
    t.remirror(|_| {});
    assert!(heading(&t, p).ends_with(SAYS), "{call:?}");
    (t, p, id)
}

/// Another client ran it since: what is said of the run before is past, also once that
/// run is over; a run of another measurement leaves it.
#[test]
fn a_newer_run_by_any_client_ends_what_was_said() {
    for call in KINDS {
        let (mut t, p, _) = refused(call);
        t.remirror(|s| ended(s, call, OTHER, 4, End::Stopped, "stopped"));
        assert!(heading(&t, p).ends_with(SAYS), "{call:?}");
        for failed_first in [false, true] {
            let (mut t, p, id) = refused(call);
            if failed_first {
                own_run_ends(&mut t, call, id, 4, End::StreamClosed, "the stream closed");
                assert!(heading(&t, p).contains("run failed"), "{call:?}");
            }
            t.remirror(|s| ended(s, call, id, 5, End::Stopped, "stopped"));
            let h = heading(&t, p);
            assert!(
                !h.contains("refused") && !h.contains("failed"),
                "{call:?}: {h}"
            );
        }
    }
}

/// Its settings changed: the refusal was about others. Its name, another measurement's
/// settings and the maximum level are not its settings.
#[test]
fn a_change_of_its_settings_ends_what_was_said() {
    fn other_outputs(m: &mut Measurement) {
        match &mut m.config.kind {
            MeasKind::Sweep { config } => config.outputs = vec![7],
            MeasKind::Dynamics { config } => config.outputs = vec![7],
            MeasKind::LevelSteps { config } => config.outputs = vec![7],
            k => panic!("no run: {k:?}"),
        }
    }
    let of = |s: &mut State, id: MeasId, f: fn(&mut Measurement)| {
        f(s.measurements.iter_mut().find(|m| m.id == id).expect("it"));
    };
    for call in KINDS {
        let (mut t, p, id) = refused(call);
        t.remirror(|s| {
            of(s, OTHER, other_outputs);
            of(s, id, |m| m.config.name = "Rack L".into());
            s.generator.max_level = Dbfs(-3.0);
        });
        assert!(heading(&t, p).ends_with(SAYS), "{call:?}");
        t.remirror(|s| of(s, id, other_outputs));
        assert!(!heading(&t, p).contains("refused"), "{call:?}");
    }
}

/// A sweep's level typed on the bar is stored with Enter and its run then refused: the
/// mirror showing that level is this app's own change, and the refusal stays said until
/// the next one.
#[test]
fn the_settings_a_refused_run_stored_itself_leave_it_said() {
    let (mut t, p, id) = shown(StimCall::SweepRun);
    let answer = |t: &mut T, ev| {
        t.conn(ConnEvent::StimFor {
            r#gen: GenRef::meas(id),
            ev,
        });
    };
    let level = |t: &mut T, to: f64| {
        t.remirror(|s| {
            let m = s.measurements.iter_mut().find(|m| m.id == id);
            if let MeasKind::Sweep { config } = &mut m.expect("it").config.kind {
                config.levels = vec![Dbfs(to)];
            }
        });
    };
    t.key("Space");
    answer(&mut t, StimEvent::Armed(armed_reply()));
    t.st.rig.armed_run.as_mut().expect("a run").level = Dbfs(-47.0);
    t.key("Enter");
    let edit_rev = t.st.meas(id).expect("it").edit_rev;
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStored {
        meas: id,
        edit_rev,
    }));
    answer(&mut t, failed(StimCall::SweepRun));
    level(&mut t, -47.0);
    assert!(heading(&t, p).ends_with(SAYS), "{}", heading(&t, p));
    level(&mut t, -48.0);
    assert!(!heading(&t, p).contains("refused"));
}

fn unanswered(call: StimCall) -> StimEvent {
    StimEvent::Failed {
        call,
        why: StimRefusal::NoAnswer,
        msg: "no answer".into(),
    }
}

/// `id`'s generator armed, or playing, by the daemon's next word.
fn reports(t: &mut T, id: MeasId, firing: bool) {
    t.remirror(|s| {
        s.generator.set_armed(true);
        s.generator.set_firing(firing);
        s.generator.generators[0].key = GenKey::Meas { meas: id };
        s.generator.last_action = Some(GenAudit {
            action: if firing {
                GenAction::Fire
            } else {
                GenAction::Arm
            },
            client: Some(ClientId("c1".into())),
            r#gen: Some(GenKey::Meas { meas: id }),
            at: ac2_proto::units::WallNs(0),
        });
    });
}

/// Enter's run without an answer: not confirmed, never refused; gone from the heading and
/// the toasts once the daemon reports it playing, and a refusal of the Enter pressed
/// meanwhile is not said over what plays.
#[test]
fn an_unanswered_run_is_not_confirmed_until_the_daemon_reports_it() {
    for call in KINDS {
        let (mut t, p, id) = shown(call);
        let answer = |t: &mut T, ev| {
            t.conn(ConnEvent::StimFor {
                r#gen: GenRef::meas(id),
                ev,
            });
        };
        t.key("Space");
        answer(&mut t, StimEvent::Armed(armed_reply()));
        reports(&mut t, id, false);
        t.key("Enter");
        answer(&mut t, unanswered(call));
        let doubt = "not confirmed: run started: no answer";
        assert!(
            heading(&t, p).ends_with(doubt),
            "{call:?}: {}",
            heading(&t, p)
        );
        assert_eq!(t.last_toast(), doubt, "{call:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed, "{call:?}");
        t.key("Enter");
        reports(&mut t, id, true);
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing, "{call:?}");
        answer(
            &mut t,
            StimEvent::Failed {
                call,
                why: StimRefusal::NotArmed,
                msg: "not armed".into(),
            },
        );
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing, "{call:?}");
        assert!(!heading(&t, p).contains("refused"), "{call:?}");
        assert!(
            !t.st
                .toasts
                .list
                .iter()
                .any(|x| { x.text.contains("not confirmed") || x.text.contains("not armed") }),
            "{call:?}: {:?}",
            t.st.toasts.list
        );
    }
}

/// The settings sent before a sweep's run without an answer: no run was sent, and the next
/// Enter sends them again, since the daemon may not hold them.
#[test]
fn unanswered_sweep_settings_are_not_confirmed_and_sent_again() {
    let mut t = stim_live::sweep_live();
    let level = |t: &mut T| {
        let r = t.key("Enter");
        stim_live::sweep_update(&r)
    };
    stim_live::bar(&mut t, BarMsg::Level(-1));
    assert_eq!(level(&mut t), Some(Some(Dbfs(-51.0))));
    t.conn(ConnEvent::Stimulus(unanswered(StimCall::MeasUpdate)));
    assert_eq!(
        t.last_toast(),
        "not confirmed: new settings stored, no run sent: no answer"
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(level(&mut t), Some(Some(Dbfs(-51.0))));
}
