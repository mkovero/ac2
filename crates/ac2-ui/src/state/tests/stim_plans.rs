//! Reducer tests of a run set up on the stimulus (a sweep or a dynamics run): what it locks,
//! what the generator gets back, and that no set-up outlives the arm it was made for.

use super::stim_gens::stops;
use super::*;
use crate::conn::GenRef;
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::{BarField, Locked};

fn bar(t: &mut T, m: BarMsg) -> Vec<Request> {
    t.st.apply(Msg::Bar(m), &t.keys.clone())
}

/// A dynamics run armed, the generator's own level −30 dBFS waiting aside.
fn dynamics_armed() -> T {
    let (mut t, _) = super::dynamics::pane_with_run();
    t.pink_at(-30.0);
    let mut out = Vec::new();
    t.st.arm_dynamics(super::dynamics::MEAS, None, &mut out);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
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
            t.conn(ConnEvent::Stimulus(StimEvent::Failed {
                why: StimRefusal::Other,
                call: StimCall::Arm,
                msg: "busy".into(),
            }));
        }),
        ("stop refused", |t| {
            super::stim_live::mirror_shown(t, false);
            t.key("Escape");
            t.st.rig.sweep.arm_after_stop = true;
            // The state after the stop came, its answer did not.
            t.remirror(|s| s.generator.set_armed(false));
            t.conn(ConnEvent::Stimulus(StimEvent::Failed {
                why: StimRefusal::Other,
                call: StimCall::Stop,
                msg: "gone".into(),
            }));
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

/// A dynamics set-up disarmed never rides along: a sweep armed has its own, and Space on a
/// live view arms the generator's own signal at its own level.
#[test]
fn a_dynamics_set_up_gives_way_to_a_sweep_and_to_the_generator() {
    let disarmed = || {
        let mut t = dynamics_armed();
        t.key("Escape");
        t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
        t
    };
    let mut t = disarmed();
    super::sweep::sweep_armed(&mut t);
    assert!(t.st.rig.dynamics_run.plan.is_none());
    assert!(t.st.rig.sweep.plan.is_some());

    let mut t = disarmed();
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
    let held = t.st.rig.stimulus.settings();
    // The open stream on the simulated rig the dialog lists, so a tick applies at once; the
    // generator armed with the sweep's settings, as the daemon holds it after the arm.
    t.remirror(|s| {
        s.generator.set_armed(true);
        s.generator.set_settings(Some(held));
        s.generator
            .set_meas(super::fixtures::sweep_measurement().id);
        if let Some(o) = &mut s.stream.open {
            o.backend = BackendKind::Fake;
        }
    });
    open_outputs_row(&mut t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    t.key("ArrowDown");
    t.key("S");
    assert_eq!(t.st.rig.stimulus.outputs, run_outputs);
    assert!(
        dialog(&t)
            .notice
            .as_deref()
            .is_some_and(|n| n.ends_with("once the run set up ends (this app)")),
        "{:?}",
        dialog(&t).notice
    );
    t.key("Escape");
    t.key("Escape");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert!(t.st.rig.sweep.plan.is_none());
    assert_eq!(t.st.rig.stimulus.outputs, vec![1]);
}

/// The wheel raises a level at most a decibel per tenth of a second, however many rows a
/// fling sends over however many frames; down it goes as far as asked.
#[test]
fn a_wheel_fling_raises_the_level_one_decibel() {
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    bar(&mut t, BarMsg::Wheel(BarField::Level, 12));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    // The fling's next frames, within the tenth of a second: no further rise.
    bar(&mut t, BarMsg::Wheel(BarField::Level, 12));
    bar(&mut t, BarMsg::Wheel(BarField::Level, 3));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    let now = t.st.now_s;
    t.st.apply(
        Msg::Tick {
            now_s: now + 0.1,
            dt_s: 0.1,
        },
        &t.keys.clone(),
    );
    bar(&mut t, BarMsg::Wheel(BarField::Level, 12));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-28.0));
    bar(&mut t, BarMsg::Wheel(BarField::Level, -12));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
}

/// The max lowered while the sweep's arm is on its way (the daemon then disarms nothing
/// it has not armed yet): the level it lowered is not the sweep's, and Enter is refused with
/// the sweep's above-max words until the operator sets one.
#[test]
fn a_sweep_level_the_max_lowered_is_not_stored() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    lowered_while_arming(&mut t);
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

/// The max raised back over the sweep's level: its own level is back and Enter plays it.
#[test]
fn a_max_raised_again_gives_the_sweep_its_level_back() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    lowered_while_arming(&mut t);
    t.remirror(|s| s.generator.max_level = Dbfs(0.0));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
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
    t.remirror(|s| s.generator.max_level = Dbfs(-30.0));
    t.remirror(|s| s.generator.max_level = Dbfs(0.0));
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
    for _ in 0..3 {
        t.key("ArrowDown");
    }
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
    // No measurement shown: the bar is the rig's own, which the daemon's taking keeps.
    t.remirror(|s| s.measurements.clear());
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.st.rig.stimulus.sine.freq = Hz(20_000.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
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
    assert!(matches!(
        t.key("Space").as_slice(),
        [Request::StimStopGen(_)]
    ));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    rate(&mut t, 32_000);
    assert_eq!(
        t.st.rig.stimulus.sine.freq,
        ac2_scene::stimulus::DEFAULT_SINE.freq
    );
}

/// This app firing pink at −20 dBFS, the outputs menu open on the bar.
fn firing_with_menu_open() -> T {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    let mut s = daemon_state();
    s.generator.set_owner(Some(ClientId("c1".into())));
    s.generator.set_armed(true);
    s.generator.set_firing(true);
    s.generator.set_settings(Some(t.st.rig.stimulus.settings()));
    t.conn(mirror(s));
    bar(&mut t, BarMsg::Menu(ac2_scene::stim_bar::BarMenu::Outputs));
    assert!(matches!(t.st.overlay, Overlay::Bar(_)));
    t
}

/// A bar menu open when the stage view comes, by any route, closes: the stage view draws
/// no bar, so no output is ticked unseen; Esc and Space stop there, Enter does nothing.
#[test]
fn the_stage_view_closes_a_bar_menu_by_any_route() {
    let routes: [(&str, Event); 3] = [
        ("W twice", |t| {
            for _ in 0..2 {
                t.st.apply(Msg::Command(CommandId::MaximisePane), &t.keys.clone());
            }
        }),
        ("W, then F", |t| {
            t.st.apply(Msg::Command(CommandId::MaximisePane), &t.keys.clone());
            t.st.apply(Msg::Command(CommandId::Fullscreen), &t.keys.clone());
        }),
        ("restored or undone", |t| {
            t.st.fullscreen = true;
            t.st.panes_only = true;
            let now = t.st.now_s;
            t.st.apply(
                Msg::Tick {
                    now_s: now + 0.01,
                    dt_s: 0.01,
                },
                &t.keys.clone(),
            );
        }),
    ];
    for (what, route) in routes {
        for key in ["Space", "Enter", "Escape"] {
            let mut t = firing_with_menu_open();
            let outputs = t.st.rig.stimulus.outputs.clone();
            route(&mut t);
            assert!(t.st.stage_view(), "{what}");
            assert!(matches!(t.st.overlay, Overlay::None), "{what}");
            let r = t.key(key);
            let stops = r
                .iter()
                .any(|x| matches!(x, Request::StimStop | Request::StimStopGen(_)));
            assert_eq!(stops, key != "Enter", "{what}, {key}: {r:?}");
            assert_eq!(t.st.rig.stimulus.outputs, outputs, "{what}, {key}");
        }
    }
}

/// Armed, the stage view's Space disarms the generator it disarms elsewhere, Enter fires
/// nothing; disarmed, Space arms nothing.
#[test]
fn the_stage_view_space_disarms_and_never_arms() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("W");
    t.key("F11");
    assert!(t.st.stage_view());
    let r = t.key("Enter");
    assert!(r.is_empty(), "{r:?}");
    let shown = t.st.rig.due.gens.shown;
    let r = t.key("Space");
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimStopGen(g) if *g == shown)),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    let r = t.key("Space");
    assert!(r.is_empty(), "{r:?}");
}

/// The sweep's measurement edited (here or by another client) or deleted after Space: the
/// set-up ends, disarmed, and Enter cannot play settings the bar never showed.
#[test]
fn a_sweep_measurement_changed_after_space_disarms() {
    for deleted in [false, true] {
        let mut t = T::new();
        super::sweep::sweep_armed(&mut t);
        let mut s = t.st.daemon().cloned().expect("a daemon state");
        if deleted {
            s.measurements.retain(|m| m.config.name != "Sweep 1");
        } else {
            for m in &mut s.measurements {
                if let MeasKind::Sweep { config } = &mut m.config.kind {
                    config.levels = vec![Dbfs(-20.0)];
                }
            }
        }
        let r = t.conn(mirror(s));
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
}

/// The same for a dynamics run set up.
#[test]
fn a_dynamics_measurement_changed_after_space_disarms() {
    let mut t = dynamics_armed();
    let name =
        t.st.rig
            .dynamics_run
            .plan
            .as_ref()
            .map(|p| p.name.clone())
            .expect("a plan");
    let mut s = t.st.daemon().cloned().expect("a daemon state");
    for m in &mut s.measurements {
        if let MeasKind::Dynamics { config } = &mut m.config.kind {
            config.carrier = Hz(500.0);
        }
    }
    let r = t.conn(mirror(s));
    assert_eq!(stops(&r), [GenRef::meas(MeasId(12))], "{r:?}");
    assert_eq!(t.last_toast(), ac2_scene::stim_rows::plan_changed(&name));
    assert!(t.st.rig.dynamics_run.plan.is_none());
}

/// Arming a dynamics run, before the daemon says what it plays, the bar shows the run's
/// carrier, not the operator's pink.
#[test]
fn an_arming_dynamics_run_shows_its_carrier() {
    let (mut t, _) = super::dynamics::pane_with_run();
    t.pink_at(-30.0);
    let mut out = Vec::new();
    t.st.arm_dynamics(super::dynamics::MEAS, None, &mut out);
    let b = t.st.stim_bar();
    let text = b.signal.text.to_lowercase();
    assert!(
        text.contains("sine") && !text.contains("pink"),
        "{:?}",
        b.signal
    );
}

/// The link lost and found again: a run the daemon still lists as this client's is still
/// followed; one it does not list is dropped.
#[test]
fn a_run_the_daemon_still_lists_is_followed_after_reconnecting() {
    for listed in [true, false] {
        let mut t = T::new();
        let run = sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        });
        t.st.rig.sweep.run = Some(run.id);
        t.conn(ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::Unreachable,
            target: "local daemon".into(),
            error: "not responding".into(),
            retry_in: std::time::Duration::from_secs(2),
        });
        let mut s = daemon_state();
        if listed {
            s.sweep = Some(run.clone());
        }
        t.connect(s);
        assert_eq!(t.st.rig.sweep.run.is_some(), listed, "listed: {listed}");
    }
}

/// A change refused while armed: the level the daemon still plays is the bar's again.
#[test]
fn a_refused_change_takes_back_what_the_daemon_plays() {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-30.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let settings = t.st.rig.stimulus.settings();
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_armed(true);
        s.generator.set_settings(Some(settings));
    });
    let r = bar(&mut t, BarMsg::Level(1));
    assert!(!r.is_empty());
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    t.conn(ConnEvent::Stimulus(StimEvent::Failed {
        why: StimRefusal::Other,
        call: StimCall::Set,
        msg: "refused".into(),
    }));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// The max brought to −60 dBFS while the sweep's arm is on its way, then the arm landing.
fn lowered_while_arming(t: &mut T) {
    t.st.rig.stimulus.phase = StimPhase::Arming;
    t.st.rig.stimulus.arms_due = 1;
    t.remirror(|s| s.generator.max_level = Dbfs(-60.0));
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
}

/// Pink armed at −50 dBFS by this app.
fn pink_armed() -> T {
    let mut t = T::new();
    // No measurement shown: the bar is the rig's own, which the daemon's taking keeps.
    t.remirror(|s| s.measurements.clear());
    t.pink_at(-50.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t
}

/// The daemon's generator as the mirror shows it: `owner`'s, armed or firing, with
/// `settings`.
fn generator(t: &mut T, owner: &str, firing: bool, settings: GeneratorSettings) {
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId(owner.into())));
        s.generator.set_armed(true);
        s.generator.set_firing(firing);
        s.generator.set_settings(Some(settings));
    });
}

/// The daemon disarms by itself when the max level comes below the armed level: the app
/// is idle too, says why, and neither Enter nor a level step arms anything.
#[test]
fn the_daemon_disarming_for_a_lowered_max_makes_the_app_idle() {
    for firing in [false, true] {
        let mut t = pink_armed();
        let ours = t.st.rig.stimulus.settings();
        if firing {
            t.key("Enter");
            t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
        }
        generator(&mut t, "c1", firing, ours);
        t.remirror(|s| {
            s.generator.max_level = Dbfs(-60.0);
            s.generator.set_armed(false);
            s.generator.set_firing(false);
        });
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle, "firing: {firing}");
        assert_eq!(
            t.last_toast(),
            ac2_scene::stim_rows::disarmed_by_daemon(Some(Dbfs(-60.0)))
        );
        assert_eq!(t.st.rig.stimulus.level, Dbfs(-60.0));
        assert!(t.key("Enter").is_empty());
        assert_eq!(t.last_toast(), ac2_scene::stim_bar::NOT_ARMED);
        let r = bar(&mut t, BarMsg::Level(-1));
        assert!(
            !r.iter().any(|x| matches!(
                x,
                Request::StimSettings(_) | Request::StimFire(_) | Request::StimArm { .. }
            )),
            "{r:?}"
        );
    }
}

/// The same with a sweep set up: the set-up ends with the disarm, and Enter runs nothing.
#[test]
fn the_daemon_disarming_ends_a_sweep_set_up() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    super::stim_live::mirror_shown(&mut t, false);
    t.remirror(|s| {
        s.generator.max_level = Dbfs(-60.0);
        s.generator.set_armed(false);
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(t.st.rig.sweep.plan.is_none());
    let r = t.key("Enter");
    assert!(
        !r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
}

/// A sweep's run refused after its fire sent the bar's level as the measurement's: the
/// set-up stands for what was sent, so the daemon's measurement now matching it is no
/// change and the sweep stays armed.
#[test]
fn a_refused_sweep_run_keeps_the_set_up_it_sent() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    bar(&mut t, BarMsg::Level(-1));
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(
            x,
            Request::Sweep {
                update: Some(_),
                ..
            }
        )),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Failed {
        why: StimRefusal::Other,
        call: StimCall::SweepRun,
        msg: "busy".into(),
    }));
    let mut s = t.st.daemon().cloned().expect("a daemon state");
    for m in &mut s.measurements {
        if let MeasKind::Sweep { config } = &mut m.config.kind {
            config.levels = vec![Dbfs(-51.0)];
        }
    }
    t.conn(mirror(s));
    assert!(t.st.rig.sweep.plan.is_some());
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
}

/// Another client's stimulus armed while this app's sweep is set up: the bar shows this
/// app's sweep, the other a chip beside it, never its level under the sweep.
#[test]
fn another_clients_stimulus_never_shows_under_this_apps_sweep() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    let mut theirs = t.st.rig.stimulus.settings();
    theirs.level = Dbfs(-10.0);
    theirs.signal = Signal::Pink;
    generator(&mut t, "c9", false, theirs);
    let b = t.st.stim_bar();
    assert_ne!(b.level.text, "−10.0 dBFS");
    assert_eq!(
        b.gen_chips.len() + usize::from(b.gen_more.is_some()),
        1,
        "{b:?}"
    );
}
