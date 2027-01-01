//! The plates of the spectrograph view: the legend, the tracked peaks and the harmonics.

use super::*;

/// The spectrograph has the legend plate of every view over the curve it draws (the stored
/// one beside it is not drawn here, so it has no row), in the plot; with the measurement's
/// peak mode tracking (P), its peaks are marked on the newest row and listed.
#[test]
fn the_legend_plate_and_tracked_peaks() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let key = crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1));
    let trace = |key, name: &str| SpectrumTrace {
        weighting: None,
        key,
        name: name.into(),
        color: crate::primitives::Color::WHITE,
        freqs: &[],
        edges: &[],
        level: &[],
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        bin_hz: None,
        caption: String::new(),
        freshness: Some(crate::time::Freshness::Stopped { age_s: 1.0 }),
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let stored = crate::trace::TraceKey::Stored(ac2_proto::units::TraceId(7));
    let peaks = [
        crate::spectrum::peaks::Peak {
            freq_hz: 1000.0,
            column: 0,
            level: -40.0,
        },
        crate::spectrum::peaks::Peak {
            freq_hz: 100.0,
            column: 0,
            level: -50.0,
        },
    ];
    let mut traces = [trace(key, "Main"), trace(stored, "Main S1")];
    traces[0].tracked = Some(crate::spectrum::peaks::Tracked {
        max: &peaks,
        min: &[],
    });
    let input = SpectrographInput {
        key,
        history: &h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::default(),
        lead_slots: 0.0,
    };
    let mut view = ViewState::default();
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let size = Viewport::new(800.0, 500.0);
    let at = |view: &ViewState| {
        spectrograph_scene(
            &traces,
            &Status::default(),
            Ok(&input),
            view,
            &Theme::dark(),
            size,
        )
    };
    let s = at(&view);
    assert_eq!(s.legend_shown, ["Main · stopped"]);
    let drawn = s.scene.layers.iter().flat_map(|l| &l.labels);
    assert!(drawn.into_iter().any(|l| l.text == "Main · stopped"));
    let [hit] = s.legend_hits[..] else {
        panic!("one row: {:?}", s.legend_hits)
    };
    assert_eq!(hit.key, key);
    let lb = s.legend_box.as_ref().expect("legend plate");
    assert_eq!(lb.rect.x, s.plot.x + crate::legend::INSET);
    assert_eq!(lb.rect.y, s.plot.y + crate::legend::INSET);
    // Tracked: a box and a rank per peak at the plot's top, the list on its plate.
    assert_eq!(s.peaks.len(), 1);
    assert_eq!(s.peaks[0].rows.len(), 2);
    let list = s.peak_list.as_deref().expect("peak list");
    assert!(list.starts_with("max\n1  1.00 kHz  −40.0 dBFS"), "{list}");
    let ranks: Vec<&str> = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.labels)
        .filter(|l| l.text == "1" || l.text == "2")
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(ranks, ["1", "2"]);
    assert_eq!(
        s.plates().iter().map(|p| p.kind).collect::<Vec<_>>(),
        [
            crate::plate::PlateKind::Legend,
            crate::plate::PlateKind::Peaks
        ]
    );
    // Traces only: the picture alone, as on every view: no legend, caption, peaks, colour
    // bar numbers or plates.
    view.chrome = crate::view::PlotChrome::Bare;
    let bare = at(&view);
    assert!(bare.legend_shown.is_empty() && bare.legend_hits.is_empty());
    assert!(bare.peak_list.is_none() && bare.plates().is_empty());
    assert_eq!(bare.caption, "");
    assert_eq!(
        crate::naked_tests::words(&bare.scene, &bare.banners),
        [""; 0]
    );
    assert_eq!(bare.plot, s.plot);
    // On the stage only a fault keeps its banner, and the history takes the whole pane.
    view.stage = true;
    let status = crate::naked_tests::fault_and_notice();
    let stage = spectrograph_scene(&traces, &status, Ok(&input), &view, &Theme::dark(), size);
    assert!(stage.banners.is_empty(), "{:?}", stage.banners);
    assert_eq!(
        crate::naked_tests::words(&stage.scene, &stage.banners),
        [""; 0]
    );
    assert_eq!(
        (stage.plot.x, stage.plot.right(), stage.plot.bottom()),
        (0.0, size.width, size.height)
    );
    view.stage = false;
    view.chrome = crate::view::PlotChrome::Full;
    // Hidden, as every legend.
    view.legend.hidden = true;
    let hidden = at(&view);
    assert!(hidden.legend_box.is_none() && hidden.legend_hits.is_empty());
}

/// The spectrograph has the harmonics plate of the spectrum view over the measurement it
/// draws, bottom-left clear of its peak list and the legend, without marks (no level axis).
#[test]
fn the_spectrograph_has_the_harmonics_plate() {
    use ac2_proto::frame::{HarmonicReading, HarmonicUnreadable, SpecHarmonics};
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let key = crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1));
    let reading = SpecHarmonics {
        f0: ac2_proto::units::Hz(1000.0),
        on_bin: false,
        band: ac2_proto::model::FreqRange {
            lo_hz: ac2_proto::units::Hz(20.0),
            hi_hz: ac2_proto::units::Hz(20_000.0),
        },
        reading: HarmonicReading::Unreadable {
            reason: HarmonicUnreadable::RectangularOffBin,
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: ac2_proto::frame::ThdnReading::Unreadable {
            reason: ac2_proto::frame::ThdnUnreadable::Settling,
        },
    };
    let peaks = [crate::spectrum::peaks::Peak {
        freq_hz: 1000.0,
        column: 0,
        level: -40.0,
    }];
    let traces = [SpectrumTrace {
        weighting: None,
        key,
        name: "Main".into(),
        color: crate::primitives::Color::WHITE,
        freqs: &[],
        edges: &[],
        level: &[],
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: Some(crate::spectrum::peaks::Tracked {
            max: &peaks,
            min: &[],
        }),
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        bin_hz: None,
        caption: String::new(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: Some(&reading),
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    }];
    let input = SpectrographInput {
        key,
        history: &h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::default(),
        lead_slots: 0.0,
    };
    let mut view = ViewState::default();
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let at = |view: &ViewState| {
        spectrograph_scene(
            &traces,
            &Status::default(),
            Ok(&input),
            view,
            &Theme::dark(),
            Viewport::new(800.0, 500.0),
        )
    };
    let s = at(&view);
    assert_eq!(
        s.harmonic_list.as_deref(),
        Some(
            "sine 1000 Hz · not read: a rectangular window needs the sine on a bin\n\
             H1  —\nH2  —\nH3  —\nH4  —\nH5  —\nH6  —\nH7  —\nH8  —\nH9  —\nH10  —\n\
             THD  —\nTHD+N  — · settling"
        )
    );
    let b = s.harmonics_box.expect("the harmonics plate");
    assert_eq!(b.kind, crate::plate::PlateKind::Harmonics);
    let list = s.peaks_box.expect("the peak list").rect;
    assert!(b.rect.right() < list.x);
    assert_eq!(b.rect.x, s.plot.x + crate::legend::INSET);
    assert_eq!(b.rect.bottom(), s.plot.bottom() - crate::legend::INSET);
    assert_eq!(
        s.plates().iter().map(|p| p.kind).collect::<Vec<_>>(),
        [
            crate::plate::PlateKind::Legend,
            crate::plate::PlateKind::Peaks,
            crate::plate::PlateKind::Harmonics
        ]
    );
    view.chrome = crate::view::PlotChrome::Bare;
    let bare = at(&view);
    assert!(bare.harmonic_list.is_none() && bare.harmonics_box.is_none());
}

/// P on with no peak found yet (a quiet input): the peak list shows, its rows empty, as it
/// does on every pane.
#[test]
fn the_peak_list_shows_with_no_peaks() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let key = crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1));
    let traces = [SpectrumTrace {
        weighting: None,
        key,
        name: "Main".into(),
        color: crate::primitives::Color::WHITE,
        freqs: &[],
        edges: &[],
        level: &[],
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: Some(crate::spectrum::peaks::Tracked { max: &[], min: &[] }),
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        bin_hz: None,
        caption: String::new(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    }];
    let input = SpectrographInput {
        key,
        history: &h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::default(),
        lead_slots: 0.0,
    };
    let mut view = ViewState::default();
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let s = spectrograph_scene(
        &traces,
        &Status::default(),
        Ok(&input),
        &view,
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
    );
    assert!(s.peaks_box.is_some());
    let list = s.peak_list.as_deref().expect("a list of no peaks");
    assert_eq!(list.lines().nth(1), Some("1  —"));
    assert_eq!(list.lines().count(), 1 + crate::spectrum::peaks::TRACKED);
}

/// A history of several frames with tracked peaks under the cursor, the follow shade and
/// every banner up ([`crate::naked_tests::cases`]).
pub(crate) fn naked_case(stage: bool) -> crate::primitives::Scene {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    for i in 0..10 {
        f.push(&mut h, T0 + i * FRAME_NS * 30, -40.0 - i as f32);
    }
    let key = crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1));
    let peaks = [crate::spectrum::peaks::Peak {
        freq_hz: 1000.0,
        column: 0,
        level: -40.0,
    }];
    let trace = SpectrumTrace {
        weighting: None,
        key,
        name: "Main".into(),
        color: crate::primitives::Color::WHITE,
        freqs: &[],
        edges: &[],
        level: &[],
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: Some(crate::spectrum::peaks::Tracked {
            max: &peaks,
            min: &[],
        }),
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        bin_hz: None,
        caption: "1/3 oct · A".into(),
        freshness: Some(crate::time::Freshness::from_age(30.0)),
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: true,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let input = SpectrographInput {
        key,
        history: &h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: Some(crate::time::Freshness::from_age(30.0)),
        colours: Colormap::default(),
        lead_slots: 0.0,
    };
    let mut view = ViewState {
        cursor_hz: Some(1000.0),
        cursor_mark_hz: Some(200.0),
        chrome: crate::view::PlotChrome::Bare,
        stage,
        ..ViewState::default()
    };
    view.spectrum.mode = SpectrumMode::Spectrograph;
    view.spectrum.follow_shade = 1.0;
    let s = spectrograph_scene(
        &[trace],
        &crate::naked_tests::everything_on(),
        Ok(&input),
        &view,
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
    );
    s.scene
}

/// Nothing to draw yet: the pane says why, in a window ([`crate::naked_tests::cases`]).
pub(crate) fn naked_missing(stage: bool) -> crate::primitives::Scene {
    let mut view = ViewState {
        cursor_hz: Some(1000.0),
        chrome: crate::view::PlotChrome::Bare,
        stage,
        ..ViewState::default()
    };
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let s = spectrograph_scene(
        &[],
        &crate::naked_tests::everything_on(),
        Err("no spectrum measurement"),
        &view,
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
    );
    s.scene
}

/// The cursor reads what the picture shows in its pixel: a tone's row is narrower than a
/// pixel on a small pane and shows in the whole of it, so the whole pixel nearest a tone
/// reads the tone; on a wide pane every pixel inside the row does.
#[test]
fn the_cursor_beside_a_tone_reads_the_tone_the_pixel_shows() {
    let g = log_bins();
    let (freqs, edges) = (g.centres(), g.edges());
    for w in [800.0, 1600.0] {
        let mut hz = 300.0;
        while hz < 15_000.0 {
            let k = crate::grid::column_at(&freqs, &edges, hz).expect("a column");
            let mut level = vec![-100.0f32; edges.len()];
            level[k] = -20.0;
            let mut h = SpectrographHistory::new(30);
            Feed::new(&g).push_levels(&mut h, T0, &level, LevelScale::Dbfs);
            let input = SpectrographInput {
                key: crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1)),
                history: &h,
                name: "Main".into(),
                range: Range::new(-100.0, 0.0),
                offset_db: 0.0,
                freshness: None,
                colours: Default::default(),
                lead_slots: 0.0,
            };
            let mut view = ViewState::default();
            view.spectrum.mode = SpectrumMode::Spectrograph;
            view.spectrum.spectrograph.cursor_at_s = ago(&h, 0.0);
            let scene = |v: &ViewState| {
                spectrograph_scene(
                    &[],
                    &Status::default(),
                    Ok(&input),
                    v,
                    &Theme::dark(),
                    Viewport::new(w, 500.0),
                )
            };
            let xm = scene(&view).x_axis.mapping;
            let (a, b) = (xm.to_px(edges[k].0), xm.to_px(edges[k].1));
            let near = xm.to_px(hz).round();
            let mut at: Vec<f32> = (a.ceil() as i32..b.ceil() as i32)
                .map(|x| x as f32)
                .collect();
            // A row narrower than a pixel: the pixel over it.
            if b - a < 1.0 {
                at.push(near);
            }
            for x in at {
                view.cursor_hz = Some(xm.from_px(x));
                let lines = scene(&view).cursor.expect("cursor").lines;
                assert!(
                    lines[1].contains("−20.0 dBFS"),
                    "{w} px, {hz:.1} Hz, pointer at {x}: {}",
                    lines[1]
                );
            }
            hz *= 1.0613;
        }
    }
}
