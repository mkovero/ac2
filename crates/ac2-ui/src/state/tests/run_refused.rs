//! A run that was refused or failed says why in its panes' heading until its next run, the
//! same for a sweep, a dynamics and a level-steps measurement.

use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{DynamicsFailure, DynamicsStatus, LevelStepsFailure, LevelStepsStatus};
use ac2_proto::samples::OneGen;

const KINDS: [StimCall; 3] = [
    StimCall::SweepRun,
    StimCall::DynamicsRun,
    StimCall::LevelStepsRun,
];

/// A second measurement of the same kind, to choose instead.
const OTHER: MeasId = MeasId(40);

fn measured(call: StimCall) -> (Measurement, PaneKind) {
    match call {
        StimCall::SweepRun => (fixtures::sweep_measurement(), PaneKind::Distortion),
        StimCall::DynamicsRun => (dynamics::measurement(), PaneKind::Dynamics),
        _ => (level_steps::measurement(), PaneKind::Distortion),
    }
}

/// A pane on the measurement whose run `call` is, focused.
fn shown(call: StimCall) -> (T, PaneId, MeasId) {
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

fn show(t: &mut T, p: PaneId, kind: PaneKind, m: MeasId) {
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
        t.remirror(|s| s.generator.ceiling = Dbfs(-60.0));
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

/// Failed once it had started.
#[test]
fn every_failed_run_says_why_on_its_pane() {
    for call in KINDS {
        let (mut t, p, id) = shown(call);
        let msg = "the stream closed".to_owned();
        match call {
            StimCall::SweepRun => {
                t.st.rig.sweep.run = Some(SweepId(3));
                t.remirror(|s| {
                    let mut r = sweep_run(SweepStatus::Failed {
                        reason: ac2_proto::model::SweepFailure::StreamClosed,
                        msg,
                        traces: Vec::new(),
                    });
                    (r.id, r.meas) = (SweepId(3), id);
                    s.sweep = Some(r);
                });
            }
            StimCall::DynamicsRun => {
                let r = dynamics::run(DynamicsStatus::Failed {
                    reason: DynamicsFailure::StreamClosed,
                    msg,
                });
                t.st.rig.dynamics_run.run = Some(r.id);
                t.remirror(|s| s.dynamics = Some(r));
            }
            _ => {
                let r = level_steps::run(LevelStepsStatus::Failed {
                    reason: LevelStepsFailure::StreamClosed,
                    msg,
                    trace: None,
                });
                t.st.rig.steps_run.run = Some(r.id);
                t.remirror(|s| s.level_steps = Some(r));
            }
        }
        assert!(
            heading(&t, p).ends_with("run failed: the stream closed"),
            "{call:?}: {}",
            heading(&t, p)
        );
        t.st.run_again(id);
        assert!(!heading(&t, p).contains("failed"), "{call:?}");
    }
}
