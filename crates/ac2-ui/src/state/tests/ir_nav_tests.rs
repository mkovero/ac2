//! Reducer tests of the impulse-response pictures' navigation: the IR pane and the sweep
//! pane's IR view take the frequency panes' keys and mouse gestures on their time and value
//! axes, each keeping its own.

use super::*;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::view::{IrAxes, IrPane};

const SIZE: Viewport = Viewport::new(900.0, 500.0);

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

/// 21 points 0.1 ms apart from −0.5 ms: the arrival (0.5) at 0, a reflection (−0.25) at
/// 1.5 ms, a little energy (0.05) at 0.4 ms.
pub(super) fn ir_event(meas: u32) -> ConnEvent {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{IrFrame, IrMeta};
    use ac2_proto::{Frame, FrameData};
    let mut linear = vec![0.0f32; 21];
    linear[5] = 0.5;
    linear[9] = 0.05;
    linear[20] = -0.25;
    let frame = Frame {
        stamp: ac2_proto::samples::stamp(None),
        data: FrameData::Ir(IrFrame {
            meas: MeasId(meas),
            meta: IrMeta {
                peak: ac2_traces::readings::ir_peak(&linear, None),
                sample_rate_hz: Hz(48_000.0),
                t0: Seconds(-0.0005),
                dt: Seconds(0.0001),
                inserted_delay: Seconds(0.0125),
                stale: None,
            },
            linear,
            etc: None,
        }),
    };
    let f = TopicFrame {
        topic: frame.data.topic(),
        frame: Arc::new(frame),
        received: Instant::now(),
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    let mut latest = Latest::default();
    latest.frames.insert(f.topic.to_string().into(), f);
    ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids: std::collections::BTreeMap::new(),
        drained: Instant::now(),
    }))
}

fn close(a: Range, lo: f64, hi: f64) -> bool {
    (a.lo - lo).abs() < 1e-9 && (a.hi - hi).abs() < 1e-9
}

/// The grid's pane that shows picture `p`: the transfer pane in its IR view, the sweep pane.
fn pane_of(t: &T, p: IrPane) -> PaneId {
    match p {
        IrPane::Live => t.ir_pane(),
        IrPane::Sweep => t.pane(PaneKind::Distortion),
    }
}

/// The axes of the pane showing picture `p` (a pane's are its own).
fn axes(t: &T, p: IrPane) -> IrAxes {
    t.st.pane_modes(pane_of(t, p)).ir
}

/// The mouse on the picture of the pane showing `p`.
fn nav(t: &mut T, p: IrPane, m: IrNavMsg) {
    let pane = pane_of(t, p);
    t.st.apply(Msg::IrNav(pane, m), &t.keys);
}

/// The IR pane: I / O and ←/→ move time, the wheel zooms about the pointer, a drag pans,
/// limits hold; Ctrl+I/O, Ctrl+↑/↓ and Ctrl / Shift+wheel move the amplitude or dB axis;
/// Home, Shift+Home and Ctrl+Home reset, fit and default. The frequency axis stays.
#[test]
fn the_ir_pane_zooms_and_pans_time_and_value() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let live = |t: &T| axes(t, IrPane::Live);
    let freq = t.st.nav.target;
    // I: 1.5× about the middle of the whole IR (−0.5 … 1.5 ms).
    t.key("I");
    let r = live(&t).time_ms.expect("zoomed");
    assert!(close(r, 0.5 - 2.0 / 3.0, 0.5 + 2.0 / 3.0), "{r:?}");
    t.key("Home");
    assert_eq!(live(&t).time_ms, None);
    // Ctrl+→: a tenth of the span, on a round step.
    t.key("Ctrl+Right");
    assert!(close(live(&t).time_ms.expect("panned"), -0.3, 1.7));
    t.key("Home");
    // The wheel about t = 0, a quarter of the way along: it stays there.
    nav(
        &mut t,
        IrPane::Live,
        IrNavMsg::Zoom {
            about_ms: 0.0,
            factor: 2.0,
        },
    );
    assert!(close(live(&t).time_ms.expect("wheel"), -0.25, 0.75));
    // A drag far right stops one IR length past its end.
    nav(&mut t, IrPane::Live, IrNavMsg::Pan { ms: 1e6 });
    assert!(close(live(&t).time_ms.expect("drag"), 2.5, 3.5));
    // Never narrower than four samples.
    nav(
        &mut t,
        IrPane::Live,
        IrNavMsg::Zoom {
            about_ms: 3.0,
            factor: 1e9,
        },
    );
    assert!((live(&t).time_ms.expect("narrow").span() - 0.4).abs() < 1e-9);
    assert_eq!(t.st.nav.target, freq, "frequency untouched");

    // Linear: Ctrl+I from the automatic ±110 % of the peak, Ctrl+↑ by a round step.
    t.key("Ctrl+I");
    let a = live(&t).amplitude.expect("amplitude");
    assert!(close(a, -0.55 / 1.5, 0.55 / 1.5), "{a:?}");
    t.key("Ctrl+Up");
    assert!(close(
        live(&t).amplitude.expect("up"),
        -0.55 / 1.5 + 0.1,
        0.55 / 1.5 + 0.1
    ));
    // Shift+Home: the whole IR, the amplitude automatic again.
    t.key("Shift+Home");
    assert_eq!((live(&t).time_ms, live(&t).amplitude), (None, None));

    // Log: the dB axis, framed on entry as Shift+Home does. Ctrl+wheel about −30 dB,
    // Shift+wheel pans.
    t.key("G");
    assert_eq!(
        t.st.layout.focused().modes.transfer,
        TransferView::Ir(IrMode::Log)
    );
    let entered = live(&t).level_db;
    assert_ne!(entered, IrAxes::DEFAULT_LEVEL_DB);
    nav(
        &mut t,
        IrPane::Live,
        IrNavMsg::ValueZoom {
            about: Some(-30.0),
            factor: 2.0,
        },
    );
    let d = live(&t).level_db;
    assert!((d.span() - entered.span() / 2.0).abs() < 1e-9, "{d:?}");
    nav(&mut t, IrPane::Live, IrNavMsg::ValuePan { by: -10.0 });
    assert!((live(&t).level_db.lo - (d.lo - 10.0)).abs() < 1e-9);
    // Shift+Home frames the decay (−20 dB, −6 dB and the peak) and says so.
    t.key("Shift+Home");
    let fit = live(&t).level_db;
    assert!(
        fit.lo <= -20.0 && fit.hi >= 0.0 && fit.span() < 40.0,
        "{fit:?}"
    );
    assert!(
        t.last_toast().starts_with("Impulse response: level"),
        "{}",
        t.last_toast()
    );
    // Ctrl+Home: the defaults.
    t.key("I");
    t.key("Ctrl+Home");
    assert_eq!(live(&t), IrAxes::default());
    // Every other pane's IR axes never moved: they are each pane's.
    let ir = t.ir_pane();
    for p in t.st.layout.panes().into_iter().filter(|p| *p != ir) {
        assert_eq!(t.st.pane_modes(p).ir, IrAxes::default(), "{p:?}");
    }
}

/// C puts the cursor in the middle of the shown time, Shift+←/→ step it by samples, a
/// click places it; the readout is the scene's.
#[test]
fn the_ir_cursor_reads_time_and_value() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let cursor = |t: &T| axes(t, IrPane::Live).cursor_ms;
    let reading = |t: &T| {
        crate::scenes::ir(&t.st, t.ir_pane(), &t.keys, &Theme::dark(), SIZE, now())
            .cursor
            .map(|c| c.text())
    };
    t.st.apply(Msg::Command(CommandId::ToggleCursor), &t.keys);
    assert_eq!(cursor(&t), Some(0.5));
    assert_eq!(reading(&t).as_deref(), Some("0.5 ms · 0 FS"));
    t.st.apply(Msg::Command(CommandId::CursorLeft), &t.keys);
    assert!((cursor(&t).expect("on") - 0.4).abs() < 1e-9);
    assert_eq!(reading(&t).as_deref(), Some("0.4 ms · +0.0500 FS"));
    // A click: on the nearest sample.
    nav(&mut t, IrPane::Live, IrNavMsg::Cursor { t_ms: 1.47 });
    assert_eq!(reading(&t).as_deref(), Some("1.5 ms · −0.250 FS"));
    t.key("G");
    assert_eq!(reading(&t).as_deref(), Some("1.5 ms · −6.0 dB"));
    // The frequency cursor is the transfer pane's own.
    assert_eq!(t.st.view.cursor_hz, None);
    t.st.apply(Msg::Command(CommandId::ToggleCursor), &t.keys);
    assert_eq!(cursor(&t), None);
    assert_eq!(reading(&t), None);
}

/// ←/→ step the IR's cursor between the arrivals the view marks, Alt+D marks it, and the
/// mark plate reads time, path and level from the mark; Shift+→ (a notch) does nothing.
#[test]
fn the_ir_cursor_steps_between_arrivals_and_reads_against_its_mark() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let cursor = |t: &T| axes(t, IrPane::Live).cursor_ms;
    t.key("ArrowRight");
    assert_eq!(cursor(&t), Some(0.0));
    t.key("ArrowRight");
    assert!((cursor(&t).expect("on") - 0.4).abs() < 1e-9);
    t.key("Alt+D");
    t.key("ArrowRight");
    assert!((cursor(&t).expect("on") - 1.5).abs() < 1e-9);
    t.key("Shift+ArrowRight");
    assert!((cursor(&t).expect("on") - 1.5).abs() < 1e-9);
    let s = crate::scenes::ir(&t.st, t.ir_pane(), &t.keys, &Theme::dark(), SIZE, now());
    let m = s.mark.expect("mark");
    // 1.1 ms later: 0.38 m at 20 °C; −0.25 against 0.05 FS: +14.0 dB.
    assert_eq!(
        m.lines,
        ["mark 0.4 ms", "Δ +1.1 ms · +0.38 m @ 20 °C · +14.0 dB"]
    );
    t.key("ArrowLeft");
    assert!((cursor(&t).expect("on") - 0.4).abs() < 1e-9);
    t.key("Alt+Shift+D");
    assert_eq!(axes(&t, IrPane::Live).cursor_mark_ms, None);
    // The frequency cursor is the transfer pane's own.
    assert_eq!(t.st.view.cursor_hz, None);
}

fn sweep_with_ir(t: &mut T) {
    let (d, g) = sweep_data(14);
    let mut d = (*d).clone();
    if let Some(s) = d.sweep.as_mut() {
        s.ir.linear[100] = 1.0;
    }
    ac2_traces::readings::read(&mut d, &g.centres());
    t.conn(with_sweeps(vec![sweep_meta(14)]));
    t.conn(ConnEvent::Trace(Arc::new(d), g));
}

/// The sweep pane's IR view (G) navigates its own time axis and cursor; the response view
/// keeps the frequency keys, the room view has no axes and leaves the IR's alone.
#[test]
fn the_sweep_ir_view_has_its_own_navigation() {
    let mut t = T::new();
    sweep_with_ir(&mut t);
    t.go(PaneKind::Distortion);
    assert_eq!(t.st.ir_target(), None, "response & distortion first");
    let freq = t.st.nav.target;
    t.key("G");
    assert_eq!(t.st.ir_target(), Some(IrPane::Sweep));
    // 200 samples 1 ms apart from −100 ms: −100 … 99 ms.
    t.key("I");
    let r = axes(&t, IrPane::Sweep).time_ms.expect("zoomed");
    assert!((r.span() - 199.0 / 1.5).abs() < 1e-9, "{r:?}");
    assert_eq!(t.st.nav.target, freq);
    assert_eq!(axes(&t, IrPane::Live), IrAxes::default());
    t.st.apply(Msg::Command(CommandId::ToggleCursor), &t.keys);
    let s = crate::scenes::sweep(
        &t.st,
        t.pane(PaneKind::Distortion),
        &Theme::dark(),
        SIZE,
        now(),
    );
    let crate::scenes::SweepPane::Ir(ir) = s else {
        panic!("the IR view");
    };
    assert_eq!(ir.cursor.expect("cursor").text(), "0 ms · +1.00 FS");
    // The room view (past the log and ETC displays): no IR keys; the IR view's axes stay
    // as they were.
    for _ in 0..3 {
        t.key("G");
    }
    assert_eq!(t.st.ir_target(), None);
    let before = axes(&t, IrPane::Sweep);
    t.key("I");
    t.key("Ctrl+Right");
    assert_eq!(axes(&t, IrPane::Sweep), before);
}

/// The distortion view's cursor reads every order at the cursor in dB and in percent;
/// Ctrl+wheel on the percent axis zooms about the level the pointer's percent stands for.
#[test]
fn the_distortion_cursor_reads_in_db_and_percent() {
    let mut t = T::new();
    sweep_with_ir(&mut t);
    t.go(PaneKind::Distortion);
    t.st.apply(Msg::CursorAt(Some(1000.0)), &t.keys);
    let rows = |t: &T| {
        let s = crate::scenes::sweep(
            &t.st,
            t.pane(PaneKind::Distortion),
            &Theme::dark(),
            SIZE,
            now(),
        );
        let crate::scenes::SweepPane::Distortion(d) = s else {
            panic!("the distortion view");
        };
        let cur = d.cursor.expect("cursor");
        (cur.freq, cur.rows)
    };
    let (f, r) = rows(&t);
    assert_eq!(f, "1.00 kHz");
    assert!(
        r.contains(&("H2".to_owned(), "−40.0 dB".to_owned())),
        "{r:?}"
    );
    t.st.apply(Msg::Command(CommandId::DistortionUnit), &t.keys);
    let (_, r) = rows(&t);
    assert!(r.contains(&("H2".to_owned(), "1.00 %".to_owned())), "{r:?}");
    // 1 % under the pointer is −40 dB: zooming there keeps −40 dB where it was.
    let about = ac2_scene::distortion::db_of_percent(1.0);
    assert!((about + 40.0).abs() < 1e-9);
    let before = t.level(PaneKind::Distortion);
    t.st.apply(
        Msg::LevelZoom {
            pane: t.st.layout.lead(PaneKind::Distortion).expect("sweep pane"),
            about_db: Some(about),
            factor: 2.0,
        },
        &t.keys,
    );
    let r = t.level(PaneKind::Distortion);
    let frac = |r: Range| (-40.0 - r.lo) / r.span();
    assert!((frac(r) - frac(before)).abs() < 1e-9 && (r.span() - before.span() / 2.0).abs() < 1e-9);
}

/// A transfer trace of Main L's group, stored with (or without) the IR it was captured with.
fn stored_tf(id: u32, name: &str, ir: Option<TransferIr>) -> (TraceMeta, Arc<TraceData>) {
    let mut m = stored(id, Some(1), 0);
    m.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(1) };
    m.edit.slot = (ir.is_some()).then_some(1);
    m.edit.name = name.into();
    m.delay = Seconds(0.0125);
    let n = 480;
    let mut d = TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        dynamics: None,
        level_steps: None,
        meta: m.clone(),
        mag_db: vec![0.0; n],
        phase_deg: Some(vec![0.0; n]),
        coherence: None,
        group_delay_s: None,
        sweep: None,
        ir,
    };
    ac2_traces::readings::read(&mut d, &[]);
    (m, Arc::new(d))
}

/// A stopped transfer measurement's IR views keep its last IR, as its response view keeps
/// its last curve: drawn, tagged `stopped`, the title saying it, the IR keys acting on it;
/// a selected capture's stored IR leads instead. Started again, the tag is gone.
#[test]
fn a_stopped_measurement_keeps_its_last_ir() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let mut linear = vec![0.0f32; 64];
    linear[40] = 0.75;
    let ir = TransferIr {
        sample_rate_hz: Hz(48_000.0),
        ir: TraceIr {
            t0: Seconds(-32.0 / 48_000.0),
            dt: Seconds(1.0 / 48_000.0),
            linear,
            etc_db: vec![-60.0; 64],
        },
    };
    let (with, wd) = stored_tf(5, "Main L pre EQ", Some(ir));
    let mut s = daemon_state();
    s.traces = vec![with];
    t.conn(mirror(s.clone()));
    let grid = Arc::new(GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 239,
    });
    t.conn(ConnEvent::Trace(wd, grid));
    let theme = Theme::dark();
    let pane = t.ir_pane();
    let scene = |t: &T| crate::scenes::ir(&t.st, pane, &t.keys, &theme, SIZE, now());
    let caption = |t: &T| t.st.pane_caption(pane).unwrap_or_default();
    assert_eq!(scene(&t).note, None, "running: the live IR");
    assert!(t.st.ir_frame_of(IrPane::Live).is_some());

    let main_l = s.measurements.iter().position(|m| m.id == MeasId(1));
    s.measurements[main_l.expect("Main L")].running = false;
    t.conn(mirror(s.clone()));
    // Every IR display of the view draws the last frame, tagged.
    for _ in 0..3 {
        assert!(t.st.layout.focused().shows_ir());
        let sc = scene(&t);
        // The frame carries no ETC: that display says so, of the stopped IR as of a live one.
        let etc = t.st.view_for(pane).ir.mode == ac2_scene::view::IrMode::Etc;
        assert_eq!(sc.note.is_some(), etc, "{:?}", sc.note);
        assert_eq!(sc.tag.as_deref(), Some("stopped"));
        let live = crate::scenes::meas_color(&t.st, &theme, MeasId(1));
        let lines = sc.scene.layers[1].polylines.iter();
        let live_lines = lines.filter(|p| p.stroke.color == live).count();
        assert_eq!(live_lines, usize::from(!etc));
        assert!(sc.banners.is_empty(), "{:?}", sc.banners);
        assert!(caption(&t).contains("Main L stopped"), "{}", caption(&t));
        assert!(t.st.ir_frame_of(IrPane::Live).is_some());
        t.key("G");
    }
    // Back on the linear display; the capture selected: its IR, stopped or not.
    for _ in 0..3 {
        t.key("Shift+G");
    }
    t.st.select_trace(TraceId(5));
    let sc = scene(&t);
    assert_eq!(sc.note, None);
    assert_eq!(sc.tag.as_deref(), Some("Main L pre EQ"));
    assert!(t.st.ir_frame_of(IrPane::Live).is_some());

    t.st.set_selected_trace(None);
    s.measurements[main_l.expect("Main L")].running = true;
    t.conn(mirror(s));
    let sc = scene(&t);
    assert_eq!(
        (sc.note, sc.tag),
        (None, None),
        "started: the live IR again"
    );
    assert!(!caption(&t).contains("stopped"), "{}", caption(&t));
}

/// The transfer IR view draws the IR of every shown stored transfer trace over the live
/// one, each in its colour, with a legend of them all; a trace captured without an IR is
/// listed `no IR`. The selected trace with an IR leads: tagged with its name, time zero at
/// its delay, no live banners; Home and the cursor act on it. A trace without an IR, or
/// none selected, leaves the live IR leading.
#[test]
fn the_transfer_ir_view_shows_the_selected_stored_ir() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let mut linear = vec![0.0f32; 64];
    linear[40] = 0.75;
    let ir = TransferIr {
        sample_rate_hz: Hz(48_000.0),
        ir: TraceIr {
            t0: Seconds(-32.0 / 48_000.0),
            dt: Seconds(1.0 / 48_000.0),
            linear,
            etc_db: vec![-60.0; 64],
        },
    };
    let (with, wd) = stored_tf(5, "Main L pre EQ", Some(ir));
    let (bare, bd) = stored_tf(6, "Main L old", None);
    t.conn(with_traces(vec![with, bare]));
    let grid = Arc::new(GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 239,
    });
    t.conn(ConnEvent::Trace(wd, grid.clone()));
    t.conn(ConnEvent::Trace(bd, grid));
    let theme = Theme::dark();
    let scene = |t: &T| crate::scenes::ir(&t.st, t.ir_pane(), &t.keys, &theme, SIZE, now());
    let trace_colour = t.st.curve_colours(&theme).trace(TraceId(5));
    let live_colour = crate::scenes::meas_color(&t.st, &theme, MeasId(1));
    // A curve: the polyline in its colour.
    let line = |s: &ac2_scene::ir::IrScene, c| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.polylines)
            .find(|p| p.stroke.color == c)
            .cloned()
    };
    let live = scene(&t);
    assert_eq!(line(&live, live_colour).expect("live").points.len(), 21);
    assert_eq!(line(&live, trace_colour).expect("stored").points.len(), 64);
    assert_eq!(live.tag, None);
    let rows: Vec<&str> = live.legend.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows[0].starts_with("Main L") && !rows[0].contains("pre EQ"),
        "{rows:?}"
    );
    assert_eq!(rows[1..], ["Main L pre EQ", "Main L old · no IR"]);
    assert!(live.legend[2].stale && live.legend_box.is_some());

    t.st.select_trace(TraceId(5));
    let s = scene(&t);
    assert_eq!(s.tag.as_deref(), Some("Main L pre EQ"));
    assert!(
        s.origin
            .starts_with("Input 1 → Input 2 · t = 0 at inserted delay 12.5"),
        "{}",
        s.origin
    );
    assert!(s.banners.is_empty());
    assert_eq!(line(&s, trace_colour).expect("stored").points.len(), 64);
    assert!(s.legend[1].selected);
    let labels: Vec<String> = s
        .scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|x| x.text.clone()))
        .collect();
    assert!(
        labels.iter().any(|l| l.ends_with(" · Main L pre EQ")),
        "{labels:?}"
    );
    // Navigation and the cursor act on the stored IR: its extent.
    let e = t.st.ir_extent(IrPane::Live).expect("extent");
    assert!((e.t0_ms + 32.0 / 48.0).abs() < 1e-9 && e.n == 64, "{e:?}");
    t.st.apply(Msg::Command(CommandId::ToggleCursor), &t.keys);
    // The cursor comes on at the stored IR's sample nearest its middle (the live one's is
    // 0.5 ms).
    let mid_ms = (-32.0 + 31.0) / 2.0 / 48.0;
    assert!((axes(&t, IrPane::Live).cursor_ms.expect("on") - mid_ms).abs() <= 0.5 / 48.0 + 1e-9);
    assert!(scene(&t).cursor.is_some());

    // A trace without an IR, or none selected: the live IR leads.
    t.st.select_trace(TraceId(6));
    assert_eq!(scene(&t).tag, None);
    assert!(scene(&t).legend[2].selected);
    t.st.set_selected_trace(None);
    assert_eq!(scene(&t).tag, None);
    assert_eq!(
        line(&scene(&t), live_colour).expect("live").points.len(),
        21
    );
}

/// Navigation moves the dB axis from the range drawn: with a louder stored IR over the
/// live one, the default range's top has risen to fit it, and a pan starts from there.
#[test]
fn ir_value_navigation_starts_from_the_drawn_range() {
    let mut t = T::new();
    t.conn(ir_event(1));
    t.key("Alt+3");
    let mut linear = vec![0.0f32; 64];
    linear[40] = 1.0;
    let ir = TransferIr {
        sample_rate_hz: Hz(48_000.0),
        ir: TraceIr {
            t0: Seconds(-32.0 / 48_000.0),
            dt: Seconds(1.0 / 48_000.0),
            linear,
            etc_db: vec![-60.0; 64],
        },
    };
    let (with, wd) = stored_tf(5, "Main L pre EQ", Some(ir));
    t.conn(with_traces(vec![with]));
    let grid = Arc::new(GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 239,
    });
    t.conn(ConnEvent::Trace(wd, grid));
    t.key("G");
    t.key("Ctrl+Home");
    assert_eq!(axes(&t, IrPane::Live).level_db, IrAxes::DEFAULT_LEVEL_DB);
    let theme = Theme::dark();
    let drawn = crate::scenes::ir(&t.st, t.ir_pane(), &t.keys, &theme, SIZE, now())
        .y_axis
        .mapping
        .range;
    // +6.02 dB over the live peak and 3 dB of headroom, on 3 dB steps.
    assert_eq!(drawn.hi, 12.0);
    nav(&mut t, IrPane::Live, IrNavMsg::ValuePan { by: -10.0 });
    let r = axes(&t, IrPane::Live).level_db;
    assert!(close(r, drawn.lo - 10.0, drawn.hi - 10.0), "{r:?}");
}
