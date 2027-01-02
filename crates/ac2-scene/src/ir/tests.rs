use super::*;
use crate::canvas::MARGINS;
use crate::stimulus::Drive;
use crate::view::IrView;
use crate::view::PlotChrome;
use crate::view::{IR_AMPLITUDE_LIMIT, LEVEL_LIMIT_HI, LEVEL_LIMIT_LO};
use ac2_proto::frame::IrMeta;
use ac2_proto::units::{Hz, MeasId, Seconds};

const SIZE: Viewport = Viewport::new(800.0, 300.0);

#[test]
fn a_dense_line_keeps_each_pixel_columns_extremes_in_order() {
    // Ten samples per pixel: column 0 dips to −3 then peaks at 5, column 1 is flat 1.
    let xs: Vec<f32> = (0..20).map(|i| i as f32 / 10.0).collect();
    let mut ys = vec![1.0f32; 20];
    ys[2] = -3.0;
    ys[7] = 5.0;
    let (x, y) = per_pixel(&xs, &ys);
    assert_eq!(y, vec![-3.0, 5.0, 1.0]);
    assert_eq!(x, vec![0.2, 0.7, 1.0]);
    // A gap stays a gap; sparse points stay as they are.
    let (x, y) = per_pixel(&[0.0, 1.5, 3.0, 4.0], &[1.0, f32::NAN, 2.0, 3.0]);
    assert_eq!(x, vec![0.0, 1.5, 3.0, 4.0]);
    assert!(y[1].is_nan() && y[3] == 3.0);
}

fn frame() -> IrFrame {
    // 48 kHz, 21 points from −0.5 ms; impulse 0.5 at t = 0, a −0.25 reflection at 2 ms.
    let mut linear = vec![0.0f32; 21];
    linear[5] = 0.5;
    linear[9] = 0.05;
    linear[20] = -0.25;
    IrFrame {
        meas: MeasId(1),
        meta: IrMeta {
            peak: ac2_traces::readings::ir_peak(&linear, None),
            sample_rate_hz: Hz(48_000.0),
            t0: Seconds(-0.0005),
            dt: Seconds(0.0001),
            inserted_delay: Seconds(0.012_34),
            stale: None,
        },
        linear,
        etc: None,
    }
}

fn view(mode: IrMode) -> ViewState {
    ViewState {
        ir: IrView {
            mode,
            ..IrView::default()
        },
        ..ViewState::default()
    }
}

#[test]
fn time_axis_origin_is_the_inserted_delay() {
    let f = frame();
    let t = times_ms(&f);
    assert!((t[5]).abs() < 1e-12);
    assert!((t[20] - 1.5).abs() < 1e-9);
    let s = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Linear),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(
        s.origin,
        "t = 0 at inserted delay 12.34 ms · 4.24 m @ 20 °C"
    );
    assert_eq!(s.x_axis.title, "ms");
    assert!(
        s.x_axis.labels().contains(&"0.0"),
        "{:?}",
        s.x_axis.labels()
    );
    // Linear: symmetric, 10 % headroom over the peak.
    assert!((s.y_axis.mapping.range.hi - 0.55).abs() < 1e-6);
    assert!((s.y_axis.mapping.range.lo + 0.55).abs() < 1e-6);
    assert_eq!(s.title, "Amplitude (FS)");
    // The impulse point is drawn at t = 0.
    let line = &s.scene.layers[1].polylines[0];
    assert!((line.points[5][0] - s.x_axis.mapping.to_px(0.0)).abs() < 1e-3);
    assert!(s.note.is_none());
}

#[test]
fn log_view_is_re_peak() {
    let f = frame();
    let v = ir_values(&f, IrMode::Log).expect("values");
    assert_eq!(title(IrMode::Log), "dB re peak");
    assert!((v[5] - 0.0).abs() < 1e-9);
    assert!((v[9] + 20.0).abs() < 1e-6);
    assert!((v[20] + 6.0206).abs() < 1e-3);
    assert!(v[0].is_nan());
    assert_eq!(
        y_range(&f, IrMode::Log, &IrAxes::default()),
        Range::new(-60.0, 3.0)
    );
    // Silent samples sit on the floor in the drawing.
    let s = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Log),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    let line = &s.scene.layers[1].polylines[0];
    assert_eq!(line.points.len(), 21);
    assert!((line.points[0][1] - s.plot.bottom()).abs() < 1e-3);
}

#[test]
fn etc_missing_or_present() {
    let mut f = frame();
    let s = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Etc),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(
        s.note.as_deref(),
        Some("ETC not published for this measurement")
    );
    assert!(s.scene.layers[1].polylines.is_empty());
    f.etc = Some((0..21).map(|i| -10.0 - i as f32).collect());
    f.meta.peak.etc = Some(ac2_proto::units::Db(-10.0));
    let v = ir_values(&f, IrMode::Etc).expect("etc");
    assert_eq!(v[0], 0.0);
    assert_eq!(v[20], -20.0);
}

#[test]
fn zoomed_time_range_and_stale() {
    let f = frame();
    let mut v = view(IrMode::Linear);
    v.ir.axes.time_ms = Some(Range::new(-0.2, 0.2));
    let s = ir_scene(
        &f,
        Color::WHITE,
        Some(Freshness::from_age(2.0)),
        &IrCtx {
            status: &Status::default(),
            view: &v,
            axes: &v.ir.axes,
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(s.x_axis.mapping.range, Range::new(-0.2, 0.2));
    assert_eq!(
        s.x_axis.labels(),
        [
            "−0.20", "−0.15", "−0.10", "−0.05", "0.00", "0.05", "0.10", "0.15", "0.20"
        ]
    );
    let stroke = s.scene.layers[1].polylines[0].stroke;
    assert!((stroke.color.a - Theme::dark().stale_alpha).abs() < 1e-6);
}

#[test]
fn banners_sit_above_the_plot() {
    let f = frame();
    let calm = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Log),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(calm.strip.h, 0.0);
    assert_eq!(calm.plot.y, MARGINS.top);
    let s = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &crate::banner::tests::everything(),
            view: &view(IrMode::Log),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(s.plot.y, s.strip.bottom() + MARGINS.top);
    assert_eq!(s.plot.bottom(), calm.plot.bottom());
    crate::canvas::tests::assert_banners_clear(&s.scene, &s.banners, &[s.plot]);
}

#[test]
fn narrow_plot_puts_the_origin_under_the_title() {
    use crate::canvas::tests::{intersects, label_box};
    let f = frame();
    let build = |w: f32| {
        let size = Viewport::new(w, 300.0);
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &Status::default(),
                view: &view(IrMode::Linear),
                axes: &IrAxes::default(),
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &Theme::dark(),
                },
                size,
            },
        )
    };
    let find = |s: &IrScene, t: &str| {
        s.scene.layers[0]
            .labels
            .iter()
            .find(|l| l.text == t)
            .cloned()
            .expect(t)
    };
    let wide = build(800.0);
    assert_eq!(
        find(&wide, &wide.origin).pos[1],
        find(&wide, &wide.title).pos[1]
    );
    let narrow = build(420.0);
    let (o, t) = (find(&narrow, &narrow.origin), find(&narrow, &narrow.title));
    assert!(o.pos[1] > t.pos[1]);
    assert!(!intersects(label_box(&o), label_box(&t)));
    // Where its own row is too narrow for the path, the origin says the delay alone; where
    // not even that fits, it goes whole rather than run over the value axis.
    assert_eq!(build(260.0).origin, "t = 0 at 12.34 ms");
    assert_eq!(build(100.0).origin, "");
}

/// The caption keeps where t = 0 is whole at every width, cutting the inputs first; on the
/// row under the title the cursor values' plate hangs below it, not over it.
#[test]
fn a_narrow_caption_keeps_the_origin_and_the_plate_clears_its_row() {
    let f = frame();
    let status = Status {
        inputs: "Loop return → Room mic at the back of the hall".into(),
        ..Status::default()
    };
    let axes = IrAxes {
        cursor_ms: Some(0.4),
        ..IrAxes::default()
    };
    let theme = Theme::dark();
    let build = |w: f32| {
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &status,
                view: &view(IrMode::Linear),
                axes: &axes,
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &theme,
                },
                size: Viewport::new(w, 300.0),
            },
        )
    };
    let wide = build(1200.0);
    assert!(
        wide.origin
            .starts_with("Loop return → Room mic at the back"),
        "{}",
        wide.origin
    );
    for w in [700.0, 560.0, 460.0, 420.0] {
        let s = build(w);
        assert!(
            s.origin.contains("t = 0 at inserted delay"),
            "{w}: {}",
            s.origin
        );
        assert!(
            !s.origin.ends_with('…'),
            "{w}: the origin is never cut: {}",
            s.origin
        );
        let o = s.scene.layers[0]
            .labels
            .iter()
            .find(|l| l.text == s.origin)
            .expect("the caption");
        let b = s.readout_box.expect("plate");
        assert!(
            b.rect.y >= o.pos[1] + theme.small_font_size,
            "{w}: the plate {:?} under the caption at {}",
            b.rect,
            o.pos[1]
        );
    }
}

/// The empty IR pane names why, in the operator's terms, under its banners.
#[test]
fn missing_ir_says_why() {
    let t = |w| missing_text("TF 1", w, "S");
    assert_eq!(t(IrMissing::Stopped), "TF 1 stopped — S starts it");
    assert_eq!(
        t(IrMissing::AudioStopped),
        "TF 1: the audio stopped — the IR returns with it"
    );
    assert_eq!(
        t(IrMissing::NoReference(Drive::Playing)),
        "no reference: nothing is driving the loopback"
    );
    assert_eq!(
        t(IrMissing::NoReference(Drive::Armed {
            fire: "Enter".into()
        })),
        "no reference: armed — Enter starts the stimulus"
    );
    assert_eq!(
        t(IrMissing::NoSignal),
        "no signal: the measurement input is below its floor"
    );
    assert_eq!(t(IrMissing::NotYet), "TF 1: no IR frame yet");
    assert_eq!(
        missing_text("TF 1", IrMissing::Hidden, "A"),
        "TF 1 hidden — A shows it"
    );
    let status = Status {
        protection: ac2_proto::frame::ProtectionFlags::NO_REFERENCE,
        ..Status::default()
    };
    let s = missing_scene(
        t(IrMissing::NoReference(Drive::Playing)),
        &status,
        &ViewState::default(),
        Style {
            chrome: PlotChrome::Full,
            theme: &Theme::dark(),
        },
        SIZE,
    );
    assert_eq!(s.banners[0].text, "NO REFERENCE");
    assert!(s.strip.bottom() < s.plot.y);
    let labels: Vec<&str> = s
        .scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|x| x.text.as_str()))
        .collect();
    assert!(labels.contains(&"no reference: nothing is driving the loopback"));
}

/// A long reason in a narrow pane breaks after the measurement's name and never leaves
/// the plot.
#[test]
fn a_long_reason_fits_a_narrow_pane() {
    let theme = Theme::dark();
    let note = missing_text("Reference → M30 FOH", IrMissing::NotYet, "S");
    let (wide, size) = note_lines(&note, 700.0, &theme);
    assert_eq!((wide, size), (vec![note.clone()], theme.font_size));
    let (narrow, size) = note_lines(&note, 190.0, &theme);
    assert_eq!(narrow, ["Reference → M30 FOH:", "no IR frame yet"]);
    assert_eq!(size, theme.small_font_size);
    let stopped = missing_text("Reference → M30 FOH", IrMissing::Stopped, "S");
    let (lines, _) = note_lines(&stopped, 190.0, &theme);
    assert_eq!(lines, ["Reference → M30 FOH stopped", "S starts it"]);
    for w in [60.0, 120.0, 190.0] {
        let (lines, size) = note_lines(&stopped, w, &theme);
        for l in lines {
            assert!(crate::canvas::text_width(&l, size) <= w, "{w}: {l}");
        }
    }
}

/// A kept IR is dimmed and tagged as its transfer curve: stopped is a final result (not
/// dimmed), audio stopped and STALE are not current (dimmed).
#[test]
fn a_kept_ir_is_tagged_like_its_curve() {
    let f = frame();
    let theme = Theme::dark();
    let draw = |fr: Freshness| {
        ir_scene(
            &f,
            Color::WHITE,
            Some(fr),
            &IrCtx {
                status: &Status::default(),
                view: &view(IrMode::Linear),
                axes: &IrAxes::default(),
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &theme,
                },
                size: SIZE,
            },
        )
    };
    let stopped = draw(Freshness::Stopped { age_s: 30.0 });
    assert_eq!(stopped.tag.as_deref(), Some("stopped"));
    let alpha = |s: &IrScene| s.scene.layers[1].polylines[0].stroke.color.a;
    assert_eq!(alpha(&stopped), Color::WHITE.a);
    let out = draw(Freshness::AudioStopped { age_s: 30.0 });
    assert_eq!(out.tag.as_deref(), Some("audio stopped"));
    assert!(alpha(&out) < Color::WHITE.a);
    assert_eq!(draw(Freshness::Fresh { age_s: 0.1 }).tag, None);
}

fn labels(s: &IrScene) -> Vec<String> {
    s.scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|x| x.text.clone()))
        .collect()
}

/// The cursor reads the sample nearest its time as each view draws it, on the cursor
/// values' plate, with a line at that sample's time.
#[test]
fn the_cursor_reads_time_and_value_in_every_mode() {
    let mut f = frame();
    f.etc = Some((0..21).map(|i| -10.0 - i as f32).collect());
    f.meta.peak.etc = Some(ac2_proto::units::Db(-10.0));
    let axes = IrAxes {
        // Between samples 8 and 9: snaps to 9, 0.4 ms.
        cursor_ms: Some(0.37),
        ..IrAxes::default()
    };
    let draw = |mode| {
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &Status::default(),
                view: &view(mode),
                axes: &axes,
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &Theme::dark(),
                },
                size: SIZE,
            },
        )
    };
    let lin = draw(IrMode::Linear);
    let cur = lin.cursor.clone().expect("cursor");
    assert!((cur.t_ms - 0.4).abs() < 1e-9);
    assert_eq!(cur.text(), "0.4 ms · +0.0500 FS");
    // On the plate as every pane's cursor values: the time, then the value.
    assert!(labels(&lin).contains(&cur.time));
    assert!(labels(&lin).contains(&cur.value));
    let x = lin.x_axis.mapping.to_px(0.4);
    assert!(
        lin.scene.layers[1]
            .polylines
            .iter()
            .any(|p| (p.points[0][0] - x).abs() < 1e-3),
        "cursor line at 0.4 ms"
    );
    assert_eq!(
        draw(IrMode::Log).cursor.expect("log").text(),
        "0.4 ms · −20.0 dB"
    );
    // ETC: sample 9 is −19 dB, 9 under the peak at sample 0.
    assert_eq!(
        draw(IrMode::Etc).cursor.expect("etc").text(),
        "0.4 ms · −9.0 dB"
    );
    // Under the axis the curve stands on its floor: the cursor reads no level of its own there.
    let mut low = f.clone();
    low.linear[9] = 1e-6;
    low.etc.as_mut().expect("etc")[9] = -120.0;
    for mode in [IrMode::Log, IrMode::Etc] {
        let y = drawn_y_range(&low, [], mode, &axes);
        let read = cursor_reading(&low, mode, &axes, y).expect("reading").value;
        assert_eq!(read, "< −60.0 dB", "{mode:?}");
    }
    // An envelope held at its lowest level, −200 dB re full scale, is −190 dB re this
    // peak of −10 dB: under that nothing is said.
    let mut silent = f.clone();
    silent.etc.as_mut().expect("etc")[9] = -200.0;
    let read = cursor_reading(&silent, IrMode::Etc, &axes, Range::new(-200.0, 3.0)).expect("etc");
    assert_eq!(read.value, "< −190.0 dB");
    // A silent sample in the log view has no level; beyond the IR the cursor stays on
    // its last sample.
    let at = |t: f64, mode| {
        let a = IrAxes {
            cursor_ms: Some(t),
            ..IrAxes::default()
        };
        cursor_reading(&f, mode, &a, y_range(&f, mode, &a))
            .expect("reading")
            .text()
    };
    assert_eq!(at(-0.5, IrMode::Log), "−0.5 ms · —");
    assert_eq!(at(9.0, IrMode::Linear), "1.5 ms · −0.250 FS");
    // Off: no reading, no line.
    let off = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Linear),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size: SIZE,
        },
    );
    assert_eq!(off.cursor, None);
    assert_eq!(off.readout_box, None);
    assert_eq!(off.scene.layers[1].polylines.len(), 1, "the curve alone");
}

/// The cursor's reading is on the plate every pane puts its cursor values on: at the plot's
/// top right, under the origin line, until dragged, then where it was dropped
/// at the text size set, inside the plot; T's step without a cursor takes it away.
#[test]
fn the_cursor_reading_is_on_the_readout_plate() {
    use crate::plate::{PlateHover, PlateKind};
    let f = frame();
    let axes = IrAxes {
        cursor_ms: Some(0.4),
        ..IrAxes::default()
    };
    let theme = Theme::dark();
    let draw = |v: &ViewState| {
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &Status::default(),
                view: v,
                axes: &axes,
                style: Style {
                    chrome: v.chrome,
                    theme: &theme,
                },
                size: SIZE,
            },
        )
    };
    let text = "+0.0500 FS";
    let row = |s: &IrScene| {
        s.scene.layers[2]
            .labels
            .iter()
            .find(|l| l.text == text)
            .cloned()
            .expect("the reading's row")
    };
    let fill = |s: &IrScene, b: &crate::plate::PlateBox| {
        s.scene.layers[2]
            .rects
            .iter()
            .find(|r| r.rect == b.rect)
            .expect("the plate's fill")
            .color
    };
    let auto = draw(&view(IrMode::Linear));
    let b = auto.readout_box.expect("plate");
    assert_eq!(auto.plates(), vec![b]);
    assert_eq!(
        (b.kind, b.area, b.scale),
        (PlateKind::Readout, auto.plot, 1.0)
    );
    assert_eq!(b.rect.right(), auto.plot.right() - crate::legend::INSET);
    let origin = auto.scene.layers[0]
        .labels
        .iter()
        .find(|l| l.text.starts_with("t = 0"))
        .expect("origin line");
    assert!(b.rect.y > origin.pos[1], "under the origin line");
    let l = row(&auto);
    assert_eq!(l.size, theme.small_font_size);
    assert!(b.rect.x < l.pos[0] && l.pos[0] <= b.rect.right());
    assert!(b.rect.y < l.pos[1] && l.pos[1] < b.rect.bottom());
    assert_eq!(fill(&auto, &b).a, theme.plate_alpha);

    // Dragged to the bottom-left at twice the text size.
    let mut v = view(IrMode::Linear);
    v.plates.readout.move_to(0.0, 1.0);
    v.plates.readout.set_scale(2.0);
    let moved = draw(&v);
    let m = moved.readout_box.expect("plate");
    assert_eq!(m.scale, 2.0);
    assert_eq!(m.rect.x, moved.plot.x + crate::legend::INSET);
    assert_eq!(m.rect.bottom(), moved.plot.bottom() - crate::legend::INSET);
    assert_eq!(row(&moved).size, 2.0 * theme.small_font_size);
    assert!(m.rect.w > 1.9 * b.rect.w && m.rect.h > 1.9 * b.rect.h);

    // A solid plate background applies to it, and the pointer on it lights it.
    let solid = Theme {
        plate_alpha: crate::plate::PlateBackground::Solid.alpha(),
        ..Theme::dark()
    };
    let s = ir_scene(
        &f,
        Color::WHITE,
        None,
        &IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Linear),
            axes: &axes,
            style: Style {
                chrome: PlotChrome::Full,
                theme: &solid,
            },
            size: SIZE,
        },
    );
    assert_eq!(fill(&s, &s.readout_box.expect("plate")).a, 1.0);
    let mut v = view(IrMode::Linear);
    v.plate_hover = Some(PlateHover {
        kind: PlateKind::Readout,
        grip: false,
    });
    let hot = draw(&v);
    assert_eq!(fill(&hot, &hot.readout_box.expect("plate")).a, 1.0);

    // Every chrome step without a cursor: no line, no plate.
    for chrome in [PlotChrome::Full, PlotChrome::NoGrid, PlotChrome::Bare] {
        let mut v = view(IrMode::Linear);
        v.chrome = chrome;
        let s = draw(&v);
        assert_eq!(s.readout_box.is_some(), chrome.cursor(), "{chrome:?}");
        assert_eq!(s.cursor.is_some(), chrome.cursor(), "{chrome:?}");
    }
}

/// The axes as navigated: a chosen amplitude range (linear) or dB range (log / ETC) and
/// time range are drawn and labelled as chosen; the defaults frame the whole IR.
#[test]
fn navigated_axes_are_drawn_as_chosen() {
    let f = frame();
    let axes = IrAxes {
        time_ms: Some(Range::new(0.0, 1.0)),
        amplitude: Some(Range::new(-0.1, 0.1)),
        level_db: Range::new(-30.0, 0.0),
        cursor_ms: None,
        cursor_mark_ms: None,
    };
    let draw = |mode| {
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &Status::default(),
                view: &view(mode),
                axes: &axes,
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &Theme::dark(),
                },
                size: SIZE,
            },
        )
    };
    let lin = draw(IrMode::Linear);
    assert_eq!(lin.x_axis.mapping.range, Range::new(0.0, 1.0));
    assert_eq!(lin.y_axis.mapping.range, Range::new(-0.1, 0.1));
    assert_eq!(
        lin.y_axis.labels(),
        [
            "−0.10", "−0.08", "−0.06", "−0.04", "−0.02", "0.00", "0.02", "0.04", "0.06", "0.08",
            "0.10"
        ]
    );
    assert_eq!(lin.x_axis.labels().first(), Some(&"0.0"));
    let log = draw(IrMode::Log);
    assert_eq!(log.y_axis.mapping.range, Range::new(-30.0, 0.0));
    assert!(
        log.y_axis.labels().contains(&"−30"),
        "{:?}",
        log.y_axis.labels()
    );
    assert_eq!(
        time_range(&f, &IrAxes::default()),
        Range::new(-0.5, 1.5),
        "the whole IR"
    );
    assert_eq!(
        y_range(&f, IrMode::Linear, &IrAxes::default()),
        auto_amplitude(&f)
    );
}

/// A kept time range that misses the IR (chosen on another measurement or at another rate)
/// shows the whole IR, the fit a new pane gets; one that overlaps it stands. Amplitude and
/// level ranges beyond what navigation reaches are drawn within its limits.
#[test]
fn a_kept_range_that_misses_the_ir_shows_the_whole_ir() {
    let f = frame();
    let whole = time_range(&f, &IrAxes::default());
    let at = |t: Range| {
        time_range(
            &f,
            &IrAxes {
                time_ms: Some(t),
                ..IrAxes::default()
            },
        )
    };
    assert_eq!(at(Range::new(400.0, 900.0)), whole, "after the IR");
    assert_eq!(at(Range::new(-90.0, -40.0)), whole, "before it");
    assert_eq!(
        at(Range::new(1.0, 50.0)),
        Range::new(1.0, 50.0),
        "overlapping"
    );
    let axes = IrAxes {
        amplitude: Some(Range::new(-1e9, 1e9)),
        level_db: Range::new(-1e6, 1e6),
        ..IrAxes::default()
    };
    let lin = y_range(&f, IrMode::Linear, &axes);
    assert!(
        lin.lo >= -IR_AMPLITUDE_LIMIT && lin.hi <= IR_AMPLITUDE_LIMIT,
        "{lin:?}"
    );
    for mode in [IrMode::Log, IrMode::Etc] {
        for r in [y_range(&f, mode, &axes), drawn_y_range(&f, [], mode, &axes)] {
            assert!(
                r.lo >= LEVEL_LIMIT_LO && r.hi <= LEVEL_LIMIT_HI,
                "{mode:?} {r:?}"
            );
        }
    }
    let lin = drawn_y_range(&f, [], IrMode::Linear, &axes);
    assert!(lin.hi <= IR_AMPLITUDE_LIMIT, "{lin:?}");
}

/// Across two rigs the inserted delay includes their unmeasured clock offset: time zero says
/// so, and no distance.
#[test]
fn time_zero_across_rigs_says_its_basis() {
    let origin = |anchor| {
        ir_scene_between(
            &frame(),
            Color::WHITE,
            None,
            &IrCtx {
                status: &Status::default(),
                view: &view(IrMode::Linear),
                axes: &IrAxes::default(),
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &Theme::dark(),
                },
                size: SIZE,
            },
            &crate::cross_rig::DelayBetween {
                ours: "pupu".into(),
                theirs: "ketunkolo".into(),
                anchor: Some(anchor),
            },
        )
        .origin
    };
    assert_eq!(
        origin(ac2_proto::model::Anchor::SystemTime),
        "t = 0 at inserted delay 12.34 ms · includes the clock offset between pupu and \
         ketunkolo (not measured)"
    );
    assert_eq!(
        origin(ac2_proto::model::Anchor::Arrival {
            reason: ac2_proto::model::ArrivalReason::SystemClock,
        }),
        "t = 0 at inserted delay 12.34 ms · off by the network transit from ketunkolo (not \
         measured)"
    );
}

/// Traces only: the IR alone, without the origin's caption or the cursor's plate; on the
/// stage it fills the pane and only a fault keeps its banner.
#[test]
fn traces_only_draws_the_ir_alone() {
    let f = frame();
    let axes = IrAxes {
        cursor_ms: Some(2.0),
        ..IrAxes::default()
    };
    let at = |chrome: PlotChrome, stage: bool| {
        let v = ViewState {
            chrome,
            stage,
            ..view(IrMode::Linear)
        };
        ir_scene(
            &f,
            Color::WHITE,
            None,
            &IrCtx {
                status: &crate::naked_tests::fault_and_notice(),
                view: &v,
                axes: &axes,
                style: Style {
                    chrome,
                    theme: &Theme::dark(),
                },
                size: SIZE,
            },
        )
    };
    let full = at(PlotChrome::Full, false);
    assert!(full.origin.contains("t = 0 at"), "{}", full.origin);
    assert!(!full.plates().is_empty());
    for stage in [false, true] {
        let s = at(PlotChrome::Bare, stage);
        assert_eq!(s.origin, "");
        assert!(s.plates().is_empty(), "stage {stage}");
        let drawn = crate::naked_tests::words(&s.scene, &s.banners);
        assert!(drawn.is_empty(), "stage {stage}: {drawn:?}");
        if stage {
            assert!(s.banners.is_empty(), "{:?}", s.banners);
            assert_eq!((s.plot.x, s.plot.right()), (0.0, SIZE.width));
            assert_eq!(s.plot.bottom(), SIZE.height);
        } else {
            assert_eq!(s.plot, full.plot);
        }
    }
}

/// A tracked live IR and a stored one compared into the pane, under the cursor and its
/// mark, between two rigs, with every banner up; `None`: no IR, the pane says why
/// ([`crate::naked_tests::cases`]).
pub(crate) fn naked_case(stage: bool, mode: Option<IrMode>) -> crate::primitives::Scene {
    use crate::ir::overlay::{IrCurve, ir_overlay_scene};
    use crate::trace::TraceKey;
    let f = frame();
    let mut other = frame();
    other.linear[7] = 0.3;
    let v = ViewState {
        chrome: PlotChrome::Bare,
        stage,
        ..view(mode.unwrap_or(IrMode::Linear))
    };
    let axes = IrAxes {
        cursor_ms: Some(2.0),
        cursor_mark_ms: Some(1.0),
        ..IrAxes::default()
    };
    let status = crate::naked_tests::everything_on();
    let ctx = IrCtx {
        status: &status,
        view: &v,
        axes: &axes,
        style: Style {
            chrome: PlotChrome::Bare,
            theme: &Theme::dark(),
        },
        size: SIZE,
    };
    let Some(_) = mode else {
        let s = missing_scene(
            "no transfer measurement".into(),
            &status,
            &v,
            ctx.style,
            SIZE,
        );
        return s.scene;
    };
    let curve = |key, frame, color, tracks| IrCurve {
        key,
        name: "Main".into(),
        tags: vec!["cmp".into()],
        frame: Some(frame),
        color,
        freshness: Some(crate::time::Freshness::from_age(30.0)),
        stale: None,
        clocks_lost: None,
        selected: tracks,
        tracks,
        without_latency: None,
    };
    let s = ir_overlay_scene(
        &[
            curve(TraceKey::Live(MeasId(1)), &f, Color::WHITE, true),
            curve(
                TraceKey::Stored(ac2_proto::units::TraceId(2)),
                &other,
                Color::rgb(0.3, 0.8, 0.3),
                false,
            ),
        ],
        &ctx,
        Some(&crate::cross_rig::DelayBetween {
            ours: "pupu".into(),
            theirs: "ketunkolo".into(),
            anchor: Some(ac2_proto::model::Anchor::SystemTime),
        }),
    )
    .expect("an IR");
    s.scene
}

/// Beside time zero, where the device states a latency that is in the delay: the figure
/// without it, on the live lead only. A plot too narrow for it keeps the delay itself.
#[test]
fn time_zero_says_the_delay_without_the_stated_latency() {
    use crate::ir::overlay::{IrCurve, ir_overlay_scene};
    use crate::trace::TraceKey;
    let f = frame();
    let origin = |key, size| {
        let curve = IrCurve {
            key,
            name: "Main".into(),
            tags: Vec::new(),
            frame: Some(&f),
            color: Color::WHITE,
            freshness: None,
            stale: None,
            clocks_lost: None,
            selected: false,
            tracks: false,
            without_latency: Some("6.34 ms without stated device latency".into()),
        };
        let ctx = IrCtx {
            status: &Status::default(),
            view: &view(IrMode::Linear),
            axes: &IrAxes::default(),
            style: Style {
                chrome: PlotChrome::Full,
                theme: &Theme::dark(),
            },
            size,
        };
        ir_overlay_scene(&[curve], &ctx, None)
            .expect("an IR")
            .origin
    };
    let live = TraceKey::Live(MeasId(1));
    let raw = "t = 0 at inserted delay 12.34 ms · 4.24 m @ 20 °C";
    assert_eq!(
        origin(live, SIZE),
        format!("{raw} · 6.34 ms without stated device latency")
    );
    let narrow = Viewport {
        width: 420.0,
        ..SIZE
    };
    assert_eq!(origin(live, narrow), raw);
}
