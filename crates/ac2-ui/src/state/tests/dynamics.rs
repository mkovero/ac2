//! Reducer tests of the Dynamics pane: the form, the curves from the step tables, the keys,
//! the envelopes asked for on demand, and a run from Space to the stored trace.

use super::*;
use ac2_proto::model::layout::{DynamicsMetric, DynamicsView};
use ac2_proto::model::{DynamicsConfig, DynamicsRun, DynamicsStatus, DynamicsTable};
use ac2_proto::samples::OneGen;
use ac2_proto::units::DynamicsId;
use ac2_scene::dynamics::Side;

pub(super) const MEAS: MeasId = MeasId(12);

fn config() -> DynamicsConfig {
    let MeasKind::Dynamics { config } = ac2_proto::samples::dynamics_measurement().config.kind
    else {
        unreachable!()
    };
    DynamicsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        // Below the test daemon's ceiling (−10 dBFS).
        bursts: vec![Dbfs(-20.0), Dbfs(-14.0)],
        ..config
    }
}

pub(super) fn measurement() -> Measurement {
    let mut m = ac2_proto::samples::dynamics_measurement();
    m.config.kind = MeasKind::Dynamics { config: config() };
    m
}

pub(super) fn run_meta(id: u32, number: u32) -> TraceMeta {
    let base = fixtures::sweep_meta(id);
    TraceMeta {
        kind: TraceKind::Dynamics,
        edit: TraceEdit {
            owner: TraceOwner::Meas { meas: MEAS },
            name: format!("Run {number}"),
            ..base.edit
        },
        source: TraceSource::Dynamics {
            meas: MEAS,
            meas_name: "Studer VCA".into(),
            run: DynamicsId(number),
            number,
            epoch: StreamEpoch(2),
        },
        ..base
    }
}

/// The sample table with a second input: one run, two curves (VCA L, VCA R).
fn table() -> DynamicsTable {
    let mut t = ac2_proto::samples::dynamics_data().table();
    let mut r = t.inputs[0].clone();
    r.input = 5;
    r.name = "VCA R".into();
    t.inputs.push(r);
    t
}

pub(super) fn run(status: DynamicsStatus) -> DynamicsRun {
    DynamicsRun {
        id: DynamicsId(3),
        meas: MEAS,
        owner: ClientId("c1".into()),
        name: "Run 1".into(),
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        carrier: Hz(1000.0),
        onset: ac2_proto::model::DynamicsOnset::Zero,
        pilot: Dbfs(-33.0),
        bursts: vec![Dbfs(-8.0), Dbfs(0.0)],
        durations: vec![Seconds(0.001), Seconds(0.1)],
        rest_max: Seconds(30.0),
        rests_from: None,
        longest: Seconds(130.0),
        status,
        started_at: WallNs(0),
        clocks_lost: None,
    }
}

pub(super) fn with_runs(runs: &[(u32, u32)]) -> State {
    let mut s = daemon_state();
    s.measurements.push(measurement());
    s.generator.set_owner(Some(ClientId("c1".into())));
    s.traces = runs.iter().map(|(id, n)| run_meta(*id, *n)).collect();
    s
}

/// A Dynamics pane on the measurement, focused, its run's table in.
pub(super) fn pane_with_run() -> (T, PaneId) {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[(14, 1)])));
    t.conn(ConnEvent::DynamicsTable(TraceId(14), Box::new(table())));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(MEAS);
    (t, p)
}

#[test]
fn the_chooser_opens_the_dynamics_form_and_it_creates_without_playing() {
    let mut t = T::new();
    t.st.open_new_measurement(&t.keys.clone());
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no chooser");
    };
    let at = ac2_scene::new_meas::NewKind::ALL
        .iter()
        .position(|k| *k == ac2_scene::new_meas::NewKind::Dynamics)
        .expect("listed");
    assert!(
        c.choices[at].label.starts_with("Dynamics — "),
        "{:?}",
        c.choices[at]
    );
    let mut out = Vec::new();
    t.st.new_measurement_pick(at, &mut out);
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no form: {:?}", t.st.overlay);
    };
    assert_eq!(f.kind, FormKind::Dynamics);
    assert_eq!(f.text(crate::forms::FieldId::Name), "Dynamics 1");
    assert!(f.set_channel(crate::forms::FieldId::Reference, 0));
    // No pilot typed: refused in place, nothing sent.
    let r = t.key("Enter");
    assert!(r.is_empty(), "{r:?}");
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("the form closed");
    };
    assert!(
        f.error.as_deref().is_some_and(|e| e.contains("pilot")),
        "{:?}",
        f.error
    );
    f.set_text(crate::forms::FieldId::Pilot, "-33");
    // Above the daemon's ceiling (−10 dBFS): made all the same, with a note; its run refuses.
    f.set_text(crate::forms::FieldId::Bursts, "-20, -8");
    f.set_text(crate::forms::FieldId::Durations, "10ms, 1s");
    let r = t.key("Enter");
    let Some(Request::CreateMeas { config }) = r.first() else {
        panic!("{r:?} {:?} {}", t.st.overlay, t.last_toast());
    };
    let MeasKind::Dynamics { config: c } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(c.reference_input, 0);
    assert_eq!(c.measurement_inputs, vec![1]);
    assert_eq!(c.pilot, Dbfs(-33.0));
    assert_eq!(c.bursts, vec![Dbfs(-20.0), Dbfs(-8.0)]);
    assert!(
        t.last_toast().contains("above the max level")
            && t.last_toast().contains("raise the max level"),
        "{}",
        t.last_toast()
    );
    assert_eq!(c.durations, vec![Seconds(0.01), Seconds(1.0)]);
    assert!(!r.iter().any(|x| matches!(x, Request::StimArm { .. })));
}

/// The default lengths are valid at the default carrier: a burst holds 3 of its periods.
#[test]
fn the_default_lengths_are_valid_at_the_default_carrier() {
    let mut t = T::new();
    dynamics_dialog(&mut t);
    let Some(Request::CreateMeas { config }) = t.key("Enter").into_iter().next() else {
        panic!("{:?}", t.st.overlay);
    };
    let MeasKind::Dynamics { config: c } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(c.carrier, Hz(1000.0));
    let shortest = c.durations.iter().map(|d| d.0).fold(f64::MAX, f64::min);
    assert!(shortest * c.carrier.0 >= 3.0, "{:?}", c.durations);
    assert_eq!(c.durations.last(), Some(&Seconds(10.0)));
}

/// The dialog open with its levels typed.
fn dynamics_dialog(t: &mut T) {
    let at = ac2_scene::new_meas::NewKind::ALL
        .iter()
        .position(|k| *k == ac2_scene::new_meas::NewKind::Dynamics);
    t.st.open_new_measurement(&t.keys.clone());
    t.st.new_measurement_pick(at.expect("listed"), &mut Vec::new());
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no form: {:?}", t.st.overlay);
    };
    assert!(f.set_channel(crate::forms::FieldId::Reference, 0));
    f.set_text(crate::forms::FieldId::Pilot, "-33");
    f.set_text(crate::forms::FieldId::Bursts, "-20");
}

/// What the daemon refuses comes back into the dialog with everything typed; the next
/// answer, or one over another window, does not.
#[test]
fn a_refused_dynamics_dialog_is_open_again_as_it_was() {
    let refused = |t: &mut T| {
        t.conn(ConnEvent::Reply {
            what: "new measurement Dynamics 1".into(),
            result: Err("invalid: a 1 ms burst is too short".into()),
        });
    };
    let mut t = T::new();
    dynamics_dialog(&mut t);
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!();
    };
    f.set_text(crate::forms::FieldId::Durations, "1ms, 5ms");
    let typed: Vec<String> = f.fields.iter().map(|f| f.display()).collect();
    assert_eq!(t.key("Enter").len(), 1);
    assert_eq!(t.st.overlay, Overlay::None);
    refused(&mut t);
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("no dialog: {:?}", t.st.overlay);
    };
    assert_eq!(f.error.as_deref(), Some("a 1 ms burst is too short"));
    let now: Vec<String> = f.fields.iter().map(|f| f.display()).collect();
    assert_eq!(now, typed);
    t.key("Escape");
    refused(&mut t);
    assert_eq!(t.st.overlay, Overlay::None);

    dynamics_dialog(&mut t);
    assert_eq!(t.key("Enter").len(), 1);
    t.key("Ctrl+K");
    let palette = t.st.overlay.clone();
    refused(&mut t);
    assert_eq!(t.st.overlay, palette);
    assert!(t.last_toast().contains("too short"), "{}", t.last_toast());
}

#[test]
fn every_input_of_every_run_is_a_curve_and_the_keys_change_the_picks() {
    let (mut t, p) = pane_with_run();
    let curves = t.st.dynamics_curves(p);
    let names: Vec<&str> = curves.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["VCA L · Run 1", "VCA R · Run 1"]);
    let modes = |t: &T| t.st.layout.view(p).expect("pane").modes.dynamics;
    assert_eq!(modes(&t).view, DynamicsView::Steps);
    t.key("G");
    assert_eq!(modes(&t).view, DynamicsView::Envelopes);
    t.key("Shift+G");
    t.key("Shift+G");
    assert_eq!(modes(&t).view, DynamicsView::Table);
    t.key("K");
    assert_eq!(modes(&t).metric, DynamicsMetric::AttackTau);
    t.key("Shift+K");
    t.key("Shift+K");
    assert_eq!(modes(&t).metric, DynamicsMetric::Drift);
    // B: A moves to the second curve; Shift+B: B passes through none.
    t.key("B");
    assert!(matches!(modes(&t).a, Side::Curve(c) if c.input == 5));
    t.key("Shift+B");
    t.key("Shift+B");
    t.key("Shift+B");
    assert!(
        matches!(modes(&t).b, Side::Off | Side::Curve(_)),
        "{:?}",
        modes(&t).b
    );
    t.key("D");
    assert!(modes(&t).thd);
    t.key("E");
    assert!(modes(&t).all_levels);
    // Z / X move the picked step among the run's levels and lengths, stopping at the ends.
    t.key("Shift+Z");
    let s = modes(&t).step.expect("picked");
    t.key("Shift+Z");
    assert_eq!(modes(&t).step, Some(s), "the loudest level is the end");
}

#[test]
fn the_envelopes_view_asks_for_the_picked_steps_envelopes_once() {
    let (mut t, p) = pane_with_run();
    let r = t.key("G");
    let asked: Vec<_> = r
        .iter()
        .filter_map(|x| match x {
            Request::DynamicsEnvelope { trace, input, step } => Some((*trace, *input, *step)),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 2, "one per curve: {r:?}");
    assert!(asked.iter().all(|(t, _, _)| *t == TraceId(14)));
    // Asked once: the next pass asks nothing until the pick changes.
    let r = t.key("D");
    assert!(
        !r.iter()
            .any(|x| matches!(x, Request::DynamicsEnvelope { .. })),
        "{r:?}"
    );
    let env = ac2_proto::samples::dynamics_data()
        .envelope(4, asked[0].2)
        .expect("the sample's step");
    t.conn(ConnEvent::DynamicsEnvelope {
        key: asked[0],
        result: Ok(Box::new(env)),
    });
    let held = t.st.dynamics_curves(p);
    let modes = t.st.layout.view(p).expect("pane").modes.dynamics;
    let theme = ac2_scene::theme::Theme::dark();
    let curves = t.st.dynamics_frame_curves(&held, &modes, &theme);
    assert!(curves[0].envelope.is_some());
}

#[test]
fn space_arms_the_carrier_at_the_loudest_burst_and_enter_runs_it() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(MEAS);
    let r = t.key("Space");
    let Some(Request::StimArm { settings, meas, .. }) =
        r.iter().find(|x| matches!(x, Request::StimArm { .. }))
    else {
        panic!("{r:?} {:?} {}", t.st.overlay, t.last_toast());
    };
    assert_eq!(*meas, Some(MEAS), "the measurement's own generator");
    assert_eq!(settings.level, Dbfs(-14.0));
    assert_eq!(
        settings.signal,
        Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false
        }
    );
    assert_eq!(settings.outputs, vec![0]);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert!(t.last_toast().contains("Studer VCA"), "{}", t.last_toast());
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(
            x,
            Request::DynamicsRun {
                meas: MEAS,
                rests_from: None,
                ..
            }
        )),
        "{r:?}"
    );
    let playing = DynamicsStatus::Playing {
        step: 2,
        steps: 4,
        phase: ac2_proto::model::DynamicsPhase::Burst,
    };
    t.conn(ConnEvent::Stimulus(StimEvent::DynamicsStarted(Box::new(
        run(playing.clone()),
    ))));
    t.remirror(|s| s.dynamics = Some(run(playing)));
    assert!(
        t.st.pane_heading(p, std::time::Instant::now())
            .ends_with("step 2 of 4 · burst"),
        "{}",
        t.st.pane_heading(p, std::time::Instant::now())
    );
    t.remirror(|s| {
        s.dynamics = Some(run(DynamicsStatus::Done { trace: TraceId(20) }));
        s.traces.push(run_meta(20, 1));
    });
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(20)));
    assert!(t.st.rig.dynamics_run.run.is_none());
    let said = t.last_toast();
    assert!(
        said.contains(" of Studer VCA stored: Space runs it again"),
        "{said}"
    );
}

#[test]
fn a_measurement_with_runs_asks_whether_to_replay_one_s_rests() {
    let (mut t, _) = pane_with_run();
    t.key("Space");
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no question: {:?}", t.st.overlay);
    };
    assert_eq!(c.choices.len(), 2);
    assert!(c.choices[1].label.contains("Run 1"), "{:?}", c.choices);
    let r = t.st.apply(Msg::Choose(Some(1)), &t.keys.clone());
    assert!(
        r.iter().any(|x| matches!(x, Request::StimArm { .. })),
        "{r:?} {}",
        t.last_toast()
    );
    assert_eq!(
        t.st.rig
            .dynamics_run
            .plan
            .as_ref()
            .and_then(|p| p.rests_from),
        Some(TraceId(14))
    );
}

/// A finished run whose data the pane shows is not "no data yet" in the tree; one whose
/// table is still to come is.
#[test]
fn the_tree_says_no_data_only_of_a_run_without_its_table() {
    let (mut t, _) = pane_with_run();
    let says = |t: &mut T| -> String {
        t.st.rig.unfolded.insert(TraceOwner::Meas { meas: MEAS });
        let rows = t.st.tree_rows();
        let row = rows.iter().find(|r| r.name == "Run 1").expect("the run");
        row.details[0].clone()
    };
    let s = says(&mut t);
    assert!(s.contains("dynamics run") && !s.contains("no data"), "{s}");
    t.st.rig.dynamics.tables.clear();
    let s = says(&mut t);
    assert!(s.contains("no data yet"), "{s}");
}

#[test]
fn a_failed_run_raises_a_banner_with_the_daemons_reason() {
    let (mut t, p) = pane_with_run();
    t.st.rig.dynamics_run.run = Some(DynamicsId(3));
    t.remirror(|s| {
        s.dynamics = Some(run(DynamicsStatus::Failed {
            reason: ac2_proto::model::DynamicsFailure::Mismatch,
            msg: "the reference does not match the programme".into(),
        }));
    });
    assert_eq!(
        t.last_toast(),
        "dynamics run failed: the reference does not match the programme"
    );
    assert!(t.st.rig.dynamics_run.run.is_none());
    // The toast goes; the pane keeps saying why until the next run is armed.
    let heading = |t: &T| t.st.pane_heading(p, std::time::Instant::now());
    assert!(
        heading(&t).ends_with("run failed: the reference does not match the programme"),
        "{}",
        heading(&t)
    );
    // The stop of the run's generator lands; the question of the rests, then the arm.
    t.conn(ConnEvent::StimFor {
        r#gen: crate::conn::GenRef::meas(MEAS),
        ev: StimEvent::Stopped(None),
    });
    t.key("Space");
    t.key("Enter");
    assert!(!heading(&t).contains("run failed"), "{}", heading(&t));
}

/// The arm of a run refused: the pane's heading says why, an owned output in the toast's
/// words, until the next arm.
#[test]
fn a_run_refused_at_its_arm_says_why_on_its_pane() {
    let refusals = [
        (StimRefusal::Other, "stimulus: the stream closed"),
        (
            StimRefusal::OutputOwned {
                output: 0,
                owner: ac2_proto::model::GenKey::Meas { meas: MEAS },
            },
            "output 1 is ",
        ),
    ];
    for (why, says) in refusals {
        let mut t = T::new();
        t.conn(mirror(with_runs(&[])));
        t.go(PaneKind::Spectrum);
        let p = t.st.layout.focus;
        let v = t.st.layout.view_mut(p).expect("a pane");
        v.kind = PaneKind::Dynamics;
        v.meas = Some(MEAS);
        t.key("Space");
        t.conn(ConnEvent::Stimulus(StimEvent::Failed {
            call: StimCall::Arm,
            why,
            msg: "the stream closed".into(),
        }));
        let heading = |t: &T| t.st.pane_heading(p, std::time::Instant::now());
        let h = heading(&t);
        assert!(h.contains(&format!("run refused: {says}")), "{h}");
        assert!(h.ends_with(&t.last_toast()), "{h} / {}", t.last_toast());
        t.key("Space");
        assert!(!heading(&t).contains("refused"), "{}", heading(&t));
    }
}

/// A run the daemon refuses: the pane's heading says why until the next run is sent.
#[test]
fn a_refused_run_says_why_on_its_pane_until_the_next_run() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(MEAS);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Failed {
        call: StimCall::DynamicsRun,
        why: StimRefusal::Other,
        msg: "input 3 is not captured".into(),
    }));
    let heading = |t: &T| t.st.pane_heading(p, std::time::Instant::now());
    assert!(
        heading(&t).ends_with("run refused: stimulus: input 3 is not captured"),
        "{}",
        heading(&t)
    );
    // Still armed: Enter sends the next run, and the reason goes.
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::DynamicsRun { .. })),
        "{r:?}"
    );
    assert!(!heading(&t).contains("refused"), "{}", heading(&t));
}

/// A dynamics run, fire requested or playing: Space and Enter leave it alone; Esc stops
/// and discards it and stops no transfer.
#[test]
fn space_and_enter_leave_a_dynamics_run_alone() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Dynamics;
    v.meas = Some(MEAS);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = t.key("Enter");
    assert!(
        r.iter().any(|x| matches!(x, Request::DynamicsRun { .. })),
        "{r:?}"
    );
    for key in ["Enter", "Space"] {
        assert!(t.key(key).is_empty(), "fire requested: {key}");
    }
    let playing = DynamicsStatus::Playing {
        step: 1,
        steps: 4,
        phase: ac2_proto::model::DynamicsPhase::Burst,
    };
    t.conn(ConnEvent::Stimulus(StimEvent::DynamicsStarted(Box::new(
        run(playing),
    ))));
    for key in ["Enter", "Space"] {
        assert!(t.key(key).is_empty(), "playing: {key}");
    }
    let r = t.key("Escape");
    assert!(r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
    assert!(!t.st.rig.stimulus.stop_transfers);
}

/// A dynamics run set up plays at its loudest burst on its outputs; disarmed, the generator
/// has its own level back, and the bar locks the signal while the run is set up.
#[test]
fn a_dynamics_run_hands_the_generator_its_level_back() {
    let (mut t, _) = pane_with_run();
    t.pink_at(-30.0);
    let mut out = Vec::new();
    t.st.arm_dynamics(MEAS, None, &mut out);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-14.0));
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let b = t.st.stim_bar();
    assert!(!b.signal.editable && b.second.is_some_and(|(_, f)| !f.editable));
    assert!(matches!(
        t.key("Space").as_slice(),
        [Request::StimStopGen(_)]
    ));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// A dynamics run's generator is a run's (the daemon names no signal for it): the bar on
/// its pane shows its carrier from the measurement, never "Sweep", whoever plays it.
#[test]
fn a_dynamics_run_generator_shows_its_carrier() {
    let (mut t, _) = pane_with_run();
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId("c2".into())));
        s.generator.set_run(MEAS, Dbfs(-14.0), &[0]);
        s.generator.set_armed(true);
        s.generator.set_firing(true);
    });
    let b = t.st.stim_bar();
    assert_eq!(b.signal.text, "Sine", "{b:?}");
    assert!(!format!("{b:?}").contains("Sweep"), "{b:?}");
    assert_eq!(b.level.text, "−14.0 dBFS");
}

/// With its pane focused the bar shows what the dynamics run plays, before a run and once
/// it has ended: never the stimulus of the live measurement looked at before.
#[test]
fn before_and_after_a_run_the_bar_shows_the_dynamics_measurements_settings() {
    let (mut t, p) = pane_with_run();
    let other = t.pane(PaneKind::Transfer);
    t.st.apply(Msg::FocusPane(other), &t.keys);
    t.st.apply(Msg::FocusPane(p), &t.keys);
    let check = |t: &T, when: &str| {
        let b = t.st.stim_bar();
        let source = b.source.as_ref().map(|f| f.text.as_str());
        assert_eq!(source, Some("Studer VCA"), "{when}");
        assert_eq!(b.signal.text, "Sine", "{when}");
        assert_eq!(b.level.text, "−14.0 dBFS", "{when}");
        assert_eq!(b.outputs.text, "out 1", "{when}");
        assert!(!b.level.editable && !b.outputs.editable && !b.signal.editable);
        assert_eq!(
            t.st.bar_locked(false),
            Some(ac2_scene::stim_bar::Locked::Sweep)
        );
    };
    check(&t, "before");
    let mut out = Vec::new();
    t.st.arm_dynamics(MEAS, None, &mut out);
    t.st.end_sweep_mode();
    t.st.rig.stimulus.phase = StimPhase::Idle;
    check(&t, "after");
}

/// Without a run the pane names both keys; while one plays it asks for neither.
#[test]
fn an_empty_dynamics_pane_says_space_arms_and_enter_plays() {
    let (mut t, p) = pane_with_run();
    t.conn(mirror(with_runs(&[])));
    let note = |t: &T| {
        let now = crate::scenes::Now {
            instant: std::time::Instant::now(),
            wall: WallNs(0),
        };
        let theme = ac2_scene::theme::Theme::dark();
        let size = ac2_scene::primitives::Viewport::new(1200.0, 700.0);
        crate::scenes::dynamics(&t.st, p, &t.keys, &theme, size, now).note
    };
    assert_eq!(
        note(&t).as_deref(),
        Some("no run of Studer VCA yet: Space arms one, Enter plays it")
    );
    t.remirror(|s| {
        s.dynamics = Some(run(DynamicsStatus::Playing {
            step: 1,
            steps: 4,
            phase: ac2_proto::model::DynamicsPhase::Burst,
        }));
    });
    assert_eq!(
        note(&t).as_deref(),
        Some("Studer VCA: its run plays — drawn once it is stored")
    );
}
