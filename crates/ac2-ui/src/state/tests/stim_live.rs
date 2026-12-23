//! Reducer tests of the live stimulus against the daemon's: what each change sends while
//! armed or playing, what a refusal or a late reply leaves, what the bar shows, and what is
//! remembered.

use super::*;
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::{BarMenu, Locked, StimState};

pub(super) fn bar(t: &mut T, m: BarMsg) -> Vec<Request> {
    t.st.apply(Msg::Bar(m), &t.keys.clone())
}

pub(super) fn stim(t: &mut T, e: StimEvent) -> Vec<Request> {
    t.conn(ConnEvent::Stimulus(e))
}

pub(super) fn refused(call: StimCall) -> StimEvent {
    StimEvent::Failed {
        call,
        why: StimRefusal::Other,
        msg: "refused".into(),
    }
}

/// The daemon holding `settings` under this client's lease, armed (playing with `firing`),
/// as the next mirror shows it; what that mirror makes the app send.
pub(super) fn daemon_holds(t: &mut T, firing: bool, settings: GeneratorSettings) -> Vec<Request> {
    t.remirror(|s| {
        s.generator.set_lease(gen_lease());
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_armed(true);
        s.generator.set_firing(firing);
        s.generator.set_settings(Some(settings));
    })
}

/// As [`daemon_holds`], the generator measurement `meas`'s.
pub(super) fn daemon_holds_meas(
    t: &mut T,
    firing: bool,
    settings: GeneratorSettings,
    meas: MeasId,
) -> Vec<Request> {
    t.remirror(|s| {
        s.generator.set_lease(gen_lease());
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_armed(true);
        s.generator.set_firing(firing);
        s.generator.set_settings(Some(settings));
        s.generator.set_meas(meas);
    })
}

/// The mirror showing the generator the bar shows as the app last set it, `firing` or
/// armed: the measurement's, or this client's own ad-hoc one.
pub(super) fn mirror_shown(t: &mut T, firing: bool) -> Vec<Request> {
    let g = t.st.rig.stimulus.settings();
    match t.st.bar_gen() {
        crate::conn::GenRef::Key(ac2_proto::model::GenKey::Meas { meas }) => {
            daemon_holds_meas(t, firing, g, meas)
        }
        _ => daemon_holds(t, firing, g),
    }
}

/// The live settings at `db` dBFS.
pub(super) fn at(t: &T, db: f64) -> GeneratorSettings {
    let mut g = t.st.rig.stimulus.settings();
    g.level = Dbfs(db);
    g
}

/// Pink at `db` armed by this app (playing with `firing`), the mirror showing it.
pub(super) fn live_pink(db: f64, firing: bool) -> T {
    let mut t = T::new();
    // No measurement shown: the bar is the rig's own, which the daemon's taking keeps.
    t.remirror(|s| s.measurements.clear());
    t.pink_at(db);
    t.key("Space");
    stim(&mut t, StimEvent::Armed(armed_reply()));
    if firing {
        t.key("Enter");
        stim(&mut t, StimEvent::Fired(taken()));
    }
    let g = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, firing, g);
    t
}

/// The levels of the changes in `r`.
pub(super) fn levels(r: &[Request]) -> Vec<f64> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimSettings(s) => Some(s.level.0),
            _ => None,
        })
        .collect()
}

/// Nothing in `r` changes, arms or fires the generator.
pub(super) fn starts_nothing(r: &[Request]) -> bool {
    !r.iter().any(|x| {
        matches!(
            x,
            Request::StimSettings(_) | Request::StimArm { .. } | Request::StimFire(_)
        )
    })
}

pub(super) fn level_text(t: &T) -> String {
    t.st.stim_bar().level.text
}

/// The sweep's run as Enter sent it: its update's level, `None` without an update.
pub(super) fn sweep_update(r: &[Request]) -> Option<Option<Dbfs>> {
    r.iter().find_map(|x| match x {
        Request::Sweep { update, .. } => Some(update.as_ref().map(|c| match &c.kind {
            MeasKind::Sweep { config } => config.top_level(),
            k => panic!("{k:?}"),
        })),
        _ => None,
    })
}

/// A sweep armed at −50 dBFS by this app, the mirror showing it.
pub(super) fn sweep_live() -> T {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    mirror_shown(&mut t, false);
    t
}

/// The sweep's level changed while armed, the measurement's new settings refused at Enter:
/// no run, still armed with the bar on the daemon's level; the next Enter sends the settings
/// again rather than run the measurement's old ones.
#[test]
fn a_refused_sweep_update_is_sent_again_by_the_next_enter() {
    let mut t = sweep_live();
    assert!(levels(&bar(&mut t, BarMsg::Level(-1))).is_empty());
    assert_eq!(sweep_update(&t.key("Enter")), Some(Some(Dbfs(-51.0))));
    let r = stim(&mut t, refused(StimCall::MeasUpdate));
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::sweep_settings_refused("Sweep 1", "refused")
    );
    assert!(t.st.rig.sweep.plan.is_some());
    assert_eq!(t.st.stim_state(), Some(StimState::Armed));
    assert_eq!(level_text(&t), "−51.0 dBFS");
    assert_eq!(sweep_update(&t.key("Enter")), Some(Some(Dbfs(-51.0))));
}

/// Two changes on their way, the first refused, the second taken: the live level is the
/// second's, and the next step builds on it.
#[test]
fn a_refused_change_behind_a_taken_one_keeps_the_taken_one() {
    let mut t = live_pink(-10.0, true);
    bar(&mut t, BarMsg::Type(ac2_scene::stim_bar::BarField::Level));
    t.text("-40");
    assert_eq!(levels(&t.key("Enter")), [-40.0]);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(-1))), [-41.0]);
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-41.0));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    stim(&mut t, StimEvent::Set(taken()));
    let g = at(&t, -41.0);
    daemon_holds(&mut t, true, g);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-41.0));
    assert_eq!(level_text(&t), "−41.0 dBFS");
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-40.0]);
}

/// The reverse: the first taken, the second refused: the live level is the one the daemon
/// took, as its mirror shows.
#[test]
fn a_refused_change_after_a_taken_one_ends_on_the_taken_one() {
    let mut t = live_pink(-10.0, true);
    bar(&mut t, BarMsg::Type(ac2_scene::stim_bar::BarField::Level));
    t.text("-40");
    assert_eq!(levels(&t.key("Enter")), [-40.0]);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(-1))), [-41.0]);
    stim(&mut t, StimEvent::Set(taken()));
    stim(&mut t, refused(StimCall::Set));
    let g = at(&t, -40.0);
    daemon_holds(&mut t, true, g);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
    assert_eq!(level_text(&t), "−40.0 dBFS");
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(-1))), [-41.0]);
}

/// Playing, a level change on its way, the daemon disarms (the max lowered): the app is
/// idle, and the change's late reply, a mirror after it and a level step start nothing.
#[test]
fn a_late_reply_after_the_daemon_disarmed_starts_nothing() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    t.remirror(|s| {
        s.generator.max_level = Dbfs(-60.0);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::disarmed_by_daemon(Some(Dbfs(-60.0)))
    );
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    let s = t.st.daemon().cloned().expect("a daemon state");
    let r = t.conn(mirror(s));
    assert!(starts_nothing(&r), "{r:?}");
    let r = bar(&mut t, BarMsg::Level(-1));
    assert!(starts_nothing(&r), "{r:?}");
    assert_eq!(t.st.stim_state(), Some(StimState::Off));
    assert!(t.st.stim_bar().fire.is_none());
}

/// A change refused while its lease stops, then a new arm: nothing of the old lease is
/// counted against the new one, whose own refusal ends on the new lease's settings.
#[test]
fn a_change_refused_while_stopping_leaves_no_bookkeeping_behind() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    assert!(matches!(t.key("Escape").as_slice(), [Request::StimStop]));
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping);
    stim(&mut t, StimEvent::Stopped(None));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    t.remirror(|s| {
        s.generator.set_owner(None);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    t.st.rig.stimulus.level = Dbfs(-30.0);
    assert!(
        t.key("Space").iter().any(
            |x| matches!(x, Request::StimArm { settings, .. } if settings.level == Dbfs(-30.0))
        )
    );
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let g = at(&t, -30.0);
    daemon_holds(&mut t, false, g);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-29.0]);
    assert!(stim(&mut t, StimEvent::Set(taken())).is_empty());
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    let g = at(&t, -29.0);
    daemon_holds(&mut t, false, g);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-28.0]);
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    assert_eq!(level_text(&t), "−29.0 dBFS");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
}

/// Between Enter on a sweep and its run starting, the bar is locked and nothing is sent; a
/// run refused then leaves it armed, nothing playing, and no change of the sweep sent.
#[test]
fn a_sweep_fired_locks_the_bar_until_its_run_answers() {
    let mut t = sweep_live();
    assert_eq!(sweep_update(&t.key("Enter")), Some(None));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
    assert_eq!(t.st.bar_locked(false), Some(Locked::Run));
    for m in [BarMsg::Level(-1), BarMsg::Output(1)] {
        let r = bar(&mut t, m);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(t.last_toast(), Locked::Run.text());
    }
    let r = t.key("Shift+ArrowDown");
    assert!(starts_nothing(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    let r = stim(&mut t, refused(StimCall::SweepRun));
    assert!(starts_nothing(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(t.st.stim_state(), Some(StimState::Armed));
    assert_eq!(level_text(&t), "−50.0 dBFS");
    assert!(t.st.stim_bar().fire.is_some());
}

/// Playing pink, a sine refused: the live signal is pink again as the daemon plays it, the
/// signal menu opens on it, and the next level step sends pink.
#[test]
fn a_refused_signal_goes_back_to_what_plays() {
    let mut t = live_pink(-20.0, true);
    let r = bar(&mut t, BarMsg::Signal(SignalKind::Sine));
    assert!(
        r.iter().any(
            |x| matches!(x, Request::StimSettings(d) if matches!(d.signal, Signal::Sine { .. }))
        ),
        "{r:?}"
    );
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Pink);
    assert_eq!(t.st.rig.stimulus.signal, Signal::Pink);
    assert_eq!(t.st.stim_bar().signal.text, "Pink");
    bar(&mut t, BarMsg::Menu(BarMenu::Signal));
    let pink = SignalKind::ALL.iter().position(|k| *k == SignalKind::Pink);
    assert!(
        matches!(t.st.overlay, Overlay::Bar(BarEdit::Menu { menu: BarMenu::Signal, index }) if Some(index) == pink)
    );
    t.key("Escape");
    let r = bar(&mut t, BarMsg::Level(-1));
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimSettings(d) if d.signal == Signal::Pink)),
        "{r:?}"
    );
}

/// A level refused while playing is never remembered; one taken is, once the mirror shows
/// it.
#[test]
fn only_a_level_the_daemon_took_is_remembered() {
    let remembered = |t: &T| t.st.prefs.stimulus.get(&RIG).map(|p| p.level);
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    assert_ne!(remembered(&t), Some(Dbfs(-19.0)));
    stim(&mut t, refused(StimCall::Set));
    let g = at(&t, -20.0);
    daemon_holds(&mut t, true, g);
    assert_eq!(remembered(&t), Some(Dbfs(-20.0)));
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    stim(&mut t, StimEvent::Set(taken()));
    assert_eq!(remembered(&t), Some(Dbfs(-20.0)));
    let g = at(&t, -19.0);
    daemon_holds(&mut t, true, g);
    assert_eq!(remembered(&t), Some(Dbfs(-19.0)));
}

/// Quick steps with no reply or mirror between them each build on the one before: none is
/// lost.
#[test]
fn quick_level_steps_each_build_on_the_last_sent() {
    let mut t = live_pink(-30.0, true);
    let sent: Vec<f64> = (0..3)
        .flat_map(|_| levels(&bar(&mut t, BarMsg::Level(1))))
        .collect();
    assert_eq!(sent, [-29.0, -28.0, -27.0]);
    // A mirror from before them changes nothing while they are on their way.
    let g = at(&t, -30.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-27.0));
    for _ in 0..3 {
        stim(&mut t, StimEvent::Set(taken()));
    }
    let g = at(&t, -27.0);
    daemon_holds(&mut t, true, g);
    assert_eq!(level_text(&t), "−27.0 dBFS");
}

/// The generator's own fire answered after a change made while it was on its way: that
/// change follows the fire, so it plays.
#[test]
fn a_change_made_while_the_fire_is_on_its_way_follows_it() {
    let mut t = live_pink(-30.0, false);
    assert!(matches!(t.key("Enter").as_slice(), [Request::StimFire(_)]));
    let r = bar(&mut t, BarMsg::Level(1));
    assert!(r.is_empty(), "{r:?}");
    let r = stim(&mut t, StimEvent::Fired(taken()));
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimSettings(d) if d.level == Dbfs(-29.0))),
        "{r:?}"
    );
    // The fire refused instead: the change goes out armed.
    let mut t = live_pink(-30.0, false);
    t.key("Enter");
    bar(&mut t, BarMsg::Level(1));
    let r = stim(&mut t, refused(StimCall::Fire));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimSettings(d) if d.level == Dbfs(-29.0))),
        "{r:?}"
    );
}

/// A change taken, as its reply says the daemon then holds it.
pub(super) fn taken_at(t: &mut T, db: f64) -> Vec<Request> {
    let g = at(t, db);
    stim(t, StimEvent::Set(gen_reply(Some(g), false)))
}

/// The second change refused while the mirror still shows the level before the first: the
/// first's reply is the daemon's newest answer, so the live level is the first's at once,
/// and the stale mirror after it changes nothing.
#[test]
fn a_refusal_takes_the_newest_reply_over_a_stale_mirror() {
    let mut t = live_pink(-10.0, true);
    bar(&mut t, BarMsg::Type(ac2_scene::stim_bar::BarField::Level));
    t.text("-40");
    assert_eq!(levels(&t.key("Enter")), [-40.0]);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(-1))), [-41.0]);
    taken_at(&mut t, -40.0);
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
    assert_eq!(level_text(&t), "−40.0 dBFS");
    let g = at(&t, -10.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
    assert_eq!(level_text(&t), "−40.0 dBFS");
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-39.0]);
}

/// A change taken, then a mirror from before it, then the fresh one: the live level never
/// goes back, and neither mirror sends anything.
#[test]
fn a_mirror_older_than_the_reply_is_passed_over() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    taken_at(&mut t, -19.0);
    let g = at(&t, -20.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-19.0));
    assert_eq!(level_text(&t), "−19.0 dBFS");
    let g = at(&t, -19.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-19.0));
    assert_eq!(level_text(&t), "−19.0 dBFS");
    assert_eq!(t.st.rig.due.lease.sets_in_flight, 0);
}

/// A change taken, then the daemon changing the level itself: a mirror that differs both
/// from the reply and from the mirror before it is taken at once.
#[test]
fn the_daemon_changing_the_settings_itself_is_followed() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    taken_at(&mut t, -19.0);
    let g = at(&t, -30.0);
    assert!(starts_nothing(&daemon_holds(&mut t, true, g)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(level_text(&t), "−30.0 dBFS");
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-29.0]);
}

/// A reply's expectation ends with its lease: a refusal in the next lease takes that
/// lease's mirror, never the last lease's answer.
#[test]
fn an_expectation_ends_with_its_lease() {
    let mut t = live_pink(-20.0, true);
    bar(&mut t, BarMsg::Level(1));
    taken_at(&mut t, -19.0);
    t.key("Escape");
    stim(&mut t, StimEvent::Stopped(None));
    assert!(t.st.rig.due.lease.newest.is_none());
    t.remirror(|s| {
        s.generator.set_owner(None);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    t.st.rig.stimulus.level = Dbfs(-30.0);
    t.key("Space");
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let g = at(&t, -30.0);
    daemon_holds(&mut t, false, g);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-29.0]);
    stim(&mut t, refused(StimCall::Set));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(level_text(&t), "−30.0 dBFS");
}

/// An arm answered after the app went idle by another route: with no stop sent since, the
/// lease is armed and so is the app; with a stop sent after it, the answer is ignored.
#[test]
fn a_late_arm_answer_arms_only_without_a_stop_since() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    let s = t.st.daemon().cloned().expect("a daemon state");
    t.conn(mirror_of(s, 2, Some("c1")));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    stim(&mut t, StimEvent::Armed(armed_reply()));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(t.st.stim_state(), Some(StimState::Armed));

    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    assert!(matches!(t.key("Escape").as_slice(), [Request::StimStop]));
    stim(&mut t, StimEvent::Lost("taken over".into()));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    let r = stim(&mut t, StimEvent::Armed(armed_reply()));
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(t.st.stim_state(), Some(StimState::Off));
}

fn session_replaced(t: &mut T) {
    t.conn(ConnEvent::Sessions(Box::new(
        crate::sessions::SessionOutcome {
            done: vec![crate::sessions::SessionDone::New],
            failed: None,
        },
    )));
}

/// The lease the app keeps between runs ends with a session it replaced: with nothing armed
/// or playing, nothing was taken away, so no fault is shown. Lost any other way, it is.
#[test]
fn a_lease_lost_to_a_session_replaced_says_nothing() {
    let mut t = T::new();
    session_replaced(&mut t);
    t.conn(ConnEvent::Stimulus(StimEvent::Lost("expired".into())));
    assert!(!t.last_toast().contains("lease lost"), "{}", t.last_toast());
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    // The next loss, with no session replaced since, is a fault.
    t.conn(ConnEvent::Stimulus(StimEvent::Lost("expired".into())));
    assert!(t.last_toast().contains("lease lost"), "{}", t.last_toast());
}

/// A lease lost with nothing armed and no session replaced is a fault.
#[test]
fn an_idle_lease_lost_otherwise_is_a_fault() {
    let mut t = T::new();
    t.conn(ConnEvent::Stimulus(StimEvent::Lost("expired".into())));
    assert!(t.last_toast().contains("lease lost"), "{}", t.last_toast());
}

/// An arm in flight counts as something held: its lease lost, even to a session replaced,
/// is a fault.
#[test]
fn a_lease_lost_with_an_arm_in_flight_is_a_fault() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    let s = t.st.daemon().cloned().expect("a daemon state");
    t.conn(mirror_of(s, 2, Some("c1")));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(t.st.rig.stimulus.arms_due > 0);
    session_replaced(&mut t);
    stim(&mut t, StimEvent::Lost("expired".into()));
    assert!(t.last_toast().contains("lease lost"), "{}", t.last_toast());
}

/// A sweep view with no sweep measurement: the bar shows this app's own noise while it plays,
/// and its level can be turned down there. Idle, there is no level to change.
#[test]
fn own_noise_is_turned_down_on_a_sweep_view_without_a_sweep_measurement() {
    let mut t = live_pink(-30.0, true);
    t.remirror(|s| s.measurements.clear());
    t.go(PaneKind::Distortion);
    assert!(t.st.sweep_view() && t.st.bar_sweep().is_none());
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    assert_eq!(t.st.bar_locked(false), None);
    let r = t.key("Down");
    let l = levels(&r);
    assert!(l.len() == 1 && l[0] < -30.0, "{r:?}");
    stim(&mut t, StimEvent::Stopped(None));
    t.remirror(|s| {
        s.generator.set_firing(false);
        s.generator.set_armed(false);
        s.generator.set_owner(None);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(t.st.bar_locked(false), Some(Locked::Sweep));
}
