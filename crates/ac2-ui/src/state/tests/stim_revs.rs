//! Reducer tests of the stimulus reconciled by the daemon's generator revisions and leases:
//! a reply and the mirror ordered by revision whatever order they arrive in, a refusal
//! that says the lease is no longer armed, and a run refused for a changed measurement.

use super::stim_gens::stops;
use super::stim_live::{at, bar, daemon_holds, level_text, levels, live_pink, stim};
use super::*;
use crate::conn::GenRef;
use ac2_proto::samples::OneGen;

fn starts(r: &[Request]) -> bool {
    r.iter()
        .any(|x| matches!(x, Request::StimArm { .. } | Request::StimFire(_)))
}

fn refused_as(call: StimCall, why: StimRefusal) -> StimEvent {
    StimEvent::Failed {
        call,
        why,
        msg: "refused".into(),
    }
}

/// Playing, the daemon disarms (the max lowered) before its mirror says so, and a level
/// step goes out meanwhile: the daemon refuses it as not armed, which takes the app to idle
/// with the disarm said; it re-arms and re-fires nothing, then or on the next step.
#[test]
fn a_level_step_after_a_daemon_disarm_rearms_nothing() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    let r = stim(&mut t, refused_as(StimCall::Set, StimRefusal::NotArmed));
    assert!(!starts(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::disarmed_by_daemon(None)
    );
    let r = t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    assert!(!starts(&r), "{r:?}");
    let r = bar(&mut t, BarMsg::Level(1));
    assert!(!starts(&r), "{r:?}");
    assert!(
        !r.iter().any(|x| matches!(x, Request::StimSettings(_))),
        "{r:?}"
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
}

/// A change's reply ahead of a mirror stamped before it: the mirror's older revision is not
/// the newest the app knows, so the live level stays the one taken.
#[test]
fn a_state_older_than_a_reply_is_ignored() {
    let mut t = live_pink(-20.0, true);
    let older = t.st.daemon().expect("a daemon state").generator.clone();
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    let g = at(&t, -19.0);
    stim(&mut t, StimEvent::Set(gen_reply(Some(g), true)));
    assert_eq!(level_text(&t), "−19.0 dBFS");
    let mut s = t.st.daemon().cloned().expect("a daemon state");
    s.generator = older;
    let r = t.conn(mirror(s));
    assert!(!starts(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-19.0));
    assert_eq!(level_text(&t), "−19.0 dBFS");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

/// Stopped and armed again: the first lease's state, playing at another level, arriving
/// after the new arm was answered changes neither the phase nor the level, and is not read
/// as a disarm.
#[test]
fn a_previous_leases_state_after_a_new_arm_changes_nothing() {
    let mut t = live_pink(-20.0, true);
    let first = t.st.daemon().expect("a daemon state").generator.clone();
    assert!(
        t.key("Escape")
            .iter()
            .any(|x| matches!(x, Request::StimStop))
    );
    stim(&mut t, StimEvent::Stopped(None));
    t.remirror(|s| {
        s.generator.set_owner(None);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    t.pink_at(-30.0);
    t.key("Space");
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let g = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, false, g);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    let toasts = t.st.toasts.list.len();
    let mut s = t.st.daemon().cloned().expect("a daemon state");
    let mut old = first;
    old.set_settings(Some(at(&t, -10.0)));
    s.generator = old;
    let r = t.conn(mirror(s));
    assert!(!starts(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(t.st.toasts.list.len(), toasts);
}

/// The sweep's run refused because its measurement changed after Space: the set-up ends,
/// the stimulus stops, and the plan's change is said; Enter plays nothing after.
#[test]
fn a_sweep_run_refused_for_a_changed_measurement_disarms() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
    let r = stim(
        &mut t,
        refused_as(StimCall::SweepRun, StimRefusal::MeasChanged),
    );
    assert_eq!(stops(&r), [GenRef::meas(MeasId(5))], "{r:?}");
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::plan_changed("Sweep 1")
    );
    assert!(t.st.rig.sweep.plan.is_none());
    let r = t.key("Enter");
    assert!(
        !r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
}

/// Enter on what the daemon last showed armed: neither that state again nor one older than
/// the arm's answer takes the bar back to armed, and Enter again fires nothing more.
#[test]
fn a_state_older_than_an_outstanding_fire_never_overrides_it() {
    let mut t = live_pink(-20.0, false);
    let shown = t.st.daemon().cloned().expect("a daemon state");
    assert!(starts(&t.key("Enter")));
    t.conn(mirror(shown));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
    assert!(!starts(&t.key("Enter")));
}

/// Esc covers the generators the bar does not show, and so does the end of it without an
/// answer: each is then as the daemon shows it.
#[test]
fn a_lost_stop_of_all_ends_for_the_generators_not_shown() {
    use super::stim_gens::{gens, meas_gen};
    let mut t = T::new();
    let both = || {
        vec![
            meas_gen(1, -30.0, &[0], true),
            meas_gen(2, -40.0, &[1], true),
        ]
    };
    t.go(PaneKind::Spectrum);
    gens(&mut t, both());
    t.go(PaneKind::Transfer);
    t.key("Escape");
    // The one not shown waits for the same stop.
    t.go(PaneKind::Spectrum);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping);
    t.go(PaneKind::Transfer);
    stim(&mut t, refused_as(StimCall::Stop, StimRefusal::NoAnswer));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    t.go(PaneKind::Spectrum);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}
