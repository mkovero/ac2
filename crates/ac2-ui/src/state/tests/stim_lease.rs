//! Reducer tests of the lease's edges: an arm answered after its mirror, arms overtaken,
//! a run's settings after its plan ends, a sweep's run re-sent, a run started behind a
//! stop, and a sine on a bin.

use super::stim_live::*;
use super::*;
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::StimState;

/// The daemon publishes the armed lease before it answers the arm: with no later mirror,
/// a disarm (the max lowered) is still followed, and Enter fires nothing.
#[test]
fn a_disarm_after_an_arm_mirrored_before_its_answer_is_followed() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    let g = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, false, g);
    stim(&mut t, StimEvent::Armed(armed_reply()));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_owner(None);
        s.generator.ceiling = Dbfs(-40.0);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::disarmed_by_daemon(Some(Dbfs(-40.0)))
    );
    assert!(starts_nothing(&t.key("Enter")));
}

/// The generator's own armed again in place of an armed sweep (Space on a live view, as a
/// take-over reaches it), that arm refused: the daemon still holds the sweep's settings,
/// which never become the generator's own, by the refusal or by a mirror; Space again arms
/// the generator's own.
#[test]
fn a_runs_settings_never_become_the_generators_own() {
    let remembered = |t: &T| t.st.prefs.stimulus.get(&RIG).map(|p| p.level);
    let mut t = T::new();
    t.pink_at(-30.0);
    super::sweep::sweep_armed(&mut t);
    let held = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, false, held.clone());
    let (own, _) = t.st.rig.stimulus.own.clone().expect("the generator's own");
    assert_ne!(own, Dbfs(-50.0));
    let before = remembered(&t);
    let mut r = Vec::new();
    let keys = t.keys.clone();
    t.st.space_generator(false, &keys, &mut r);
    assert_eq!(arm_levels(&r), [own.0]);
    assert!(t.st.rig.sweep.plan.is_none());
    stim(&mut t, refused(StimCall::Arm));
    assert_eq!(t.st.rig.stimulus.level, own);
    daemon_holds(&mut t, false, held);
    assert_eq!(t.st.rig.stimulus.level, own);
    assert_eq!(remembered(&t), before);
    let mut r = Vec::new();
    t.st.space_generator(false, &keys, &mut r);
    assert_eq!(arm_levels(&r), [own.0]);
}

fn taken_at(t: &mut T, db: f64) {
    let g = at(t, db);
    stim(t, StimEvent::Set(gen_reply(Some(g), false)));
}

/// The mirror showing a change arrives before the change's reply: the reply is the last
/// word on it, so the level is remembered then.
#[test]
fn a_change_mirrored_before_its_reply_is_remembered() {
    let remembered = |t: &T| t.st.prefs.stimulus.get(&RIG).map(|p| p.level);
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    let g = at(&t, -19.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_ne!(remembered(&t), Some(Dbfs(-19.0)));
    taken_at(&mut t, -19.0);
    assert_eq!(remembered(&t), Some(Dbfs(-19.0)));
    assert_eq!(t.st.rig.due.lease.sets_in_flight, 0);
    assert_eq!(level_text(&t), "−19.0 dBFS");
}

/// A plain arm overtaken by a take-over: the first refused, the take-over's answer arms.
#[test]
fn a_take_over_behind_a_refused_arm_still_arms() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId("c2".into())));
        s.generator.set_armed(true);
    });
    let r =
        t.st.apply(Msg::Command(CommandId::StimulusTakeOver), &t.keys.clone());
    assert!(
        matches!(r.as_slice(), [Request::StimArm { force: true, .. }]),
        "{r:?}"
    );
    stim(&mut t, refused(StimCall::Arm));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming);
    stim(&mut t, StimEvent::Armed(armed_reply()));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(t.st.stim_state(), Some(StimState::Armed));
}

/// The sweep's new settings taken, its run refused, Enter again before the mirror shows
/// them: the run alone is sent, not the settings again on an edit rev now stale.
#[test]
fn a_taken_sweep_update_is_not_sent_again() {
    let mut t = sweep_live();
    assert!(levels(&bar(&mut t, BarMsg::Level(-1))).is_empty());
    assert_eq!(sweep_update(&t.key("Enter")), Some(Some(Dbfs(-51.0))));
    stim(&mut t, refused(StimCall::SweepRun));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(sweep_update(&t.key("Enter")), Some(None));
    assert!(t.st.rig.sweep.plan.is_some());
}

/// Enter, then Esc before the run started: its start answered late leaves the bar on the
/// stop, not playing.
#[test]
fn a_run_started_behind_a_stop_is_not_playing() {
    let mut t = sweep_live();
    assert!(sweep_update(&t.key("Enter")).is_some());
    assert!(
        t.key("Escape")
            .iter()
            .any(|x| matches!(x, Request::StimStop))
    );
    stim(
        &mut t,
        StimEvent::SweepStarted(Box::new(super::fixtures::sweep_run(SweepStatus::Playing {
            repeat: 1,
        }))),
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping);
    assert_ne!(t.st.stim_state(), Some(StimState::Firing));
    assert!(t.st.rig.sweep.run.is_none());
}

/// A locked sine: the daemon holds it as typed and plays it on a bin; the frequency
/// played (perhaps of an FFT since changed) never replaces the frequency typed.
#[test]
fn a_bin_frequency_from_the_daemon_never_replaces_the_typed_one() {
    let mut t = T::new();
    // No measurement shown: the bar is the rig's own, which the daemon's taking keeps.
    t.remirror(|s| s.measurements.clear());
    t.pink_at(-20.0);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    assert!(t.st.rig.stimulus.sine.on_bin);
    t.key("Space");
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let g = t.st.rig.stimulus.settings();
    assert_eq!(
        g.signal,
        Signal::Sine {
            freq: Hz(1000.0),
            on_bin: true
        }
    );
    daemon_holds(&mut t, true, g);
    t.remirror(|s| {
        s.generator.set_played(Some(ac2_proto::model::Played {
            freq: Hz(21.0 * 48_000.0 / 1024.0),
            bins_of: Some(1024),
        }));
    });
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(1000.0));
    assert_eq!(
        t.st.prefs.stimulus.get(&RIG).map(|p| p.sine.freq),
        Some(Hz(1000.0))
    );
}

/// The same for a dynamics run, whose settings are no sweep: what the daemon holds of it
/// is still never the generator's own.
#[test]
fn a_dynamics_runs_settings_never_become_the_generators_own() {
    let (mut t, _) = super::dynamics::pane_with_run();
    t.pink_at(-30.0);
    let mut r = Vec::new();
    t.st.arm_dynamics(super::dynamics::MEAS, None, false, &mut r);
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let held = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, false, held.clone());
    let (own, own_outputs) = t.st.rig.stimulus.own.clone().expect("the generator's own");
    assert!(held.level != own || held.outputs != own_outputs, "{held:?}");
    let mut r = Vec::new();
    let keys = t.keys.clone();
    t.st.space_generator(false, &keys, &mut r);
    assert_eq!(arm_levels(&r), [own.0]);
    stim(&mut t, refused(StimCall::Arm));
    daemon_holds(&mut t, false, held);
    assert_eq!(t.st.rig.stimulus.level, own);
    assert_eq!(t.st.rig.stimulus.outputs, own_outputs);
}

/// The levels `r` arms the generator with, ad hoc.
fn arm_levels(r: &[Request]) -> Vec<f64> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimArm {
                settings,
                meas: None,
                ..
            } => Some(settings.level.0),
            _ => None,
        })
        .collect()
}
