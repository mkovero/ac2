//! What the bar names is what Space, Enter, S, X and the stops act on, whatever row is
//! marked; and only the operator, or a restore, changes which measurement that is.

use super::stim_gens::{gens, meas_gen};
use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{DynamicsStatus, LevelStepsFailure, LevelStepsStatus};

const MAIN_L: MeasId = MeasId(1);
const TOWER: MeasId = MeasId(3);
const SWEEP: MeasId = MeasId(5);
const DYN: MeasId = super::dynamics::MEAS;
const STEPS: MeasId = super::level_steps::MEAS;

/// `entry` compared behind pane `p`'s lead.
fn compare(t: &mut T, p: PaneId, entry: EntryRef) {
    let v = t.st.layout.view_mut(p).expect("the pane");
    v.with = With::of(&[Pick::here(entry)]);
}

/// A click on trace `id`'s row in the list.
fn pick_trace(t: &mut T, id: u32) {
    t.st.apply(Msg::SelectTrace(TraceId(id)), &t.keys);
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(id)));
}

fn armed_meas(r: &[Request]) -> Option<MeasId> {
    r.iter().find_map(|q| match q {
        Request::StimArm { meas, .. } => *meas,
        _ => None,
    })
}

fn fires(r: &[Request]) -> bool {
    r.iter().any(|q| {
        matches!(
            q,
            Request::StimFire(_)
                | Request::Sweep { .. }
                | Request::DynamicsRun { .. }
                | Request::LevelStepsRun { .. }
        )
    })
}

/// The measurements `r`'s calls start or stop.
fn started_or_stopped(r: &[Request]) -> Vec<MeasId> {
    calls(r)
        .iter()
        .filter_map(|(c, _)| match c {
            Command::MeasStart { meas } | Command::MeasStop { meas } => Some(*meas),
            _ => None,
        })
        .collect()
}

fn source(t: &T) -> Option<String> {
    t.st.stim_bar().source.map(|f| f.text)
}

/// Esc and Shift+Esc each stop, with the marked row and the bar as they were.
fn stops_from(make: impl Fn() -> T) {
    for k in ["Escape", "Shift+Escape"] {
        let mut t = make();
        let (bar, row) = (t.st.bar_gen(), t.st.rig.selected);
        let r = t.key(k);
        assert!(
            r.iter().any(|q| match q {
                Request::StimStop => true,
                Request::StimStopGen(g) => *g == bar,
                _ => false,
            }),
            "{k}: {r:?}"
        );
        assert_eq!((t.st.bar_gen(), t.st.rig.selected), (bar, row), "{k}");
    }
}

/// A dynamics run filed under Main L, compared into the dynamics measurement's pane and
/// marked, while Main L's generator is armed.
fn dynamics_trace_under_main_l() -> T {
    let mut t = T::new();
    let mut s = super::dynamics::with_runs(&[(14, 1), (15, 2)]);
    s.traces[1].edit.owner = TraceOwner::Meas { meas: MAIN_L };
    t.conn(mirror(s));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(DYN);
    compare(&mut t, p, EntryRef::Trace { trace: TraceId(15) });
    t.st.legend_pick(p, ac2_scene::trace::TraceKey::Stored(TraceId(15)));
    gens(&mut t, vec![meas_gen(1, -20.0, &[0], true)]);
    gens(&mut t, vec![meas_gen(1, -20.0, &[0], false)]);
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(15)));
    t
}

#[test]
fn a_dynamics_panes_keys_are_its_own_measurements() {
    let mut t = dynamics_trace_under_main_l();
    assert_eq!(t.st.bar_gen(), GenRef::meas(DYN));
    assert_eq!(source(&t).as_deref(), Some("Studer VCA"));
    let r = t.key("Enter");
    assert!(!fires(&r), "nothing of the bar's is armed: {r:?}");
    let r = t.key("S");
    assert!(started_or_stopped(&r).is_empty(), "{r:?}");
    // The runs to replay are asked first; the carrier then arms.
    t.key("Space");
    let r = t.key("Enter");
    assert_eq!(armed_meas(&r), Some(DYN), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = t.key("Enter");
    assert!(
        r.iter()
            .any(|q| matches!(q, Request::DynamicsRun { meas: DYN, .. })),
        "{r:?}"
    );
    stops_from(dynamics_trace_under_main_l);
}

/// Main L's transfer pane with a run of the sweep compared and its row marked.
fn sweep_trace_on_transfer() -> T {
    let mut t = T::new();
    let mut s = super::sweep::sweep_state();
    s.traces = vec![sweep_meta(20)];
    t.conn(mirror(s));
    t.go(PaneKind::Transfer);
    let p = t.st.layout.focus;
    compare(&mut t, p, EntryRef::Trace { trace: TraceId(20) });
    pick_trace(&mut t, 20);
    assert_eq!(t.st.layout.focus, p);
    t
}

#[test]
fn a_sweeps_run_compared_on_a_transfer_pane_leaves_the_keys_to_the_lead() {
    let mut t = sweep_trace_on_transfer();
    assert_eq!(t.st.bar_gen(), GenRef::meas(MAIN_L));
    assert_eq!(source(&t).as_deref(), Some("Main L · rig settings"));
    let r = t.key("X");
    assert!(
        matches!(r.as_slice(), [Request::FindDelay { meas: MAIN_L, .. }]),
        "{r:?}"
    );
    assert_eq!(started_or_stopped(&t.key("S")), [MAIN_L]);
    let r = t.key("Space");
    assert_eq!(armed_meas(&r), Some(MAIN_L), "{r:?}");
    stops_from(|| {
        let mut t = sweep_trace_on_transfer();
        gens(&mut t, vec![meas_gen(1, -20.0, &[0], true)]);
        t
    });
}

/// A level-steps pane with a sweep's run compared and marked: Space arms the level steps.
fn sweep_trace_on_steps() -> T {
    let mut t = T::new();
    let mut s = super::level_steps::with_runs(&[(14, 1)]);
    s.measurements.push(sweep_measurement());
    s.traces.push(sweep_meta(20));
    t.conn(mirror(s));
    let p = super::level_steps::pane(&mut t);
    compare(&mut t, p, EntryRef::Trace { trace: TraceId(20) });
    pick_trace(&mut t, 20);
    assert_eq!(t.st.layout.focus, p);
    t
}

#[test]
fn space_on_a_level_steps_pane_arms_its_own_measurement() {
    let mut t = sweep_trace_on_steps();
    assert_eq!(t.st.bar_gen(), GenRef::meas(STEPS));
    assert_eq!(source(&t).as_deref(), Some("Rack L steps"));
    assert!(started_or_stopped(&t.key("S")).is_empty());
    let r = t.key("Space");
    assert_eq!(armed_meas(&r), Some(STEPS), "{r:?}");
    stops_from(|| {
        let mut t = sweep_trace_on_steps();
        t.key("Space");
        t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
        t
    });
}

/// The other way round: a level-steps run compared on a sweep's pane.
#[test]
fn space_on_a_sweep_pane_arms_its_sweep() {
    let mut t = T::new();
    let mut s = super::level_steps::with_runs(&[(14, 1)]);
    s.measurements.push(sweep_measurement());
    t.conn(mirror(s));
    let p = super::level_steps::pane(&mut t);
    t.st.layout.view_mut(p).expect("pane").meas = Some(SWEEP);
    compare(&mut t, p, EntryRef::Trace { trace: TraceId(14) });
    pick_trace(&mut t, 14);
    assert_eq!(t.st.bar_gen(), GenRef::meas(SWEEP));
    let r = t.key("Space");
    assert_eq!(armed_meas(&r), Some(SWEEP), "{r:?}");
}

/// The run on pane `p` plays; the operator goes to Main L's transfer pane; the run ends as
/// `end` says: the row, the focus and the bar stay where the operator went.
fn went_on_to_main_l(t: &mut T, end: impl FnOnce(&mut State)) {
    t.st.apply(Msg::SelectMeas(MAIN_L), &t.keys);
    t.put(PaneKind::Transfer);
    t.st.apply(Msg::FocusPane(t.st.layout.focus), &t.keys);
    let (focus, row) = (t.st.layout.focus, t.st.rig.selected);
    assert_eq!(row, Some(MAIN_L));
    t.remirror(end);
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert_eq!(t.st.layout.focus, focus);
    assert_eq!(t.st.rig.selected, row);
    assert_eq!(t.st.rig.selected_trace, None);
    assert_eq!(t.st.bar_gen(), GenRef::meas(MAIN_L));
    let r = t.key("Space");
    assert_eq!(armed_meas(&r), Some(MAIN_L), "{r:?}");
}

#[test]
fn a_sweeps_end_leaves_what_the_operator_went_on_to() {
    let mut t = T::new();
    super::sweep::sweep_armed(&mut t);
    t.key("Enter");
    let playing = SweepStatus::Playing {
        level: 1,
        repeat: 1,
    };
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(playing.clone()),
    ))));
    t.remirror(|s| s.sweep = Some(sweep_run(playing)));
    went_on_to_main_l(&mut t, |s| {
        s.traces.push(sweep_meta(7));
        s.sweep = Some(sweep_run(SweepStatus::Done {
            traces: vec![TraceId(7)],
        }));
    });
    let said: Vec<&str> =
        t.st.toasts
            .list
            .iter()
            .map(|x| x.text.as_str())
            .filter(|x| x.contains("of Sweep 1"))
            .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(!said[0].contains("runs it again"), "{said:?}");
}

#[test]
fn a_dynamics_runs_end_leaves_what_the_operator_went_on_to() {
    let mut t = T::new();
    t.conn(mirror(super::dynamics::with_runs(&[])));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(DYN);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    let playing = DynamicsStatus::Playing {
        step: 2,
        steps: 4,
        phase: ac2_proto::model::DynamicsPhase::Burst,
    };
    t.conn(ConnEvent::Stimulus(StimEvent::DynamicsStarted(Box::new(
        super::dynamics::run(playing),
    ))));
    went_on_to_main_l(&mut t, |s| {
        s.traces.push(super::dynamics::run_meta(20, 1));
        s.dynamics = Some(super::dynamics::run(DynamicsStatus::Done {
            trace: TraceId(20),
        }));
    });
}

#[test]
fn a_level_steps_runs_end_leaves_what_the_operator_went_on_to() {
    let done = LevelStepsStatus::Done { trace: TraceId(21) };
    let stopped = LevelStepsStatus::Failed {
        reason: LevelStepsFailure::Stopped,
        msg: "stopped".into(),
        trace: Some(TraceId(21)),
    };
    for end in [done, stopped] {
        let mut t = T::new();
        t.conn(mirror(super::level_steps::with_runs(&[])));
        super::level_steps::pane(&mut t);
        t.key("Space");
        t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
        t.key("Enter");
        let playing = LevelStepsStatus::Playing { step: 1, steps: 3 };
        t.conn(ConnEvent::Stimulus(StimEvent::LevelStepsStarted(Box::new(
            super::level_steps::run(playing),
        ))));
        went_on_to_main_l(&mut t, |s| {
            s.traces.push(super::level_steps::run_meta(21, 1));
            s.level_steps = Some(super::level_steps::run(end));
        });
    }
}

/// Two transfer panes, Delay tower's focused; Main L's row was the one chosen.
fn tower_focused() -> T {
    let mut t = T::new();
    t.conn(mirror(four()));
    t.fill = false;
    let ir = t.ir_pane();
    t.st.layout.view_mut(ir).expect("pane").meas = Some(TOWER);
    t.st.apply(Msg::SelectMeas(MAIN_L), &t.keys);
    t.st.apply(Msg::FocusPane(ir), &t.keys);
    assert_eq!(t.st.rig.selected, Some(MAIN_L));
    assert_eq!(t.st.bar_gen(), GenRef::meas(TOWER));
    t
}

/// The bar and the marked row are of `id`, and the focused pane shows it.
#[track_caller]
fn agree_on(t: &T, id: MeasId) {
    assert_eq!(t.st.rig.selected, Some(id));
    assert_eq!(t.st.bar_gen(), GenRef::meas(id));
    let f = t.st.layout.focus;
    assert_eq!(t.st.pane_meas(f).map(|m| m.id), Some(id));
}

/// A daemon restarted makes its measurements again: the row the operator had chosen stays
/// chosen and the focus goes to its pane, whether they come at once or one by one; only
/// with that one gone is it the focused pane's.
#[test]
fn after_a_restart_the_chosen_row_stays_and_its_pane_has_the_focus() {
    let mut t = tower_focused();
    t.conn(mirror_of(four(), 77, None));
    agree_on(&t, MAIN_L);

    let without = |id: MeasId| {
        let mut s = four();
        s.measurements.retain(|m| m.id != id);
        s
    };
    let mut t = tower_focused();
    t.conn(mirror_of(without(TOWER), 77, None));
    agree_on(&t, MAIN_L);
    t.conn(mirror_of(four(), 77, None));
    agree_on(&t, MAIN_L);

    let mut t = tower_focused();
    t.conn(mirror_of(without(MAIN_L), 77, None));
    agree_on(&t, TOWER);
}

/// The link lost and found, as the link says it, the daemon as it was.
fn lose_the_link(t: &mut T) {
    let s = t.st.daemon().cloned().expect("a state");
    t.conn(ConnEvent::Failed {
        target: "local daemon".into(),
        error: "gone".into(),
        down: ac2_scene::chrome::RigDown::Unreachable,
        retry_in: std::time::Duration::from_secs(1),
    });
    t.connect(s);
}

/// The panes on screen stay the measurement's whose row brought them however often the link
/// goes, with a guest's pane or a compared row marked: an edit is stored with it.
#[test]
fn the_panes_keep_their_owner_through_link_losses() {
    for compared in [false, true] {
        let mut t = T::new();
        t.fill = false;
        t.conn(mirror(four()));
        t.st.apply(Msg::SelectMeas(MAIN_L), &t.keys);
        let own = t.st.layout.focus;
        t.st.legend_pick(own, ac2_scene::trace::TraceKey::Live(MAIN_L));
        if compared {
            compare(&mut t, own, EntryRef::Group { meas: TOWER });
        } else {
            t.key("N");
            let f = t.st.layout.focus;
            t.st.layout.view_mut(f).expect("a pane").meas = Some(TOWER);
        }
        let p = t.st.layout.focus;
        t.st.legend_pick(p, ac2_scene::trace::TraceKey::Live(TOWER));
        assert_eq!(t.st.rig.choice.own_panes, Some(MAIN_L));
        for loss in 1..=3 {
            lose_the_link(&mut t);
            assert_eq!(t.st.rig.selected, Some(TOWER), "{compared} {loss}");
            assert_eq!(t.st.bar_gen(), GenRef::meas(TOWER), "{compared} {loss}");
            let r = t.key("N");
            let stored: Vec<MeasId> = calls(&r)
                .iter()
                .filter_map(|(c, _)| match c {
                    Command::MeasLayout { meas, .. } => Some(*meas),
                    _ => None,
                })
                .collect();
            assert_eq!(stored, [MAIN_L], "{compared} {loss}: {r:?}");
            t.st.apply(Msg::FocusPane(p), &t.keys);
        }
    }
}

/// Main L chosen, then a run's measurement on its pane; its run plays under another client,
/// or under this one through a link lost and found: the bar names what the keys act on.
#[test]
fn a_run_playing_is_named_on_the_bar() {
    let run_of = |s: &mut State, id: MeasId, owner: &str, firing: bool| {
        let mut g = meas_gen(id.0, -20.0, &[0], firing);
        g.kind = ac2_proto::model::GenKind::Run { level: Dbfs(-20.0) };
        s.generator.generators = vec![g];
        let owner = ClientId(owner.into());
        if !firing {
            return;
        }
        if id == STEPS {
            let mut r = super::level_steps::run(LevelStepsStatus::Playing { step: 1, steps: 3 });
            r.owner = owner;
            s.level_steps = Some(r);
        } else if id == DYN {
            let mut r = super::dynamics::run(DynamicsStatus::Playing {
                step: 1,
                steps: 4,
                phase: ac2_proto::model::DynamicsPhase::Burst,
            });
            r.owner = owner;
            s.dynamics = Some(r);
        } else {
            let mut r = sweep_run(SweepStatus::Playing {
                level: 1,
                repeat: 1,
            });
            r.owner = owner;
            s.sweep = Some(r);
        }
    };
    for (id, kind) in [
        (SWEEP, PaneKind::Distortion),
        (DYN, PaneKind::Dynamics),
        (STEPS, PaneKind::Distortion),
    ] {
        let start = || {
            let mut t = T::new();
            let mut s = super::level_steps::with_runs(&[]);
            s.measurements.push(sweep_measurement());
            s.measurements.push(super::dynamics::measurement());
            t.conn(mirror(s));
            t.fill = false;
            t.go(PaneKind::Spectrum);
            let p = t.st.layout.focus;
            t.go(PaneKind::Transfer);
            assert_eq!(source(&t).as_deref(), Some("Main L · rig settings"));
            let v = t.st.layout.view_mut(p).expect("a pane");
            (v.kind, v.meas) = (kind, Some(id));
            t.st.apply(Msg::FocusPane(p), &t.keys);
            t
        };
        let named = |t: &T, what: &str| {
            let name = t.st.meas(id).expect("listed").config.name.clone();
            assert_eq!(source(t), Some(name), "{what}");
            assert_eq!(t.st.rig.due.gens.shown, GenRef::meas(id), "{what}");
        };
        let mut t = start();
        named(&t, "idle");
        t.remirror(|s| run_of(s, id, "c2", false));
        named(&t, "another client's, armed");
        t.remirror(|s| run_of(s, id, "c2", true));
        named(&t, "another client's, playing");

        let mut t = start();
        t.key("Space");
        named(&t, "arming");
        t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
        named(&t, "armed");
        t.key("Enter");
        named(&t, "fired");
        t.remirror(|s| run_of(s, id, "c1", true));
        lose_the_link(&mut t);
        named(&t, "playing, the link back");
    }
}

/// A row the operator chose while the pane still waited stays chosen.
#[test]
fn a_row_chosen_while_a_pane_waits_stays_marked() {
    let mut t = tower_focused();
    let mut first = four();
    first.measurements.retain(|m| m.id != TOWER);
    t.conn(mirror_of(first, 77, None));
    let p = t.pane(PaneKind::Spectrum);
    t.st.legend_pick(p, ac2_scene::trace::TraceKey::Live(MeasId(2)));
    t.conn(mirror_of(four(), 77, None));
    assert_eq!(t.st.rig.selected, Some(MeasId(2)));
}

/// The app started again on the panes it was closed with, its daemon listing its
/// measurements at once or a session later.
#[test]
fn at_the_start_the_marked_row_is_the_focused_panes() {
    let was = tower_focused();
    for at_once in [true, false] {
        let mut t = T::fresh();
        let prefs = crate::prefs::UiPrefs {
            layout: was.st.layout_prefs(),
            ..Default::default()
        };
        t.st.set_prefs(prefs);
        let mut none = four();
        none.measurements.clear();
        t.connect(if at_once { four() } else { none });
        t.conn(mirror(four()));
        assert_eq!(t.st.bar_gen(), GenRef::meas(TOWER), "{at_once}");
        assert_eq!(t.st.rig.selected, Some(TOWER), "{at_once}");
    }
}

/// A row click and Enter with no message between: Enter fires what the click brought to
/// the bar, never what was there before.
#[test]
fn enter_right_after_a_row_click_acts_on_the_row() {
    let mut t = tower_focused();
    gens(&mut t, vec![meas_gen(3, -20.0, &[0], false)]);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    t.st.update(Msg::SelectMeas(MAIN_L), &t.keys.clone());
    assert_eq!(t.st.rig.due.gens.shown, GenRef::meas(MAIN_L));
    let r = t.st.update(
        Msg::Key(Chord::parse("Enter").expect("a chord")),
        &t.keys.clone(),
    );
    assert!(!format!("{r:?}").contains("StimFire"), "{r:?}");
}

/// Delay tower compared on Main L's pane and marked: the delay banner and Alt+K are of
/// Delay tower, as X is.
#[test]
fn the_delay_banner_and_the_resolution_are_the_compared_rows() {
    let mut t = T::new();
    let mut s = with_delays(four());
    // Main L has a delay, Delay tower none.
    s.delays.retain(|d| d.meas != TOWER);
    t.conn(mirror(s));
    super::tf_group::tf_frames(&mut t, &[1, 3]);
    t.go(PaneKind::Transfer);
    let p = t.st.layout.focus;
    compare(&mut t, p, EntryRef::Group { meas: TOWER });
    let banner = |t: &T| {
        let now = crate::scenes::Now {
            instant: std::time::Instant::now(),
            wall: WallNs(0),
        };
        let size = ac2_scene::primitives::Viewport::new(1000.0, 450.0);
        let theme = ac2_scene::theme::Theme::dark();
        let s = crate::scenes::transfer(&t.st, p, &theme, size, now);
        s.banners
            .iter()
            .any(|b| b.text.contains("NO DELAY ESTIMATE"))
    };
    for (row, none) in [(MAIN_L, false), (TOWER, true)] {
        t.st.apply(Msg::SelectMeas(row), &t.keys);
        assert_eq!(t.st.layout.focus, p);
        assert_eq!(banner(&t), none, "{row:?}");
        let r = t.key("Alt+K");
        assert!(
            calls(&r)
                .iter()
                .any(|(c, _)| matches!(c, Command::MeasUpdate { meas, .. } if *meas == row)),
            "{row:?}: {r:?} {}",
            t.last_toast()
        );
        t.ack(&r);
    }
}

/// The measurement armed is deleted before Enter: nothing plays, and nothing else does in
/// its place.
#[test]
fn enter_after_the_armed_measurement_was_deleted_plays_nothing() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -20.0, &[0], false)]);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    t.remirror(|s| {
        s.measurements.retain(|m| m.id != MAIN_L);
        s.generator.generators.clear();
    });
    let r = t.key("Enter");
    assert!(!fires(&r), "{r:?}");

    for steps in [false, true] {
        let mut t = T::new();
        t.conn(mirror(super::level_steps::with_runs(&[])));
        let p = super::level_steps::pane(&mut t);
        if !steps {
            t.remirror(|s| s.measurements.push(super::dynamics::measurement()));
            let v = t.st.layout.view_mut(p).expect("pane");
            v.kind = PaneKind::Dynamics;
            v.meas = Some(DYN);
        }
        let id = if steps { STEPS } else { DYN };
        let r = t.key("Space");
        assert_eq!(armed_meas(&r), Some(id), "{r:?}");
        t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
        t.remirror(|s| {
            s.measurements.retain(|m| m.id != id);
            s.generator.generators.clear();
        });
        let r = t.key("Enter");
        assert!(!fires(&r), "{id:?}: {r:?}");
        assert!(!t.st.run_planned(), "{id:?}");
    }
}
