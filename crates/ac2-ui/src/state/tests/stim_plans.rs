//! Reducer tests of a run set up on the stimulus (a sweep or a dynamics run): what it locks,
//! what the generator gets back, and that no set-up outlives the arm it was made for.

use super::*;
use ac2_scene::stim_bar::{BarField, Locked};

fn bar(t: &mut T, m: BarMsg) -> Vec<Request> {
    t.st.apply(Msg::Bar(m), &t.keys.clone())
}

/// A dynamics run armed, the generator's own level −30 dBFS waiting aside.
fn dynamics_armed() -> T {
    let (mut t, _) = super::dynamics::pane_with_run();
    t.pink_at(-30.0);
    let mut out = Vec::new();
    t.st.arm_dynamics(super::dynamics::MEAS, None, false, &mut out);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed));
    t
}

/// No plan, no run followed, no arm waiting, and the generator's own settings back.
fn nothing_set_up(t: &T, what: &str) {
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "{what}");
    assert!(t.st.rig.sweep.plan.is_none(), "{what}");
    assert!(t.st.rig.dynamics_run.plan.is_none(), "{what}");
    assert!(!t.st.rig.sweep.arm_after_stop, "{what}");
    assert!(t.st.rig.stimulus.own.is_none(), "{what}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0), "{what}");
}

/// A dynamics run plays its bursts at their own levels on its own outputs (the daemon
/// takes both from the measurement's config): the bar's level and outputs lock while it is
/// set up, so the bar never names a level the run will not play.
#[test]
fn a_dynamics_run_locks_the_level_and_outputs() {
    let mut t = dynamics_armed();
    let before = t.st.rig.stimulus.level;
    assert!(!t.st.stim_bar().level.editable);
    for m in [
        BarMsg::Level(-1),
        BarMsg::Wheel(BarField::Level, -3),
        BarMsg::Output(1),
    ] {
        let r = bar(&mut t, m);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(t.last_toast(), Locked::Bursts.text());
    }
    assert!(t.key("Shift+ArrowDown").is_empty());
    assert_eq!(t.st.rig.stimulus.level, before);
}

/// What happens to the rig in a test.
type Event = fn(&mut T);

/// The link lost, the link found again, an arm or a stop refused, a daemon restarted: once
/// the stimulus is idle after any of them, nothing set up is left for Space or Enter.
#[test]
fn no_set_up_outlives_the_arm_it_was_made_for() {
    let events: [(&str, Event); 5] = [
        ("link lost", |t| {
            t.conn(ConnEvent::Failed {
                down: ac2_scene::chrome::RigDown::Unreachable,
                target: "local daemon".into(),
                error: "not responding".into(),
                retry_in: std::time::Duration::from_secs(2),
            });
        }),
        ("link found", |t| {
            t.conn(ConnEvent::Connected {
                target: "local daemon".into(),
                server: "ac2d test".into(),
                client_id: ClientId("c1".into()),
                rig_id: RIG,
                name: "test rig".into(),
            });
        }),
        ("arm refused", |t| {
            t.st.rig.stimulus.phase = StimPhase::Arming;
            t.conn(ConnEvent::Stimulus(StimEvent::Failed("busy".into())));
        }),
        ("stop refused", |t| {
            t.st.rig.stimulus.phase = StimPhase::Stopping;
            t.st.rig.sweep.arm_after_stop = true;
            t.conn(ConnEvent::Stimulus(StimEvent::Failed("gone".into())));
        }),
        ("daemon restarted", |t| {
            let s = t.st.daemon().cloned().expect("a daemon state");
            t.conn(mirror_of(s, 2, Some("c1")));
        }),
    ];
    for (what, event) in events {
        let mut t = dynamics_armed();
        event(&mut t);
        nothing_set_up(&t, what);
    }
}

/// A stale dynamics set-up never rides along: a sweep armed replaces it, and Space on a
/// live view drops it and arms the generator's own signal at its own level.
#[test]
fn a_dynamics_set_up_gives_way_to_a_sweep_and_to_the_generator() {
    let mut t = dynamics_armed();
    t.st.rig.stimulus.phase = StimPhase::Idle;
    super::sweep::sweep_armed(&mut t);
    assert!(t.st.rig.dynamics_run.plan.is_none());
    assert!(t.st.rig.sweep.plan.is_some());

    let mut t = dynamics_armed();
    t.st.rig.stimulus.phase = StimPhase::Idle;
    t.go(PaneKind::Transfer);
    let r = t.key("Space");
    let sent: Vec<(Signal, Dbfs)> = r
        .iter()
        .filter_map(|x| match x {
            Request::StimArm { settings, .. } => Some((settings.signal, settings.level)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(Signal::Pink, Dbfs(-30.0))]);
    assert!(t.st.rig.dynamics_run.plan.is_none());
}

/// Outputs ticked in Settings while a sweep borrows the stimulus are the generator's: the
/// sweep plays its own, and the generator gets the new ones back, not the old.
#[test]
fn outputs_set_under_a_sweep_are_the_generators() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    let run_outputs = t.st.rig.stimulus.outputs.clone();
    // The open stream on the simulated rig the dialog lists, so a tick applies at once.
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.backend = BackendKind::Fake;
        }
    });
    open_outputs_row(&mut t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    t.key("ArrowDown");
    t.key("S");
    assert_eq!(t.st.rig.stimulus.outputs, run_outputs);
    t.key("Escape");
    t.key("Escape");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped));
    assert!(t.st.rig.sweep.plan.is_none());
    assert_eq!(t.st.rig.stimulus.outputs, vec![1]);
}

/// The wheel raises a level at most a decibel per frame, however many rows a fling sends;
/// down it goes as far as asked.
#[test]
fn a_wheel_fling_raises_the_level_one_decibel() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed));
    bar(&mut t, BarMsg::Wheel(BarField::Level, 12));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    bar(&mut t, BarMsg::Wheel(BarField::Level, -12));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-41.0));
}

/// A sweep's level lowered by the max, not by the operator, is not stored as its level:
/// Enter is refused with the sweep's above-max words until the operator sets one.
#[test]
fn a_sweep_level_the_max_lowered_is_not_stored() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    t.remirror(|s| s.generator.ceiling = Dbfs(-60.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-60.0));
    let r = t.key("Enter");
    assert!(
        !r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::sweep_above_max("Sweep 1", Dbfs(-50.0), Dbfs(-60.0))
    );
    bar(&mut t, BarMsg::Level(-1));
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
}

/// A level the max brought down at idle is what the rig remembers: the max raised again
/// does not bring back a level above what was last shown.
#[test]
fn a_level_the_max_lowered_is_remembered() {
    let mut t = T::new();
    t.pink_at(-20.0);
    t.st.remember_stimulus();
    t.remirror(|s| s.generator.ceiling = Dbfs(-30.0));
    t.remirror(|s| s.generator.ceiling = Dbfs(0.0));
    t.st.rig.stimulus.remembered_for = None;
    t.remirror(|_| {});
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// The Settings level and signal rows lock as the bar does.
#[test]
fn the_settings_rows_lock_as_the_bar_does() {
    let mut t = dynamics_armed();
    let before = (t.st.rig.stimulus.level, t.st.rig.stimulus.generator);
    open_signal_row(&mut t);
    let r = t.key("ArrowRight");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.last_toast(), Locked::Bursts.text());
    t.key("ArrowDown");
    t.key("ArrowDown");
    t.text("-20");
    t.key("Enter");
    let Overlay::Settings(s) = &t.st.overlay else {
        panic!("no settings");
    };
    assert_eq!(s.signal.error.as_deref(), Some(Locked::Bursts.text()));
    assert_eq!(
        (t.st.rig.stimulus.level, t.st.rig.stimulus.generator),
        before
    );
}

/// A run's level stepped is the run's, not the generator's own level set.
#[test]
fn stepping_a_borrowed_level_sets_no_generator_level() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    assert!(!t.st.rig.stimulus.level_set);
    bar(&mut t, BarMsg::Level(-1));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-51.0));
    assert!(!t.st.rig.stimulus.level_set);
}

/// A rate that cannot carry the sine of an armed generator is said, not acted on: the sine
/// falls back once the generator is idle.
#[test]
fn a_rate_change_never_changes_an_armed_signal() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.st.rig.stimulus.sine.freq = Hz(20_000.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed));
    let rate = |t: &mut T, hz: u32| {
        t.remirror(|s| {
            if let Some(o) = s.stream.open.as_mut() {
                o.sample_rate_hz = hz;
            }
        });
    };
    rate(&mut t, 32_000);
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(20_000.0));
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::refit_later(32_000));
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped));
    rate(&mut t, 32_000);
    assert_eq!(
        t.st.rig.stimulus.sine.freq,
        ac2_scene::stimulus::DEFAULT_SINE.freq
    );
}
