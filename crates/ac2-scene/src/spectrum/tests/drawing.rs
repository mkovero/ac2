use super::*;
use crate::canvas::MARGINS;

#[test]
fn bars_cover_band_edges() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = vec![-40.0; f.len()];
    let t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    let s = spectrum_scene(
        &[t],
        &Status::default(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(s.unit, "dBFS (band)");
    assert_eq!(s.caption, "1/3 oct · A-weighted");
    assert_eq!(s.y_axis.title, "dBFS (band)");
    // 20 Hz … 20 kHz shows 31 bands (the 20 Hz band is partly visible).
    let bars = &s.scene.layers[1].rects;
    assert_eq!(bars.len(), 31);
    // The 1 kHz bar spans its band edges and reaches −40 dB.
    let xm = s.x_axis.mapping;
    let k = f.iter().position(|x| *x == 1000.0).expect("1k");
    let bar = bars
        .iter()
        .find(|b| b.rect.x <= xm.to_px(1000.0) && b.rect.right() >= xm.to_px(1000.0))
        .expect("bar");
    assert!((bar.rect.x - (xm.to_px(e[k].0) + 0.5)).abs() < 1e-3);
    assert!((bar.rect.y - s.y_axis.mapping.to_px(-40.0)).abs() < 1e-3);
    assert!((bar.rect.bottom() - s.plot.bottom()).abs() < 1e-3);
}

#[test]
fn line_style_gaps_and_cursor() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let mut level: Vec<f32> = vec![-40.0; f.len()];
    level[15] = f32::NAN;
    let mut validity = vec![ValidityMask::NONE; f.len()];
    validity[20] = ValidityMask::INSUFFICIENT_RESOLUTION;
    let mut t = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    t.style = SpectrumStyle::Line;
    t.validity = Some(&validity);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let line = &s.scene.layers[1].polylines[0];
    assert_eq!(crate::canvas::tests::segments(&line.points).len(), 3);
    let cur = s.cursor.expect("cursor");
    assert_eq!(cur.freq, "1.00 kHz");
    assert_eq!(
        cur.rows,
        vec![("RTA".to_string(), "−40.0 dB SPL (band)".to_string())]
    );
}

/// A gliding curve is drawn where its glide has got to, and the cursor reads it there:
/// what is on the screen, not a frame the line has not reached yet.
#[test]
fn a_gliding_curve_is_drawn_between_frames_and_read_where_drawn() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let drawn = vec![-50.0f32; f.len()];
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.style = SpectrumStyle::Line;
    t.drawn = Some(&drawn);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let ym = s.y_axis.mapping;
    let line = &s.scene.layers[1].polylines[0];
    let y = line.points.iter().find(|p| p[1].is_finite()).map(|p| p[1]);
    assert_eq!(y, Some(ym.to_px(-50.0)));
    let cur = s.cursor.expect("cursor");
    assert_eq!(
        cur.rows,
        vec![("RTA".to_string(), "−50.0 dBFS (band)".to_string())]
    );
}

/// A trace spread by a display offset is drawn that much higher, its peak hold too, and
/// the plot and the cursor name the offset; an unshifted trace adds no note.
#[test]
fn offset_traces_move_and_say_so() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let peak = vec![-30.0f32; f.len()];
    let mut a = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    a.style = SpectrumStyle::Line;
    let mut b = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    b.style = SpectrumStyle::Line;
    b.name = "Main L S1".into();
    b.offset_db = 3.0;
    b.peak = Some(&peak);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(&[a, b], &Status::default(), &view, &Theme::dark(), SIZE);
    let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["RTA", "Main L S1 · offset +3.0 dB · peak hold"]);
    let ym = s.y_axis.mapping;
    let lines = &s.scene.layers[1].polylines;
    let y_of = |l: &Polyline| l.points.iter().find(|p| p[1].is_finite()).map(|p| p[1]);
    // Drawn last to first: B (its line, its peak hold) under A.
    assert_eq!(y_of(&lines[0]), Some(ym.to_px(-37.0)));
    assert_eq!(
        y_of(&lines[1]),
        Some(ym.to_px(-27.0)),
        "peak hold moves too"
    );
    assert_eq!(y_of(&lines[2]), Some(ym.to_px(-40.0)));
    let cur = s.cursor.expect("cursor");
    assert_eq!(
        cur.rows,
        [
            ("RTA".to_string(), "−40.0 dBFS (band)".to_string()),
            (
                "Main L S1 · offset +3.0 dB".to_string(),
                "−37.0 dBFS (band)".to_string()
            ),
        ]
    );
    assert!(
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .any(|l| l.text == "Main L S1 · offset +3.0 dB · peak hold")
    );
}

#[test]
fn peak_overlay_drawn_when_enabled() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let peak = vec![-20.0f32; f.len()];
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    let view = ViewState::default();
    let s = spectrum_scene(
        &[t.clone()],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    assert!(s.scene.layers[1].polylines.is_empty());
    t.peak = Some(&peak);
    let s = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let caps = &s.scene.layers[1].polylines[0];
    assert_eq!(crate::canvas::tests::segments(&caps.points).len(), 31);
    let y = s.y_axis.mapping.to_px(-20.0);
    assert!(
        caps.points
            .iter()
            .filter(|p| p[1].is_finite())
            .all(|p| (p[1] - y).abs() < 1e-3)
    );
}

#[test]
fn banners_sit_above_the_plot() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let build = |status: &Status| {
        spectrum_scene(
            &[rta_trace(&f, &e, &level, LevelScale::Dbfs)],
            status,
            &view,
            &Theme::dark(),
            SIZE,
        )
    };
    let calm = build(&Status::default());
    assert_eq!(calm.strip.h, 0.0);
    // The legend is a plate in the plot: the plot starts under the strip.
    assert_eq!(calm.plot.y, MARGINS.top);
    let s = build(&crate::banner::tests::everything());
    assert_eq!(s.banners.len(), crate::banner::MAX_BANNERS);
    assert_eq!(s.plot.y, s.strip.bottom() + MARGINS.top);
    assert_eq!(s.plot.bottom(), calm.plot.bottom());
    assert!(s.cursor.is_some());
    crate::canvas::tests::assert_banners_clear(&s.scene, &s.banners, &[s.plot]);
}

/// Several live spectra and captures are told apart by the legend plate the transfer view
/// has: name, colour and tags, at the plot's top left under the unit, inside the plot; on a
/// short pane the rows scroll and a line says how many are out of view. Moved, scaled and
/// hidden as the pane's legend place and view say.
#[test]
fn legend_names_every_curve_on_its_plate() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let names = ["Main L", "Main R", "Sub array", "Front fill", "Delay tower"];
    let mut traces: Vec<SpectrumTrace<'_>> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
            t.key = TraceKey::Live(MeasId(i as u32 + 1));
            t.name = (*n).to_string();
            t.color = Color::rgb(0.1 * i as f32, 0.5, 0.5);
            t
        })
        .collect();
    traces[1].freshness = Some(Freshness::Stopped { age_s: 3.0 });
    traces[2].offset_db = -6.0;
    traces[3].selected = true;
    let build = |w: f32, h: f32, view: &ViewState| {
        spectrum_scene(
            &traces,
            &Status::default(),
            view,
            &Theme::dark(),
            Viewport::new(w, h),
        )
    };
    let view = ViewState::default();
    let wide = build(1200.0, 500.0, &view);
    assert_eq!(
        wide.legend_shown,
        [
            "Main L",
            "Main R · stopped",
            "Sub array · offset \u{2212}6.0 dB",
            "Front fill",
            "Delay tower"
        ]
    );
    assert_eq!(wide.legend.len(), 5);
    assert_eq!(wide.legend[1].tags, ["stopped"]);
    let selected: Vec<bool> = wide.legend.iter().map(|e| e.selected).collect();
    assert_eq!(selected, [false, false, false, true, false]);
    let b = wide.legend_box.as_ref().expect("legend plate");
    assert_eq!(b.plate.kind, crate::plate::PlateKind::Legend);
    assert_eq!(b.rect.x, wide.plot.x + crate::legend::INSET);
    assert!(
        b.rect.y > wide.plot.y + 12.0,
        "under the unit: {:?}",
        b.rect
    );
    assert!(
        wide.plates()
            .iter()
            .any(|p| p.kind == crate::plate::PlateKind::Legend)
    );
    // A click on a row names its curve.
    let y = b.row_y(3).expect("fourth row");
    let front = Some(TraceKey::Live(MeasId(4)));
    assert_eq!(
        crate::legend::hit_at(&wide.legend_hits, b.rect.x + 8.0, y),
        front
    );
    assert_eq!(wide.legend_hits.len(), 5);
    // Short: the rows scroll inside the plate, the plate inside the plot.
    let short = build(300.0, 150.0, &view);
    let sb = short.legend_box.as_ref().expect("legend plate");
    assert!(sb.shown < 5, "{sb:?}");
    assert!(
        sb.more.as_deref().is_some_and(|m| m.ends_with("below")),
        "{sb:?}"
    );
    assert_eq!(short.legend_hits.len(), sb.shown);
    assert!(sb.rect.bottom() <= short.plot.bottom() && sb.rect.right() <= short.plot.right());
    // Dragged to the bottom right and hidden, as on the transfer view.
    let mut moved = view;
    moved.plates.legend.move_to(1.0, 1.0);
    let m = build(1200.0, 500.0, &moved);
    let mb = m.legend_box.as_ref().expect("legend plate");
    assert_eq!(mb.rect.right(), m.plot.right() - crate::legend::INSET);
    assert_eq!(mb.rect.bottom(), m.plot.bottom() - crate::legend::INSET);
    moved.legend.hidden = true;
    let h = build(1200.0, 500.0, &moved);
    assert!(h.legend_box.is_none() && h.legend_hits.is_empty() && h.legend_shown.is_empty());
}

#[test]
fn line_thinning_keeps_peaks() {
    // 32768 linear bins up to 24 kHz on a ~740 px log axis: thousands of bins per
    // pixel at the top. Two single-bin tones and one sub-pixel invalid bin.
    let n = 32_768;
    let f: Vec<f64> = (0..n).map(|i| i as f64 * 24_000.0 / n as f64).collect();
    let e: Vec<(f64, f64)> = f.iter().map(|x| (*x, *x)).collect();
    let mut level = vec![-90.0f32; n];
    let (k1, k2) = (13_653, 25_000); // 10.0 kHz, 18.3 kHz
    level[k1] = -12.0;
    level[k2] = -20.0;
    let mut validity = vec![ValidityMask::NONE; n];
    validity[k1 + 1] = ValidityMask::SETTLING;
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.style = SpectrumStyle::Line;
    t.quantity = Quantity::Tone;
    t.validity = Some(&validity);
    t.peak = Some(&level);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-100.0, 0.0),
            ..SpectrumView::default()
        },
        ..ViewState::default()
    };
    let s = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let (xm, ym) = (s.x_axis.mapping, s.y_axis.mapping);
    for line in &s.scene.layers[1].polylines {
        // At most one point per pixel column, plus the off-plot neighbours.
        assert!(
            line.points.len() <= s.plot.w as usize + 3,
            "{}",
            line.points.len()
        );
        assert_eq!(crate::canvas::tests::segments(&line.points).len(), 1);
        for (k, v) in [(k1, -12.0), (k2, -20.0)] {
            let want = [xm.to_px(f[k]), ym.to_px(v)];
            assert!(line.points.contains(&want), "peak at {} Hz missing", f[k]);
        }
        // Everything else stays on the floor.
        let floor = ym.to_px(-90.0);
        let high = line.points.iter().filter(|p| p[1] < floor - 1e-3).count();
        assert_eq!(high, 2);
    }
}

/// Fill draws, per trace, an area whose top edge is exactly the line (the same thinned
/// points and the same gaps) and whose bottom is the plot bottom; a stale trace's fill dims
/// with its line, and the peak hold stays a line.
#[test]
fn fill_is_the_line_over_an_area_to_the_bottom() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let mut level: Vec<f32> = vec![-40.0; f.len()];
    level[15] = f32::NAN;
    let peak = vec![-30.0f32; f.len()];
    let mut a = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    a.style = SpectrumStyle::Fill;
    a.peak = Some(&peak);
    let mut b = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    b.style = SpectrumStyle::Fill;
    b.name = "Main L S1".into();
    b.offset_db = 6.0;
    b.freshness = Some(Freshness::Stale { age_s: 3.0 });
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        ..ViewState::default()
    };
    let theme = Theme::dark();
    let s = spectrum_scene(&[a, b], &Status::default(), &view, &theme, SIZE);
    let data = &s.scene.layers[1];
    assert!(data.rects.is_empty());
    assert_eq!(data.bands.len(), 2);
    // Drawn last to first: line B, line A, A's peak hold.
    assert_eq!(data.polylines.len(), 3);
    assert!(data.polylines[2].stroke.dash.is_some());
    for (band, line) in data
        .bands
        .iter()
        .zip([&data.polylines[0], &data.polylines[1]])
    {
        assert_eq!(band.points.len(), line.points.len());
        for (bp, lp) in band.points.iter().zip(&line.points) {
            assert!(bp.x == lp[0] || (bp.x.is_nan() && lp[0].is_nan()));
            assert!(bp.y0 == lp[1] || (bp.y0.is_nan() && lp[1].is_nan()));
            assert_eq!(bp.y1, s.plot.bottom());
        }
        assert_eq!(crate::canvas::tests::segments(&line.points).len(), 2);
        assert_eq!(band.color, line.stroke.color.with_alpha(theme.fill_alpha));
    }
    assert!(
        data.bands[0].color.a < data.bands[1].color.a,
        "stale B dims"
    );
}

#[test]
fn tone_traces_ignore_bar_style() {
    // 4096-point FFT at 48 kHz: a 1 kHz tone in one bin, ~0.5 px wide on this axis.
    let n = 2049;
    let f: Vec<f64> = (0..n).map(|i| i as f64 * 48_000.0 / 4096.0).collect();
    let e: Vec<(f64, f64)> = f.iter().map(|x| (x - 5.86, x + 5.86)).collect();
    let k = 85; // 996 Hz
    let mut level = vec![-80.0f32; n];
    level[k] = -30.0;
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.quantity = Quantity::Tone;
    let bars = ViewState::default();
    assert_eq!(t.style, SpectrumStyle::Bars);
    let s = spectrum_scene(&[t], &Status::default(), &bars, &Theme::dark(), SIZE);
    assert!(s.scene.layers[1].rects.is_empty());
    let line = &s.scene.layers[1].polylines[0];
    let want = [s.x_axis.mapping.to_px(f[k]), s.y_axis.mapping.to_px(-30.0)];
    assert!(line.points.contains(&want));
    // The plain line: a fill is only drawn when Fill is chosen.
    assert!(s.scene.layers[1].bands.is_empty());
}

#[test]
fn max_per_pixel_groups_by_pixel() {
    let xs = [0.1, 0.5, 0.9, 1.2, 2.0, 2.5, 3.7];
    let ys = [5.0, 3.0, 4.0, f32::NAN, f32::NAN, 7.0, 1.0];
    let (x, y) = max_per_pixel(&xs, &ys);
    assert_eq!(x, [0.5, 1.2, 2.5, 3.7]);
    assert_eq!(y[0], 3.0);
    assert!(y[1].is_nan());
    assert_eq!(&y[2..], [7.0, 1.0]);
    // Sparse input passes through unchanged.
    let (x, y) = max_per_pixel(&[1.0, 5.0], &[2.0, 3.0]);
    assert_eq!((x, y), (vec![1.0, 5.0], vec![2.0, 3.0]));
}

/// A live multi-resolution spectrum: its caption and unit say so, a dashed line marks
/// each window change with the window's length, the columns below what its longest
/// window resolves are shaded, and the cursor names the windows behind its column.
#[test]
fn multires_spectrum_marks_where_its_windows_change() {
    let bands = crate::stitch::tests::bands_96k();
    let grid = GridDef::Log {
        ppo: 48,
        k_min: -7 * 48,
        k_max: 263,
    };
    let freqs = grid.centres();
    let edges = grid.edges();
    let spec = SpecFrame {
        meas: MeasId(3),
        meta: ac2_proto::frame::SpecMeta {
            centres: Vec::new(),
            peaks: None,
            window: Window::Hann,
            scale: LevelScale::Dbfs,
            level: SpecLevel::Tone,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            mic_range: None,
            smoothing: None,
            math: None,
            bands: Some(Box::new(bands)),
            harmonics: None,
            no_tone: None,
            noise: None,
        },
        level: freqs.iter().map(|_| -60.0).collect(),
    };
    let t = SpectrumTrace::spectrum(
        &spec,
        LiveMeta {
            captured: WallNs(0),
            curve: None,
            freqs: &freqs,
            edges: &edges,
            name: "Main L".into(),
            color: Color::WHITE,
            freshness: Freshness::from_age(0.0),
        },
    );
    assert_eq!(t.caption, "Hann window · multi-res 1/48 oct");
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    let windows: Vec<&str> = s.stitches.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(
        windows,
        ["683 ms", "341 ms", "171 ms", "85 ms", "43 ms", "21 ms"]
    );
    assert_eq!(s.unresolved.len(), 1);
    assert!(s.unit.starts_with("dBFS (tone, multi-res)"), "{}", s.unit);
    assert_eq!(
        s.unit_help.as_deref(),
        Some("Tone level: a sine reads its RMS, noise tilts up")
    );
    let cur = s.cursor.expect("cursor");
    assert!(cur.freq.ends_with(" · 171 + 85 ms windows"), "{}", cur.freq);
    let labels: Vec<&str> = s
        .scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|l| l.text.as_str()))
        .collect();
    for w in &windows {
        assert!(labels.contains(w), "{w} not drawn");
    }

    // T past the grid takes the window changes and the shading away with it.
    for chrome in [
        crate::view::PlotChrome::NoGrid,
        crate::view::PlotChrome::Bare,
    ] {
        let bare = ViewState { chrome, ..view };
        let s = spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &bare,
            &Theme::dark(),
            SIZE,
        );
        assert!(s.stitches.is_empty(), "{chrome:?}");
        assert!(s.unresolved.is_empty(), "{chrome:?}");
    }

    // Below the longest window's reach the cursor says the column repeats its bin.
    let low = ViewState {
        cursor_hz: Some(50.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &low,
        &Theme::dark(),
        SIZE,
    );
    let cur = s.cursor.expect("cursor");
    assert!(cur.freq.contains("683 ms window"), "{}", cur.freq);

    // The marker's toggle hides both.
    let off = ViewState {
        unresolved: false,
        ..ViewState::default()
    };
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &off,
        &Theme::dark(),
        SIZE,
    );
    assert!(s.stitches.is_empty() && s.unresolved.is_empty());
}

/// The cursor stays at the frequency it was put at, as on the spectrograph beside the
/// spectrum, and reads the bin whose band holds it: 59.9 Hz on 5.86 Hz bins is bin 10
/// (55.7–61.5 Hz), not that bin's centre, nor the nearest centre's neighbour.
#[test]
fn cursor_stays_where_it_was_put_and_reads_the_bin_holding_it() {
    let bin = 48_000.0 / 8192.0;
    let f: Vec<f64> = (1..40).map(|k| f64::from(k) * bin).collect();
    let e: Vec<(f64, f64)> = f.iter().map(|c| (c - bin / 2.0, c + bin / 2.0)).collect();
    let level: Vec<f32> = (1..40).map(|k| -(k as f32)).collect();
    let t = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(59.9),
        ..ViewState::default()
    };
    let s = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let cur = s.cursor.expect("cursor");
    assert_eq!(cur.freq_hz, 59.9);
    assert_eq!(cur.freq, "59.9 Hz");
    assert_eq!(
        cur.rows,
        vec![("RTA".to_string(), "−10.0 dB SPL (band)".to_string())]
    );
}

/// Compared curves of different quantities read the same number differently, so each
/// cursor row names its own: a tone, a density, a smoothed tone.
#[test]
fn cursor_rows_name_tone_or_density() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = vec![-40.0; f.len()];
    let mut tone = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    tone.quantity = Quantity::Tone;
    tone.name = "Spectrum 1".to_string();
    let mut density = tone.clone();
    density.quantity = Quantity::Density;
    density.name = "Spectrum 2".to_string();
    let mut smoothed = tone.clone();
    smoothed.quantity = Quantity::SmoothedTone(SmoothingFraction::Sixth);
    smoothed.name = "Spectrum 3".to_string();
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(
        &[tone, density, smoothed],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    let cur = s.cursor.expect("cursor");
    let values: Vec<&str> = cur.rows.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        values,
        [
            "−40.0 dB SPL (tone)",
            "−40.0 dB SPL/Hz (density)",
            "−40.0 dB SPL (tone, 1/6 oct smoothed)",
        ]
    );
}

/// A digital level is signed wherever a graph reads one, so a level above full scale
/// cannot read as one below it; a sound level is not, and a density keeps its `/Hz`.
#[test]
fn a_dbfs_reading_is_signed_and_a_db_spl_reading_is_not() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = vec![3.0; f.len()];
    let mut over = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    over.quantity = Quantity::Tone;
    let mut density = over.clone();
    density.quantity = Quantity::Density;
    let mut spl = over.clone();
    spl.scale = LevelScale::DbSpl;
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let s = spectrum_scene(
        &[over, density, spl],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    let cur = s.cursor.expect("cursor");
    let values: Vec<&str> = cur.rows.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        values,
        [
            "+3.0 dBFS (tone)",
            "+3.0 dBFS/Hz (density)",
            "3.0 dB SPL (tone)"
        ]
    );
    assert_eq!(
        level_text(-23.46, LevelScale::Dbfs, Quantity::Tone),
        "−23.5 dBFS"
    );
    assert_eq!(
        level_text(0.0, LevelScale::Dbfs, Quantity::Tone),
        "0.0 dBFS"
    );
    assert_eq!(
        level_text(94.0, LevelScale::DbSpl, Quantity::Density),
        "94.0 dB SPL/Hz"
    );
    assert_eq!(
        level_noted(f64::NAN, LevelScale::Dbfs, Quantity::Density),
        "—"
    );
}

/// The pane's own curve draws over the compared ones, the first compared over the second,
/// and each layer down has a lighter fill / bars; every curve keeps its own style.
#[test]
fn compared_layers_stack_in_compare_order_and_lighten() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let mut own = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    own.style = SpectrumStyle::Fill;
    own.color = Color::rgb(1.0, 0.0, 0.0);
    let mut first = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    first.style = SpectrumStyle::Fill;
    first.color = Color::rgb(0.0, 1.0, 0.0);
    (first.compared, first.layer) = (true, 1);
    let mut second = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    second.color = Color::rgb(0.0, 0.0, 1.0);
    (second.compared, second.layer) = (true, 2);
    let theme = Theme::dark();
    let s = spectrum_scene(
        &[own, first, second],
        &Status::default(),
        &ViewState::default(),
        &theme,
        SIZE,
    );
    let data = &s.scene.layers[1];
    // The second compared keeps its bars; the two fills draw over them.
    assert!(data.rects.iter().all(|r| r.color.b == 1.0));
    assert!(
        (data.rects[0].color.a - theme.bar_alpha * layer_alpha(2)).abs() < 1e-6,
        "{}",
        data.rects[0].color.a
    );
    // Fills (and lines) in drawing order: the first compared, then the pane's own on top.
    let fills: Vec<(f32, f32)> = data.bands.iter().map(|b| (b.color.g, b.color.a)).collect();
    assert_eq!(
        fills,
        [
            (1.0, theme.fill_alpha * layer_alpha(1)),
            (0.0, theme.fill_alpha)
        ]
    );
    assert_eq!(data.polylines.len(), 2);
    assert_eq!(data.polylines[1].stroke.color.r, 1.0, "own line on top");
    assert!(layer_alpha(1) < 1.0 && layer_alpha(9) >= 0.45 && layer_alpha(0) == 1.0);
}

/// The bands of an RTA that have not filled yet stand shaded with nothing drawn in them, and
/// the cursor there says why, in the transfer view's words.
#[test]
fn bands_still_filling_are_shaded_and_named() {
    let centres = [25.0, 31.6, 39.8, 50.1, 63.1];
    let edges: Vec<(f64, f64)> = centres.iter().map(|c| (c * 0.89, c * 1.12)).collect();
    let level = [f32::NAN, f32::NAN, -20.0, -20.0, -20.0];
    let mut validity = [ValidityMask::NONE; 5];
    validity[0] = ValidityMask::SETTLING;
    validity[1] = ValidityMask::SETTLING;
    let mut t = rta_trace(&centres, &edges, &level, LevelScale::Dbfs);
    t.validity = Some(&validity);
    let view = ViewState {
        cursor_hz: Some(25.0),
        ..ViewState::default()
    };
    let draw = |t| spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let s = draw(t.clone());
    assert_eq!(s.unresolved.len(), 1);
    assert_eq!(s.unresolved[0].text, "below 35 Hz: still averaging");
    let c = s.cursor.expect("cursor");
    assert!(c.freq.ends_with(" · still averaging"), "{}", c.freq);
    t.validity = None;
    assert!(draw(t).unresolved.is_empty());
}
