//! Reducer tests of a level-steps measurement in the app: the chooser's form, the Sweep /
//! distortion pane drawing its run (curves or the CLI's table, a level cursor, V through
//! the runs), a run from Space to the stored trace, and the stimulus bar's list of levels.

use super::*;
use ac2_proto::model::{LevelStepsConfig, LevelStepsRun, LevelStepsStatus};
use ac2_proto::samples::OneGen;
use ac2_proto::units::LevelStepsId;
use ac2_scene::distortion::StepsLook;

pub(super) const MEAS: MeasId = MeasId(13);

fn config() -> LevelStepsConfig {
    LevelStepsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        frequencies: vec![Hz(1000.0)],
        // Below the test daemon's max level (−10 dBFS).
        levels: vec![Dbfs(-40.0), Dbfs(-20.0), Dbfs(-12.0)],
        dwell: Seconds(2.0),
    }
}

pub(super) fn measurement() -> Measurement {
    let mut m = ac2_proto::samples::level_steps_measurement();
    m.config.kind = MeasKind::LevelSteps { config: config() };
    m
}

pub(super) fn run_meta(id: u32, number: u32) -> TraceMeta {
    let base = fixtures::sweep_meta(id);
    TraceMeta {
        kind: TraceKind::LevelSteps,
        edit: TraceEdit {
            owner: TraceOwner::Meas { meas: MEAS },
            name: format!("Run {number}"),
            ..base.edit
        },
        source: TraceSource::LevelSteps {
            meas: MEAS,
            meas_name: "Rack L steps".into(),
            run: LevelStepsId(number),
            number,
            epoch: StreamEpoch(2),
        },
        ..base
    }
}

pub(super) fn run_data(id: u32, number: u32) -> (Arc<TraceData>, Arc<GridDef>) {
    let (d, g) = sweep_data(id);
    let mut d = (*d).clone();
    d.meta = run_meta(id, number);
    d.sweep = None;
    d.level_steps = Some(Box::new(ac2_proto::samples::level_steps_data()));
    (Arc::new(d), g)
}

pub(super) fn run(status: LevelStepsStatus) -> LevelStepsRun {
    LevelStepsRun {
        id: LevelStepsId(3),
        meas: MEAS,
        owner: ClientId("c1".into()),
        name: "Run 1".into(),
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        played: vec![Hz(999.755_859_375)],
        levels: config().levels,
        dwell: Seconds(2.0),
        status,
        started_at: WallNs(0),
        clocks_lost: Vec::new(),
    }
}

pub(super) fn with_runs(runs: &[(u32, u32)]) -> State {
    let mut s = daemon_state();
    s.measurements.push(measurement());
    s.generator.set_owner(Some(ClientId("c1".into())));
    s.traces = runs.iter().map(|(id, n)| run_meta(*id, *n)).collect();
    s
}

/// A Sweep / distortion pane on the measurement, focused.
pub(super) fn pane(t: &mut T) -> PaneId {
    t.go(PaneKind::Spectrum);
    let p = t.st.layout.focus;
    let v = t.st.layout.view_mut(p).expect("a pane");
    v.kind = PaneKind::Distortion;
    v.meas = Some(MEAS);
    p
}

fn texts(t: &T, p: PaneId) -> Vec<String> {
    let now = crate::scenes::Now {
        instant: std::time::Instant::now(),
        wall: WallNs(0),
    };
    let s = crate::scenes::sweep(
        &t.st,
        p,
        &ac2_scene::theme::Theme::dark(),
        ac2_scene::primitives::Viewport::new(1200.0, 700.0),
        now,
    )
    .scene();
    s.layers
        .iter()
        .flat_map(|l| &l.labels)
        .map(|l| l.text.clone())
        .collect()
}

#[test]
fn the_chooser_lists_level_steps_and_its_form_creates_without_playing() {
    let mut t = T::new();
    t.st.open_new_measurement(&t.keys.clone());
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no chooser");
    };
    let at = ac2_scene::new_meas::NewKind::ALL
        .iter()
        .position(|k| *k == ac2_scene::new_meas::NewKind::LevelSteps)
        .expect("listed");
    assert_eq!(
        c.choices[at].label,
        "Level steps — a sine stepped through levels: gain, THD and THD+N against level"
    );
    let mut out = Vec::new();
    t.st.new_measurement_pick(at, &mut out);
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("no form: {:?}", t.st.overlay);
    };
    assert_eq!(f.kind, FormKind::LevelSteps);
    assert_eq!(f.text(crate::forms::FieldId::Name), "Level steps 1");
    assert_eq!(f.text(crate::forms::FieldId::Frequencies), "1000");
    assert!(f.set_channel(crate::forms::FieldId::Reference, 0));
    // No levels typed: refused in place, nothing sent.
    let r = t.key("Enter");
    assert!(r.is_empty(), "{r:?}");
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("the form closed");
    };
    assert!(f.error.is_some());
    f.set_text(crate::forms::FieldId::Level, "-40, -20, -12");
    let r = t.key("Enter");
    let Some(Request::CreateMeas { config }) = r.first() else {
        panic!("{r:?} {:?} {}", t.st.overlay, t.last_toast());
    };
    let MeasKind::LevelSteps { config: c } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(c.reference_input, 0);
    assert_eq!(c.frequencies, vec![Hz(1000.0)]);
    assert_eq!(c.levels, config_levels());
    assert_eq!(c.dwell, Seconds(2.0));
    assert!(!r.iter().any(|x| matches!(x, Request::StimArm { .. })));
}

fn config_levels() -> Vec<Dbfs> {
    config().levels
}

#[test]
fn the_pane_draws_the_run_and_g_shows_the_clis_table() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[(14, 1)])));
    let (d, g) = run_data(14, 1);
    t.conn(ConnEvent::Trace(d, g));
    let p = pane(&mut t);
    assert_eq!(t.st.scope(), crate::keys::Scope::LevelSteps);
    let curves = texts(&t, p);
    for want in [
        "gain dB re reference",
        "dB re fundamental",
        "in Input 5",
        "pupu in 6",
    ] {
        assert!(curves.iter().any(|x| x == want), "{want}: {curves:?}");
    }
    // The arrows put the cursor on a level: it starts on the highest, then steps down.
    t.key("ArrowLeft");
    assert_eq!(t.st.steps_panes[&p].cursor, Some(-3.0));
    t.key("ArrowLeft");
    assert_eq!(t.st.steps_panes[&p].cursor, Some(-20.0));
    let at = texts(&t, p);
    assert!(at.iter().any(|x| x.contains("−20.0 dBFS")), "{at:?}");
    t.key("G");
    assert_eq!(t.st.steps_panes[&p].look, StepsLook::Table);
    let table = texts(&t, p);
    assert!(
        table
            .iter()
            .any(|x| x.contains("3 of 6 steps (incomplete)")),
        "{table:?}"
    );
    t.key("Shift+G");
    assert_eq!(t.st.steps_panes[&p].look, StepsLook::Curves);
    // Keys of the sweep pane that mean nothing here are not in its table.
    for k in ["Shift+I", "E", "K"] {
        let c = crate::keys::Chord::parse(k).expect(k);
        assert_eq!(
            t.keys.lookup(crate::keys::Scope::LevelSteps, c),
            None,
            "{k}"
        );
    }
}

#[test]
fn v_steps_through_the_runs_of_the_measurement() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[(14, 1), (15, 2)])));
    for (id, n) in [(14, 1), (15, 2)] {
        let (d, g) = run_data(id, n);
        t.conn(ConnEvent::Trace(d, g));
    }
    let p = pane(&mut t);
    assert_eq!(t.st.pane_steps(p).map(|d| d.meta.id), Some(TraceId(15)));
    t.key("V");
    assert_eq!(t.st.pane_steps(p).map(|d| d.meta.id), Some(TraceId(14)));
    t.key("Shift+V");
    assert_eq!(t.st.pane_steps(p).map(|d| d.meta.id), Some(TraceId(15)));
}

#[test]
fn without_a_run_the_pane_says_how_to_make_one() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    let p = pane(&mut t);
    let x = texts(&t, p);
    assert!(
        x.iter()
            .any(|x| x.starts_with("Rack L steps: no run yet — Space arms the level steps")),
        "{x:?}"
    );
    t.remirror(|s| {
        s.level_steps = Some(run(LevelStepsStatus::Playing { step: 1, steps: 3 }));
    });
    let x = texts(&t, p);
    let plays = "Rack L steps: its run plays — drawn once it is stored";
    assert!(x.iter().any(|x| x == plays), "{x:?}");
}

#[test]
fn space_arms_a_sine_at_the_highest_level_and_enter_runs_it() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    let p = pane(&mut t);
    let r = t.key("Space");
    let Some(Request::StimArm { settings, meas, .. }) =
        r.iter().find(|x| matches!(x, Request::StimArm { .. }))
    else {
        panic!("{r:?} {:?} {}", t.st.overlay, t.last_toast());
    };
    assert_eq!(*meas, Some(MEAS), "the measurement's own generator");
    assert_eq!(settings.level, Dbfs(-12.0));
    assert_eq!(
        settings.signal,
        Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false
        }
    );
    assert_eq!(settings.outputs, vec![0]);
    // The bar shows the run's levels, not one to edit.
    let bar = t.st.stim_bar();
    assert_eq!(bar.level.text, "−40.0, −20.0, −12.0 dBFS");
    assert!(!bar.level.editable);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r = t.key("Enter");
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::LevelStepsRun { meas: MEAS })),
        "{r:?}"
    );
    let playing = LevelStepsStatus::Playing { step: 2, steps: 3 };
    t.conn(ConnEvent::Stimulus(StimEvent::LevelStepsStarted(Box::new(
        run(playing.clone()),
    ))));
    t.remirror(|s| {
        s.level_steps = Some(run(playing));
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_run(MEAS, Dbfs(-12.0), &[0]);
        s.generator.set_armed(true);
        s.generator.set_firing(true);
    });
    let heading = t.st.pane_heading(p, std::time::Instant::now());
    assert!(heading.ends_with("step 2 of 3"), "{heading}");
    assert_eq!(
        t.st.stim_bar().hint.as_deref(),
        Some("Esc stops (keeps the finished steps)")
    );
    t.remirror(|s| {
        s.level_steps = Some(run(LevelStepsStatus::Done { trace: TraceId(20) }));
        s.traces.push(run_meta(20, 1));
    });
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(20)));
    assert!(t.st.rig.steps_run.run.is_none());
    let said = t.last_toast();
    assert!(
        said.contains(" of Rack L steps stored: Space runs it again"),
        "{said}"
    );
}

/// A level-steps pane draws one run: C offers no other measurement there and says why, and
/// on a sweep's pane it lists no level steps.
#[test]
fn c_offers_nothing_to_draw_beside_level_steps() {
    let mut t = T::new();
    let mut s = with_runs(&[]);
    let mut other = measurement();
    other.id = MeasId(14);
    other.config.name = "Rack R steps".into();
    s.measurements.push(other);
    let mut sweep = ac2_proto::samples::sweep_measurement();
    sweep.id = MeasId(15);
    s.measurements.push(sweep);
    t.conn(mirror(s));
    let p = pane(&mut t);
    t.key("C");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.last_toast(), ac2_scene::meas_list::ONE_STEPS_RUN);
    t.st.layout.view_mut(p).expect("pane").meas = Some(MeasId(15));
    t.key("C");
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no list: {:?}", t.st.overlay);
    };
    assert!(
        c.choices.iter().all(|c| !c.label.contains("steps")),
        "{:?}",
        c.choices
    );
    t.key("Escape");
    // Nothing picked yet: level steps may lead, and then stand alone.
    t.st.layout.view_mut(p).expect("pane").meas = None;
    t.key("C");
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no list: {:?}", t.st.overlay);
    };
    let at = c.choices.iter().position(|c| c.label.contains("Rack R"));
    t.st.apply(Msg::Choose(at), &t.keys.clone());
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("the list closed: {:?}", t.st.overlay);
    };
    assert_eq!(c.choices.len(), 1, "{:?}", c.choices);
    assert!(c.choices[0].label.contains("Rack R steps"));
}

#[test]
fn a_run_stopped_part_way_keeps_its_steps_selected() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[])));
    pane(&mut t);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    let playing = LevelStepsStatus::Playing { step: 1, steps: 3 };
    t.conn(ConnEvent::Stimulus(StimEvent::LevelStepsStarted(Box::new(
        run(playing),
    ))));
    t.remirror(|s| {
        s.level_steps = Some(run(LevelStepsStatus::Failed {
            reason: ac2_proto::model::LevelStepsFailure::Stopped,
            msg: "stopped".into(),
            trace: Some(TraceId(21)),
        }));
        s.traces.push(run_meta(21, 1));
    });
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(21)));
    assert!(
        t.last_toast().contains("(incomplete)"),
        "{}",
        t.last_toast()
    );
}

#[test]
fn a_sweep_of_several_levels_shows_its_list_on_the_bar() {
    let mut t = T::new();
    let mut s = super::sweep::sweep_state();
    for m in &mut s.measurements {
        if let MeasKind::Sweep { config } = &mut m.config.kind {
            config.levels = vec![Dbfs(-50.0), Dbfs(-40.0)];
        }
    }
    t.conn(mirror(s));
    t.go(PaneKind::Distortion);
    assert!(t.st.sweep_view());
    let bar = t.st.stim_bar();
    assert_eq!(bar.level.text, "−50.0, −40.0 dBFS");
    assert_eq!(bar.level.tip, ac2_scene::stim_bar::LEVELS_TIP);
    assert!(!bar.level.editable);
}

/// With nothing armed the bar shows the levels, tone and output the run plays.
#[test]
fn an_idle_steps_pane_shows_its_measurements_settings_on_the_bar() {
    let mut t = T::new();
    t.conn(mirror(with_runs(&[(14, 1)])));
    pane(&mut t);
    let b = t.st.stim_bar();
    let source = b.source.map(|f| f.text);
    assert_eq!(source, Some(measurement().config.name));
    assert_eq!(b.signal.text, "Sine");
    assert_eq!(b.level.text, "−40.0, −20.0, −12.0 dBFS");
    assert_eq!(b.outputs.text, "out 1");
    assert!(!b.level.editable && !b.outputs.editable && !b.signal.editable);
}
