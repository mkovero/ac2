use super::*;
use crate::canvas::tests::intersects;
use crate::plate::PlateKind;
use crate::spectrum::harmonics::{RATIO_DB_MIN, rows};
use crate::spectrum::peaks::Peak;
use ac2_proto::frame::{
    HARMONIC_DB_MIN, HarmonicLevel, HarmonicReading, HarmonicUnreadable, SpecHarmonics,
};
use ac2_proto::units::Db;

fn harmonic(order: u8, level: f64, floor: f64, resolved: bool) -> HarmonicLevel {
    HarmonicLevel {
        order,
        level: Db(level),
        floor: Db(floor),
        resolved,
    }
}

/// H2 and H3 stand out of the floor, H4…H10 do not; their floors fall from −118 dB.
fn orders() -> Vec<HarmonicLevel> {
    let mut h = vec![
        harmonic(2, -96.4, -120.0, true),
        harmonic(3, -101.2, -119.0, true),
    ];
    h.extend((4..=10).map(|k| {
        let floor = -118.0 - f64::from(k - 4);
        harmonic(k, floor, floor, false)
    }));
    h
}

/// A sine on a bin of a 65 536-point FFT at 48 kHz, read cleanly.
fn on_bin() -> SpecHarmonics {
    SpecHarmonics {
        f0: Hz(999.0234375),
        on_bin: true,
        reading: HarmonicReading::Read {
            fundamental: -12.3,
            harmonics: orders(),
            thd: Some(Db(-95.1)),
            thd_bound: Db(-94.9),
            thd_n: Db(-88.0),
            leakage: None,
        },
    }
}

fn unreadable(reason: HarmonicUnreadable) -> SpecHarmonics {
    SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: false,
        reading: HarmonicReading::Unreadable { reason },
    }
}

fn text(h: &SpecHarmonics, scale: LevelScale) -> String {
    rows(h, scale, 24_000.0)
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn view(chrome: PlotChrome) -> ViewState {
    ViewState {
        spectrum: SpectrumView {
            level: Range::new(-140.0, 0.0),
            ..SpectrumView::default()
        },
        chrome,
        ..ViewState::default()
    }
}

/// A curve with the sine at 1 kHz and harmonics at 2 and 3.16 kHz columns.
fn levels(f: &[f64]) -> Vec<f32> {
    f.iter()
        .map(|hz| match *hz {
            x if (x - 1000.0).abs() < 1.0 => -12.3,
            x if (x - 1995.26).abs() < 1.0 => -108.7,
            x if (x - 3162.28).abs() < 1.0 => -113.5,
            _ => -130.0,
        })
        .collect()
}

fn scene_of(h: Option<&SpecHarmonics>, v: &ViewState) -> SpectrumScene {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = levels(&f);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.harmonics = h;
    spectrum_scene(&[t], &Status::default(), v, &Theme::dark(), SIZE)
}

#[test]
fn a_sine_on_a_bin_reads_its_harmonics_thd_and_thd_n() {
    assert_eq!(
        text(&on_bin(), LevelScale::Dbfs),
        "sine 999.02 Hz · on bin\n\
         H1  −12.3 dBFS\n\
         H2  −96.4 dB\n\
         H3  −101.2 dB\n\
         H4  < −118.0 dB\n\
         H5  < −119.0 dB\n\
         H6  < −120.0 dB\n\
         H7  < −121.0 dB\n\
         H8  < −122.0 dB\n\
         H9  < −123.0 dB\n\
         H10  < −124.0 dB\n\
         THD  −95.1 dB · 0.00176 %\n\
         THD+N  −88.0 dB · 0.00398 %"
    );
}

#[test]
fn a_calibrated_fundamental_reads_in_db_spl() {
    let rows = text(&on_bin(), LevelScale::DbSpl);
    assert_eq!(rows.lines().nth(1), Some("H1  −12.3 dB SPL"));
}

/// Between bins the window's own leakage is in THD+N: within 10 dB of it the row is a
/// limit and names the window, never a figure of the device.
#[test]
fn thd_n_between_bins_is_a_limit_while_leakage_is_in_it() {
    let between = |thd_n: f64, leakage: f64| {
        let mut h = on_bin();
        h.f0 = Hz(1000.0);
        h.on_bin = false;
        if let HarmonicReading::Read {
            thd_n: n,
            leakage: l,
            ..
        } = &mut h.reading
        {
            *n = Db(thd_n);
            *l = Some(Db(leakage));
        }
        text(&h, LevelScale::Dbfs)
    };
    assert_eq!(
        between(-31.0, -31.2),
        "sine 1000 Hz · between bins\n\
         H1  −12.3 dBFS\n\
         H2  −96.4 dB\n\
         H3  −101.2 dB\n\
         H4  < −118.0 dB\n\
         H5  < −119.0 dB\n\
         H6  < −120.0 dB\n\
         H7  < −121.0 dB\n\
         H8  < −122.0 dB\n\
         H9  < −123.0 dB\n\
         H10  < −124.0 dB\n\
         THD  −95.1 dB · 0.00176 %\n\
         THD+N  < −31.0 dB · window leakage (sine between bins)"
    );
    // A window whose leakage lies far under the noise leaves the figure the device's.
    assert_eq!(
        between(-88.0, -110.0).lines().last(),
        Some("THD+N  −88.0 dB · 0.00398 %")
    );
    assert_eq!(
        between(-88.0, -78.0).lines().last(),
        Some("THD+N  < −88.0 dB · window leakage (sine between bins)")
    );
}

#[test]
fn no_resolved_harmonic_leaves_thd_a_limit() {
    let mut h = on_bin();
    if let HarmonicReading::Read {
        harmonics,
        thd,
        thd_bound,
        ..
    } = &mut h.reading
    {
        *harmonics = (2..=10)
            .map(|k| harmonic(k, -121.0 - f64::from(k), -121.0 - f64::from(k), false))
            .collect();
        *thd = None;
        *thd_bound = Db(-112.3);
    }
    assert_eq!(
        text(&h, LevelScale::Dbfs),
        "sine 999.02 Hz · on bin\n\
         H1  −12.3 dBFS\n\
         H2  < −123.0 dB\n\
         H3  < −124.0 dB\n\
         H4  < −125.0 dB\n\
         H5  < −126.0 dB\n\
         H6  < −127.0 dB\n\
         H7  < −128.0 dB\n\
         H8  < −129.0 dB\n\
         H9  < −130.0 dB\n\
         H10  < −131.0 dB\n\
         THD  < −112.3 dB\n\
         THD+N  −88.0 dB · 0.00398 %"
    );
}

/// Every order keeps its own row whether it is resolved or not, so a harmonic crossing its
/// floor changes a value and never the number or the order of the rows; an unresolved one
/// reads below the larger of its level and its floor.
#[test]
fn every_order_keeps_its_row_resolved_or_not() {
    let mut h = on_bin();
    if let HarmonicReading::Read { harmonics, .. } = &mut h.reading {
        *harmonics = vec![
            harmonic(2, -96.4, -120.0, true),
            harmonic(3, -117.0, -119.0, false),
            harmonic(4, -90.0, -119.5, true),
            harmonic(5, -121.0, -121.0, false),
            harmonic(6, -122.0, -122.0, false),
        ];
    }
    let before = text(&h, LevelScale::Dbfs);
    assert_eq!(
        before.lines().skip(2).take(5).collect::<Vec<_>>(),
        [
            "H2  −96.4 dB",
            "H3  < −117.0 dB",
            "H4  −90.0 dB",
            "H5  < −121.0 dB",
            "H6  < −122.0 dB"
        ]
    );
    // H3 rises over its floor, H4 sinks under it: the same rows, other values.
    if let HarmonicReading::Read { harmonics, .. } = &mut h.reading {
        harmonics[1] = harmonic(3, -110.0, -119.0, true);
        harmonics[2] = harmonic(4, -125.0, -119.5, false);
    }
    let after = text(&h, LevelScale::Dbfs);
    assert_eq!(after.lines().count(), before.lines().count());
    assert_eq!(
        after.lines().skip(3).take(2).collect::<Vec<_>>(),
        ["H3  −110.0 dB", "H4  < −119.5 dB"]
    );
}

/// A ratio at the wire's lowest value is a power of exactly zero, not a reading: every
/// such row is a limit at the lowest ratio the plate writes.
#[test]
fn digital_silence_reads_as_a_limit_never_as_minus_400() {
    let h = SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: true,
        reading: HarmonicReading::Read {
            fundamental: -6.0,
            harmonics: vec![harmonic(2, HARMONIC_DB_MIN, HARMONIC_DB_MIN, false)],
            thd: None,
            thd_bound: Db(HARMONIC_DB_MIN),
            thd_n: Db(HARMONIC_DB_MIN),
            leakage: None,
        },
    };
    assert_eq!(RATIO_DB_MIN, -200.0);
    assert_eq!(
        text(&h, LevelScale::Dbfs),
        "sine 1000 Hz · on bin\n\
         H1  −6.0 dBFS\n\
         H2  < −200.0 dB\n\
         THD  < −200.0 dB\n\
         THD+N  < −200.0 dB"
    );
}

/// A sine that is not read keeps every row a reading of it has, each without a value and
/// marked absent (drawn dim): the plate is the same height read or not.
#[test]
fn an_unreadable_sine_says_why_and_keeps_its_rows() {
    let why = |r| text(&unreadable(r), LevelScale::Dbfs);
    let empty = "H1  —\nH2  —\nH3  —\nH4  —\nH5  —\nH6  —\nH7  —\nH8  —\nH9  —\nH10  —\n\
                 THD  —\nTHD+N  —";
    for (reason, text) in [
        (
            HarmonicUnreadable::RectangularOffBin,
            "not read: a rectangular window needs the sine on a bin",
        ),
        (
            HarmonicUnreadable::TooLow,
            "not read: the sine is too low for this FFT length",
        ),
        (
            HarmonicUnreadable::OutOfBand,
            "not read: the sine is above this spectrum's range",
        ),
        (
            HarmonicUnreadable::NoFundamental,
            "not read: no sine in this input",
        ),
    ] {
        assert_eq!(why(reason), format!("sine 1000 Hz · {text}\n{empty}"));
    }
    let read = rows(&on_bin(), LevelScale::Dbfs, 24_000.0);
    let not = rows(
        &unreadable(HarmonicUnreadable::NoFundamental),
        LevelScale::Dbfs,
        24_000.0,
    );
    assert_eq!(read.len(), not.len());
    assert!(read.iter().all(|r| !r.absent));
    // The sine's own line is a statement, not a missing value.
    assert!(!not[0].absent && not[1..].iter().all(|r| r.absent));
    // Only the harmonics the spectrum reaches have a row, as in a reading.
    let low = rows(
        &unreadable(HarmonicUnreadable::TooLow),
        LevelScale::Dbfs,
        3500.0,
    );
    let texts: Vec<&str> = low.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        texts[1..],
        ["H1  —", "H2  —", "H3  —", "THD  —", "THD+N  —"]
    );
}

#[test]
fn without_a_sine_there_is_no_plate() {
    let s = scene_of(None, &view(PlotChrome::Full));
    assert!(s.harmonics.is_empty());
    assert_eq!(s.harmonic_list, None);
    assert_eq!(s.harmonics_box, None);
    assert!(s.plates().iter().all(|b| b.kind != PlateKind::Harmonics));
}

/// The plate stands in the plot's bottom-left corner, clear of the legend and of every
/// mark it names (harmonics lie to the right of the fundamental); the fundamental and each
/// resolved harmonic are marked on the curve in their order's colour, the unresolved ones
/// are not.
#[test]
fn the_plate_stands_bottom_left_and_resolved_harmonics_are_marked() {
    let h = on_bin();
    let s = scene_of(Some(&h), &view(PlotChrome::Full));
    assert_eq!(
        s.harmonic_list.as_deref(),
        Some(text(&h, LevelScale::Dbfs).as_str())
    );
    let b = s.harmonics_box.expect("the harmonics plate");
    assert_eq!(b.kind, PlateKind::Harmonics);
    assert_eq!(b.area, s.plot);
    assert_eq!(b.rect.x, s.plot.x + crate::legend::INSET);
    assert_eq!(b.rect.bottom(), s.plot.bottom() - crate::legend::INSET);
    let legend = s.legend_box.as_ref().expect("legend").plate;
    assert!(!intersects(b.rect, legend.rect));
    for m in &s.harmonics[0].marks {
        assert!(m.at[0] > b.rect.right(), "{m:?} under {:?}", b.rect);
    }
    assert_eq!(
        s.plates().iter().map(|b| b.kind).collect::<Vec<_>>(),
        [PlateKind::Legend, PlateKind::Harmonics]
    );
    let theme = Theme::dark();
    let labels = &s.scene.layers[2].labels;
    let marks = &s.harmonics[0].marks;
    assert_eq!(
        marks.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
        ["H1", "H2", "H3"]
    );
    let (xm, ym) = (s.x_axis.mapping, s.y_axis.mapping);
    for (m, (hz, level)) in
        marks
            .iter()
            .zip([(1000.0, -12.3), (1995.26, -108.7), (3162.28, -113.5)])
    {
        assert!((m.at[0] - xm.to_px(hz)).abs() < 0.5, "{m:?}");
        assert!((m.at[1] - ym.to_px(level)).abs() < 0.5, "{m:?}");
        let color = crate::distortion::order_color(&theme, m.order);
        // Its name over the mark, and its row on the plate, in the order's colour.
        let named: Vec<_> = labels
            .iter()
            .filter(|l| l.text.starts_with(&format!("{}  ", m.label)) || l.text == m.label)
            .collect();
        assert_eq!(named.len(), 2, "{}", m.label);
        assert!(named.iter().all(|l| l.color == color));
    }
}

/// Traces only (T) hides the marks and the plate, as it hides the peaks'.
#[test]
fn traces_only_hides_the_plate_and_the_marks() {
    let h = on_bin();
    let s = scene_of(Some(&h), &view(PlotChrome::Bare));
    assert_eq!(s.harmonic_list, None);
    assert_eq!(s.harmonics_box, None);
    assert!(s.harmonics[0].marks.is_empty());
    assert!(s.scene.layers[2].labels.iter().all(|l| l.text != "H1"));
}

/// The cursor's values and the peak list on the right leave it where it is; the window
/// labels of a multi-resolution spectrum along the plot's foot stay readable under it.
#[test]
fn the_plate_stays_clear_of_the_other_plates_and_the_window_labels() {
    let h = on_bin();
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = levels(&f);
    let peaks = [Peak {
        freq_hz: 1000.0,
        level: -12.3,
    }];
    let bands = crate::stitch::tests::bands_96k();
    let scene = |size: Viewport, multi: bool| {
        let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
        t.harmonics = Some(&h);
        t.tracked = Some(crate::spectrum::peaks::Tracked {
            max: &peaks,
            min: &[],
        });
        t.bands = multi.then_some(&bands);
        let mut v = view(PlotChrome::Full);
        v.cursor_hz = Some(1000.0);
        spectrum_scene(&[t], &Status::default(), &v, &Theme::dark(), size)
    };
    let clear = |s: &SpectrumScene| {
        let b = s.harmonics_box.expect("plate").rect;
        for other in s.plates().iter().filter(|p| p.kind != PlateKind::Harmonics) {
            assert!(!intersects(b, other.rect), "{:?} {b:?}", other.kind);
        }
        b
    };
    for size in [SIZE, Viewport::new(800.0, 600.0)] {
        let s = scene(size, false);
        assert!(s.readout_box.is_some() && s.peaks_box.is_some());
        let b = clear(&s);
        assert_eq!(b.x, s.plot.x + crate::legend::INSET);
        assert_eq!(b.bottom(), s.plot.bottom() - crate::legend::INSET);
    }

    let s = scene(Viewport::new(800.0, 600.0), true);
    let b = clear(&s);
    assert_eq!(b.x, s.plot.x + crate::legend::INSET);
    let font = Theme::dark().small_font_size;
    let windows: Vec<_> = s.scene.layers[0]
        .labels
        .iter()
        .filter(|l| l.text.ends_with(" ms"))
        .collect();
    assert!(!windows.is_empty());
    for l in windows {
        assert_eq!(l.pos[1], s.plot.bottom() - 3.0);
        assert!(
            b.bottom() <= l.pos[1] - 1.25 * font,
            "{b:?} over {}",
            l.text
        );
    }
}

/// A plate dragged into the bottom-left corner pushes it up; where that leaves no room
/// over it, the harmonics plate stands beside it.
#[test]
fn the_plate_goes_over_or_beside_a_plate_dragged_into_its_corner() {
    let h = on_bin();
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = levels(&f);
    let scene = |size: Viewport| {
        let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
        t.harmonics = Some(&h);
        let mut v = view(PlotChrome::Full);
        v.plates.legend.move_to(0.0, 1.0);
        spectrum_scene(&[t], &Status::default(), &v, &Theme::dark(), size)
    };
    let s = scene(Viewport::new(800.0, 600.0));
    let legend = s.legend_box.as_ref().expect("legend").plate.rect;
    let b = s.harmonics_box.expect("plate").rect;
    assert_eq!(b.x, s.plot.x + crate::legend::INSET);
    assert!(b.bottom() < legend.y, "{b:?} {legend:?}");
    assert!(b.y >= s.plot.y);

    let s = scene(Viewport::new(800.0, 260.0));
    let legend = s.legend_box.as_ref().expect("legend").plate.rect;
    let b = s.harmonics_box.expect("plate").rect;
    assert!(b.x > legend.right(), "{b:?} {legend:?}");
    assert!(b.right() <= s.plot.right());
    assert!(b.bottom() <= s.plot.bottom());
}

/// Dragged to the bottom-left at one and a half times the text size, the plate sits there; the marks
/// stay on the curve.
#[test]
fn a_dragged_plate_stays_where_it_was_dropped() {
    let h = on_bin();
    let auto = scene_of(Some(&h), &view(PlotChrome::Full));
    let mut v = view(PlotChrome::Full);
    v.plates.harmonics.move_to(0.0, 1.0);
    v.plates.harmonics.set_scale(1.5);
    let s = scene_of(Some(&h), &v);
    let b = s.harmonics_box.expect("plate");
    assert_eq!(b.scale, 1.5);
    assert_eq!(b.rect.x, s.plot.x + crate::legend::INSET);
    assert_eq!(b.rect.bottom(), s.plot.bottom() - crate::legend::INSET);
    let row = s.scene.layers[2]
        .labels
        .iter()
        .find(|l| l.text == "THD  −95.1 dB · 0.00176 %")
        .expect("row drawn");
    assert_eq!(row.size, 1.5 * Theme::dark().small_font_size);
    assert_eq!(s.harmonics[0].marks, auto.harmonics[0].marks);
}

/// Two live curves reading the sine: a block each, headed by the curve's name.
#[test]
fn two_curves_each_head_their_block() {
    let (a, b) = (on_bin(), unreadable(HarmonicUnreadable::NoFundamental));
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = levels(&f);
    let mut left = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    left.name = "Main L".into();
    left.harmonics = Some(&a);
    let mut right = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    right.key = TraceKey::Live(MeasId(2));
    right.name = "Main R".into();
    right.harmonics = Some(&b);
    // A curve without a reading (a stored one) has no block.
    let mut stored = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    stored.key = TraceKey::Live(MeasId(3));
    let s = spectrum_scene(
        &[left, stored, right],
        &Status::default(),
        &view(PlotChrome::Full),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(
        s.harmonic_list,
        Some(format!(
            "Main L\n{}\nMain R\n{}",
            text(&a, LevelScale::Dbfs),
            text(&b, LevelScale::Dbfs)
        ))
    );
    assert_eq!(s.harmonics.len(), 2);
}

/// One curve spread by a display offset is headed too, as its peak rows are.
#[test]
fn an_offset_curve_heads_its_block_with_the_offset() {
    let h = on_bin();
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = levels(&f);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.harmonics = Some(&h);
    t.offset_db = 3.0;
    let s = spectrum_scene(
        &[t],
        &Status::default(),
        &view(PlotChrome::Full),
        &Theme::dark(),
        SIZE,
    );
    let list = s.harmonic_list.expect("plate");
    assert_eq!(list.lines().next(), Some("RTA · offset +3.0 dB"));
}

#[test]
fn the_hover_hint_names_the_plate() {
    let hint = crate::plate::hint(crate::plate::PlateHover {
        kind: PlateKind::Harmonics,
        grip: false,
    });
    assert_eq!(hint, "Drag moves the harmonics · double-click resets");
}
