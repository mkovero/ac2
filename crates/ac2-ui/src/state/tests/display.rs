//! Reducer tests of the display edits: offset steps, the level axis, hiding and deleting
//! the selected measurement or stored trace, and which pane a selection brings up.

use super::*;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;

/// A stored spectrum filed under Sub (2), the spectrum pane's measurement: a pane draws
/// its own group's traces only.
fn spec_meta(id: u32) -> TraceMeta {
    let mut t = TraceMeta {
        kind: TraceKind::Spectrum {
            scale: LevelScale::Dbfs,
            level: ac2_proto::model::SpecLevel::Tone,
        },
        ..stored(id, None, 2)
    };
    t.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(2) };
    t
}

fn with_offset(mut t: TraceMeta, db: f64) -> TraceMeta {
    t.edit.offset = Db(db);
    t
}

pub(super) fn data(meta: &TraceMeta, mag: Vec<f32>) -> ConnEvent {
    let grid = GridDef::Log {
        ppo: 1,
        k_min: -5,
        k_max: -5 + mag.len() as i32 - 1,
    };
    ConnEvent::Trace(
        Arc::new(TraceData {
            sweep_readings: None,
            ir_peak: None,
            phase_turns: None,
            peaks: Vec::new(),
            dynamics: None,
            level_steps: None,
            meta: meta.clone(),
            mag_db: mag,
            phase_deg: None,
            coherence: None,
            group_delay_s: None,
            sweep: None,
            ir: None,
        }),
        Arc::new(grid),
    )
}

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

const SIZE: Viewport = Viewport::new(900.0, 500.0);

/// The offset keys act on the selected stored trace when the focused pane draws it.
#[test]
fn offset_steps_change_the_selected_trace() {
    let mut t = T::new();
    let mut locked = captured(12, None, 2);
    locked.edit.locked = true;
    t.conn(with_traces(vec![
        captured(13, Some(2), 2),
        locked,
        spec_meta(16),
    ]));
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    let (id, edit, what) = trace_update(&t.key("Alt+Shift+Up"));
    assert_eq!((id, edit.offset), (TraceId(13), Db(3.0)));
    assert_eq!(what, "slot 2 (t13): offset +3.0 dB");
    // Steps start from what the daemon holds.
    t.conn(with_traces(vec![with_offset(
        captured(13, Some(2), 2),
        3.0,
    )]));
    let (_, edit, what) = trace_update(&t.key("Alt+Down"));
    assert_eq!(edit.offset, Db(2.0));
    assert_eq!(what, "slot 2 (t13): offset +2.0 dB");
    let (_, edit, _) = trace_update(&t.key("Alt+Shift+Down"));
    assert_eq!(edit.offset, Db(0.0));
    let (_, edit, _) = trace_update(&t.key("Alt+Up"));
    assert_eq!(edit.offset, Db(4.0));
    // Alt+Home: no offset.
    let (_, edit, what) = trace_update(&t.key("Alt+Home"));
    assert_eq!(edit.offset, Db(0.0));
    assert_eq!(what, "slot 2 (t13): no offset");
    assert_eq!(
        t.st.meas(MeasId(1)).map(|m| m.polarity),
        Some(Polarity::Normal),
        "live untouched"
    );

    // Tenths stay tenths however many steps.
    t.conn(with_traces(vec![
        with_offset(captured(13, Some(2), 2), 0.3),
        spec_meta(16),
        {
            let mut l = captured(12, None, 2);
            l.edit.locked = true;
            l
        },
    ]));
    let (_, edit, _) = trace_update(&t.key("Alt+Down"));
    assert_eq!(edit.offset, Db(-0.7));

    // A spectrum capture selected with the transfer pane focused: the pane does not draw
    // it, so its keys stay with its own measurement.
    t.st.apply(Msg::SelectTrace(TraceId(16)), &t.keys);
    t.st.apply(Msg::FocusPane(t.pane(PaneKind::Transfer)), &t.keys);
    let r = t.key("Alt+Up");
    assert!(
        matches!(
            calls(&r).first(),
            Some((
                Command::MeasOffset {
                    meas: MeasId(1),
                    ..
                },
                _
            ))
        ),
        "{r:?}"
    );
    // The spectrum pane draws it: there the keys are the trace's, J too.
    t.key("Alt+2");
    assert_eq!(
        t.st.rig.selected_trace,
        Some(TraceId(16)),
        "drawn there: kept"
    );
    let (id, edit, _) = trace_update(&t.key("Alt+Up"));
    assert_eq!((id, edit.offset), (TraceId(16), Db(1.0)));
    t.type_key("J", "j");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceOffset(TraceId(16))
    ));
    t.key("Esc");
    // A locked trace says so and sends nothing.
    t.key("Alt+1");
    t.st.apply(Msg::SelectTrace(TraceId(12)), &t.keys);
    assert!(t.key("Alt+Up").is_empty());
    assert!(
        t.last_toast().contains("t12 is locked"),
        "{}",
        t.last_toast()
    );
    // A pane with no curves has nothing to offset: no other pane's curve moves.
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    t.key("Alt+4");
    assert_eq!(t.focus_kind(), PaneKind::Spl);
    assert!(t.key("Alt+Up").is_empty());
    assert!(
        t.last_toast().contains("no live curve to offset"),
        "{}",
        t.last_toast()
    );
}

/// The offset keys with no trace selected: the pane's measurement's offset, which the
/// daemon keeps with it (`meas.offset`).
#[test]
fn offset_steps_change_the_pane_measurement_without_a_trace() {
    let mut t = T::new();
    let offset = |r: &[Request]| match calls(r).first() {
        Some((Command::MeasOffset { meas, offset }, what)) => (*meas, offset.0, what.to_string()),
        other => panic!("{other:?}"),
    };
    // The transfer pane: its measurement.
    let r = t.key_answered("Alt+Up");
    assert_eq!(
        offset(&r),
        (MeasId(1), 1.0, "Main L: offset +1.0 dB (display)".into())
    );
    assert_eq!(t.st.meas_offset(MeasId(1)), 1.0);
    t.key_answered("Alt+Shift+Up");
    assert_eq!(t.st.meas_offset(MeasId(1)), 4.0);
    // The spectrum pane: the spectrum.
    t.key("Alt+2");
    let r = t.key_answered("Alt+Shift+Down");
    assert_eq!(
        offset(&r),
        (MeasId(2), -3.0, "Sub: offset −3.0 dB (display)".into())
    );
    assert_eq!(t.st.meas_offset(MeasId(1)), 4.0);
    t.key_answered("Alt+Home");
    assert_eq!(t.st.meas_offset(MeasId(2)), 0.0);
    assert_eq!(t.last_toast(), "Sub: no offset (display)");
    // J types it there too.
    t.type_key("J", "j");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::Offset(MeasId(2))
    ));
    t.text("-2.5");
    let r = t.key_answered("Enter");
    assert_eq!(
        offset(&r),
        (MeasId(2), -2.5, "Sub: offset −2.5 dB (display)".into())
    );
    assert_eq!(t.st.meas_offset(MeasId(2)), -2.5);
}

/// The offset is written next to the curve, so a spread trace is never read as a level
/// difference: the transfer legend's tag, the spectrum legend's.
#[test]
fn offsets_are_named_where_the_curves_are_drawn() {
    let mut t = T::new();
    let tf = with_offset(captured(13, Some(2), 2), 3.0);
    let sp = with_offset(spec_meta(16), -6.0);
    t.conn(with_traces(vec![tf.clone(), sp.clone()]));
    t.conn(data(&tf, vec![-10.0; 8]));
    t.conn(data(&sp, vec![-90.0; 8]));
    let theme = Theme::dark();
    let s = crate::scenes::transfer(&t.st, t.pane(PaneKind::Transfer), &theme, SIZE, now());
    let e = s
        .legend
        .iter()
        .find(|e| e.name == "t13")
        .expect("legend entry");
    assert!(e.tags.contains(&"+3.0 dB".to_owned()), "{e:?}");
    let d = s.traces.iter().find(|d| d.name == "t13").expect("trace");
    assert!(d.magnitude_db.iter().all(|m| *m == -7.0), "the curve moves");
    let s = crate::scenes::spectrum(&t.st, t.pane(PaneKind::Spectrum), &theme, SIZE, now());
    let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["t16 · offset −6.0 dB"]);
}

/// The selected stored trace is marked in the legend of the pane that draws it (the title
/// names it too); V moving the selection moves the mark.
#[test]
fn the_selected_trace_is_marked_in_its_legend() {
    let mut t = T::new();
    let a = captured(13, Some(1), 2);
    let b = captured(14, Some(2), 2);
    let sp = spec_meta(16);
    t.conn(with_traces(vec![a.clone(), b.clone(), sp.clone()]));
    t.conn(data(&a, vec![-10.0; 8]));
    t.conn(data(&b, vec![-12.0; 8]));
    t.conn(data(&sp, vec![-90.0; 8]));
    let theme = Theme::dark();
    let marked = |t: &T| {
        let tf = crate::scenes::transfer(&t.st, t.pane(PaneKind::Transfer), &theme, SIZE, now());
        let spec = crate::scenes::spectrum(&t.st, t.pane(PaneKind::Spectrum), &theme, SIZE, now());
        tf.legend
            .iter()
            .chain(&spec.legend)
            .filter(|e| e.selected)
            .map(|e| e.name.clone())
            .collect::<Vec<_>>()
    };
    assert!(marked(&t).is_empty());
    t.key("V");
    assert_eq!(marked(&t), ["t13"]);
    t.key("V");
    assert_eq!(marked(&t), ["t14"]);
    t.key("V");
    assert_eq!(marked(&t), ["t16"]);
}

fn spec_frame(t: &mut T, meas: u32, level: Vec<f32>) {
    spec_frame_at(t, meas, level, 1234, Instant::now());
}

/// [`spec_frame`] with its `seq`, received and drained at `at`.
fn spec_frame_at(t: &mut T, meas: u32, level: Vec<f32>, seq: u64, at: Instant) {
    let wall = ac2_proto::samples::stamp(None).capture_wall_ns;
    spec_frame_captured(t, meas, level, seq, at, wall);
}

/// [`spec_frame_at`] captured at `wall`.
fn spec_frame_captured(
    t: &mut T,
    meas: u32,
    level: Vec<f32>,
    seq: u64,
    at: Instant,
    wall: ac2_proto::units::WallNs,
) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::Frame;
    use ac2_proto::FrameData;
    use ac2_proto::frame::{SpecFrame, SpecMeta};
    let grid = GridDef::Linear {
        fs: Hz(48_000.0),
        n: (level.len() as u32 - 1) * 2,
    };
    let data = FrameData::Spec(SpecFrame {
        meas: MeasId(meas),
        meta: SpecMeta {
            centres: Vec::new(),
            peaks: None,
            window: Window::Hann,
            scale: LevelScale::Dbfs,
            level: ac2_proto::model::SpecLevel::Tone,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            mic_range: None,
            smoothing: None,
            math: None,
            bands: None,
            harmonics: None,
            no_tone: None,
            noise: None,
        },
        level,
    });
    let stamp = ac2_proto::frame::FrameStamp {
        seq,
        capture_wall_ns: wall,
        ..ac2_proto::samples::stamp(Some(grid.clone()))
    };
    let f = TopicFrame {
        topic: data.topic(),
        frame: Arc::new(Frame { stamp, data }),
        received: at,
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    let mut latest = Latest::default();
    latest.frames.insert(f.topic.to_string().into(), f);
    let mut grids = std::collections::BTreeMap::new();
    grids.insert(grid.id(), Arc::new(grid));
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: at,
    })));
}

/// A live curve slower than the display eases into each new frame over one display frame
/// from where it is drawn, and jumps when the operator turns the ease off. One display frame after a frame is applied, the curve drawn is that frame.
#[test]
fn a_slow_live_curve_eases_into_each_frame_over_one_display_frame() {
    use ac2_scene::curve_ease::EASE_S;
    let mut t = T::new();
    let ms = |v: u64| std::time::Duration::from_millis(v);
    let ease = std::time::Duration::from_secs_f64(EASE_S);
    let t0 = Instant::now();
    spec_frame_at(&mut t, 3, vec![-60.0; 5], 1, t0);
    assert!(
        t.st.rig.folded.spec_glide.is_empty(),
        "a first frame is drawn as received"
    );
    let t1 = t0 + ms(100);
    spec_frame_at(&mut t, 3, vec![-40.0; 5], 2, t1);
    let to =
        t.st.rig
            .data
            .as_ref()
            .expect("data")
            .latest
            .frames
            .values()
            .next()
            .expect("frame")
            .clone();
    let g = t.st.rig.folded.spec_glide[&to.topic].clone();
    assert_eq!(g.to_seq, 2);
    assert_eq!(g.duration_s, EASE_S);
    assert!(t.st.spectrum_gliding(t1 + ease / 2));
    assert!(!t.st.spectrum_gliding(t1 + ease));
    let half = g.drawn(&to.frame, t1 + ease / 2).expect("easing");
    assert!(half.iter().all(|v| (v + 50.0).abs() < 1e-3), "{half:?}");
    assert_eq!(
        g.drawn(&to.frame, t1 + ease),
        None,
        "one display frame on: the frame itself"
    );
    // The next slow frame eases from where the curve is drawn: the frame before.
    let t2 = t1 + ms(50);
    spec_frame_at(&mut t, 3, vec![-60.0; 5], 3, t2);
    let g = t.st.rig.folded.spec_glide[&to.topic].clone();
    assert_eq!(&*g.from, &[-40.0; 5]);
    // The same levels again (a refresh) move nothing.
    spec_frame_at(&mut t, 3, vec![-60.0; 5], 4, t2 + ms(300));
    assert!(t.st.rig.folded.spec_glide.is_empty());
    // Off: every frame is drawn as received.
    t.st.prefs.spec_ease = false;
    spec_frame_at(&mut t, 3, vec![-30.0; 5], 5, t2 + ms(400));
    assert!(t.st.rig.folded.spec_glide.is_empty());
    assert!(!t.st.spectrum_gliding(t2 + ms(401)));
}

/// Frames at the display's rate are drawn the pass they are applied: no ease, no lag.
#[test]
fn a_live_curve_at_the_display_rate_shows_each_frame_at_once() {
    let mut t = T::new();
    let t0 = Instant::now();
    let frame = std::time::Duration::from_micros(16_667);
    for i in 0..10u32 {
        let at = t0 + frame * i;
        spec_frame_at(&mut t, 3, vec![-60.0 + i as f32; 5], 1 + u64::from(i), at);
        assert!(t.st.rig.folded.spec_glide.is_empty(), "frame {i} eases");
        assert!(!t.st.spectrum_gliding(at));
    }
    // Frames 21 ms apart (the hand-off's jitter) still come at the display's rate.
    let t1 = t0 + frame * 9 + std::time::Duration::from_millis(21);
    spec_frame_at(&mut t, 3, vec![-20.0; 5], 20, t1);
    assert!(t.st.rig.folded.spec_glide.is_empty());
}

/// The state with measurement `id` running or stopped.
fn with_running(id: u32, running: bool) -> ConnEvent {
    let mut s = daemon_state();
    for m in &mut s.measurements {
        if m.id == MeasId(id) {
            m.running = running;
        }
    }
    mirror(s)
}

fn meas_deleted(r: &[Request]) -> Option<(MeasId, String)> {
    match r {
        [
            Request::Call {
                cmd: Command::MeasDelete { meas, .. },
                what,
            },
        ] => Some((*meas, what.clone())),
        _ => None,
    }
}

mod axis;

mod view_fit;

mod follow;
mod lake;

mod delete;

/// B steps the spectrum pane's measurement's style line → fill → bars → line.
#[test]
fn b_cycles_spectrum_line_fill_bars() {
    use ac2_proto::model::SpectrumStyle;
    let mut t = T::new();
    t.go(PaneKind::Spectrum);
    t.remirror(|s| {
        if let Some(d) = s.measurements[0].config.kind.display_mut() {
            d.style = SpectrumStyle::Line;
        }
    });
    let mut seen = Vec::new();
    for _ in 0..3 {
        t.key_answered("B");
        let m = t.st.meas(MeasId(2)).expect("Sub");
        seen.push(t.st.display_of(m).style);
    }
    assert_eq!(
        seen,
        [
            SpectrumStyle::Fill,
            SpectrumStyle::Bars,
            SpectrumStyle::Line
        ]
    );
    assert_eq!(t.last_toast(), "Sub: line");
}

mod select;

mod banners;

mod advice;

mod scroll;

/// The colour families take OKLCH searches to make: a picture reuses the theme's, made once,
/// and a theme change makes the new theme's.
#[test]
fn colour_families_are_made_once_per_theme() {
    let t = T::new();
    let dark = Theme::dark();
    let kept = t.st.families(&dark);
    let first = t.st.curve_colours(&dark);
    assert!(Arc::ptr_eq(&kept, &t.st.families(&dark)));
    assert_eq!(t.st.curve_colours(&dark), first);
    let light = t.st.families(&Theme::light());
    assert!(!Arc::ptr_eq(&kept, &light));
    assert!(light.is_for(&Theme::light()));
}
