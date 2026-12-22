//! Reducer tests of replies and mirrors crossing: a disarm mirrored while a fire was on
//! its way, a stop's reply ahead of the mirror, a late refusal after a disarm already said,
//! and a sweep run sent again before its stored settings are mirrored.

use super::stim_live::{at, bar, levels, live_pink, refused, stim, sweep_live};
use super::*;
use ac2_proto::samples::OneGen;

/// The fire's reply, stamped before the daemon disarmed (the mirror said so while the fire
/// was on its way and was passed over then): judged once the reply lands, so the bar never
/// says playing over silence.
#[test]
fn a_disarm_mirrored_while_the_fire_was_on_its_way_is_judged_after_it() {
    let mut t = live_pink(-20.0, false);
    t.key("Enter");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
    let fired = gen_reply(Some(at(&t, -20.0)), true);
    t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::FireRequested);
    stim(&mut t, StimEvent::Fired(fired));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::disarmed_by_daemon(None)
    );
}

/// The stop's reply names the generator revision it left: a mirror older than it (still
/// showing this client playing) keeps the bar saying the stop; one as new ends the wait.
#[test]
fn a_mirror_older_than_the_stop_reply_keeps_the_wait() {
    let mut t = live_pink(-20.0, true);
    let before = t.st.daemon().cloned().expect("a daemon state");
    t.key("Escape");
    stim(&mut t, StimEvent::Stopped(Some(taken())));
    assert!(t.st.rig.stimulus.stopped_unmirrored);
    t.conn(mirror(before));
    assert!(
        t.st.rig.stimulus.stopped_unmirrored,
        "a mirror from before the stop"
    );
    t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    assert!(!t.st.rig.stimulus.stopped_unmirrored);
}

/// A change sent before a daemon disarm the app has already said: refused as not armed,
/// it is that same disarm and says nothing more.
#[test]
fn a_late_not_armed_after_a_disarm_says_nothing_more() {
    let mut t = live_pink(-20.0, true);
    assert_eq!(levels(&bar(&mut t, BarMsg::Level(1))), [-19.0]);
    t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    let said = t.st.toasts.list.len();
    let r = stim(
        &mut t,
        StimEvent::Failed {
            call: StimCall::Set,
            why: StimRefusal::NotArmed,
            msg: "not armed".into(),
        },
    );
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.toasts.list.len(), said);
}

/// The sweep's new settings stored, its run refused: the next Enter runs on the edit rev
/// the store answered, not the mirror's older one (which the daemon would call stale).
#[test]
fn a_sweep_run_sent_again_goes_on_the_stored_edit_rev() {
    let mut t = sweep_live();
    assert!(levels(&bar(&mut t, BarMsg::Level(-1))).is_empty());
    t.key("Enter");
    let meas = t.st.rig.sweep.plan.as_ref().expect("a plan").meas;
    stim(
        &mut t,
        StimEvent::SweepStored {
            meas,
            edit_rev: Rev(9_999),
        },
    );
    stim(&mut t, refused(StimCall::SweepRun));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    let r = t.key("Enter");
    let base = r.iter().find_map(|x| match x {
        Request::Sweep { base, update, .. } => Some((*base, update.is_some())),
        _ => None,
    });
    assert_eq!(base, Some((Rev(9_999), false)), "{r:?}");
}

/// Connected again with no state yet, the bar shows no generator: Space arms nothing, Enter
/// fires nothing even when armed, and Esc still sends its stop.
#[test]
fn nothing_starts_before_the_daemons_state_is_here() {
    for armed in [false, true] {
        let mut t = T::new();
        t.adhoc();
        t.pink_at(-20.0);
        t.st.rig.mirror = None;
        assert!(t.st.connected());
        let key = if armed {
            t.st.rig.stimulus.phase = StimPhase::Armed;
            "Enter"
        } else {
            "Space"
        };
        let r = t.key(key);
        assert!(
            !r.iter()
                .any(|r| matches!(r, Request::StimArm { .. } | Request::StimFire(_))),
            "{key}: {r:?}"
        );
        assert!(t.last_toast().contains("has not arrived yet"), "{key}");
        let r = t.key("Esc");
        assert!(r.iter().any(|r| matches!(r, Request::StimStop)), "{r:?}");
    }
}
