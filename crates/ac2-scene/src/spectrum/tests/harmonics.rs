use super::*;
use crate::canvas::tests::intersects;
use crate::plate::PlateKind;
use crate::spectrum::harmonics::{fit_note, rows};
use crate::spectrum::peaks::Peak;
use ac2_proto::frame::{
    HARMONIC_DB_MIN, HarmonicLevel, HarmonicReading, HarmonicUnreadable, SpecHarmonics,
    ThdnReading, ThdnUnreadable, Unsteady,
};
use ac2_proto::model::FreqRange;
use ac2_proto::units::Db;

const BAND: FreqRange = FreqRange {
    lo_hz: Hz(20.0),
    hi_hz: Hz(20_000.0),
};

fn thdn(ratio: f64, f_fit: f64, close_in: f64) -> ThdnReading {
    ThdnReading::Read {
        ratio: Db(ratio),
        f_fit: Hz(f_fit),
        f_fit_sigma: Hz(1e-6),
        close_in,
    }
}

fn harmonic(order: u8, level: f64, floor: f64, resolved: bool) -> HarmonicLevel {
    HarmonicLevel {
        order,
        level: Db(level),
        floor: Db(floor),
        resolved,
        other_tone: false,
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
        band: BAND,
        reading: HarmonicReading::Read {
            fundamental: -12.3,
            harmonics: orders(),
            thd: Some(Db(-95.1)),
            thd_bound: Some(Db(-94.9)),
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: thdn(-88.0, 999.0234375, 0.01),
    }
}

fn unreadable(reason: HarmonicUnreadable) -> SpecHarmonics {
    SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: false,
        band: BAND,
        reading: HarmonicReading::Unreadable { reason },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: ThdnReading::Unreadable {
            reason: ThdnUnreadable::NoSine,
        },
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
    // A tone-level curve whose columns hold the read tones, as the daemon draws them.
    t.quantity = Quantity::Tone;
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
         THD  −95.1 dB · 0.00176 %  (20 Hz–20 kHz)\n\
         THD+N  −88.0 dB · 0.00398 %  (20 Hz–20 kHz)"
    );
}

#[test]
fn a_calibrated_fundamental_reads_in_db_spl() {
    let rows = text(&on_bin(), LevelScale::DbSpl);
    assert_eq!(rows.lines().nth(1), Some("H1  −12.3 dB SPL"));
}

/// THD+N stands apart from the harmonics: each reason it has no figure is its own row,
/// a moving or foreign sine named where the fit found it; a residual mostly beside the
/// sine says so.
#[test]
fn thd_n_says_why_it_has_no_figure() {
    let with = |thd_n: ThdnReading| {
        let mut h = on_bin();
        h.f0 = Hz(1000.0);
        h.thd_n = thd_n;
        rows(&h, LevelScale::Dbfs, 24_000.0)
            .last()
            .cloned()
            .expect("a THD+N row")
    };
    let not = |reason| {
        let r = with(ThdnReading::Unreadable { reason });
        assert!(r.absent, "{}", r.text);
        r.text
    };
    let moving = |why| ThdnUnreadable::NotSteady {
        f_fit: Hz(1000.4),
        why,
    };
    for (reason, text) in [
        (
            moving(Unsteady::FrequencyMoving),
            "THD+N  — · sine at 1000.40 Hz · frequency moving",
        ),
        (
            moving(Unsteady::LevelMoving),
            "THD+N  — · sine at 1000.40 Hz · level moving",
        ),
        (
            moving(Unsteady::Sweeping),
            "THD+N  — · sine at 1000.40 Hz · sweeping",
        ),
        (
            ThdnUnreadable::OffNominal { f_fit: Hz(1000.4) },
            "THD+N  — · sine at 1000.40 Hz · not the generator's 1000 Hz",
        ),
        (ThdnUnreadable::Settling, "THD+N  — · settling"),
        (
            ThdnUnreadable::NoSine,
            "THD+N  — · no 1000 Hz sine on this input",
        ),
        (
            ThdnUnreadable::TooFewCycles,
            "THD+N  — · fundamental too low for this FFT length",
        ),
    ] {
        assert_eq!(not(reason), text);
    }
    let mut h = on_bin();
    h.f0 = Hz(25_000.0);
    h.thd_n = ThdnReading::Unreadable {
        reason: ThdnUnreadable::OutOfBand,
    };
    assert_eq!(
        rows(&h, LevelScale::Dbfs, 48_000.0)
            .last()
            .map(|r| r.text.as_str()),
        Some("THD+N  — · sine outside 20 Hz–20 kHz")
    );
    // Inside the band, out of reach only for the image beyond fs/2.
    let mut h = on_bin();
    h.f0 = Hz(15_999.0);
    h.band.hi_hz = Hz(16_000.0);
    h.thd_n = ThdnReading::Unreadable {
        reason: ThdnUnreadable::OutOfBand,
    };
    assert_eq!(
        rows(&h, LevelScale::Dbfs, 16_000.0)
            .last()
            .map(|r| r.text.as_str()),
        Some("THD+N  — · sine too near half the sample rate")
    );
    let r = with(thdn(-70.0, 1000.0, 0.8));
    assert_eq!(
        r.text,
        "THD+N  −70.0 dB · 0.0316 %  (20 Hz–20 kHz) · mostly beside the sine"
    );
    assert!(!r.absent);
}

/// The band is the real one: at 32 kHz it ends at fs/2, on both rows.
#[test]
fn the_band_follows_the_sample_rate() {
    let mut h = on_bin();
    h.band.hi_hz = Hz(16_000.0);
    let t = text(&h, LevelScale::Dbfs);
    let last: Vec<&str> = t.lines().rev().take(2).collect();
    assert_eq!(
        last,
        [
            "THD+N  −88.0 dB · 0.00398 %  (20 Hz–16 kHz)",
            "THD  −95.1 dB · 0.00176 %  (20 Hz–16 kHz)"
        ]
    );
}

/// The hover names where the fit found the sine; its offset from the generator's only
/// beyond three times the fit's own spread; and the residual's share beside the sine.
#[test]
fn the_hover_tells_the_fit() {
    let mut h = on_bin();
    h.f0 = Hz(1000.0);
    h.thd_n = thdn(-88.0, 1000.0 + 2e-6, 0.034);
    assert_eq!(
        fit_note(&h).as_deref(),
        Some("sine fitted at 1000.0000 Hz · 3 % of the residual beside the sine")
    );
    h.thd_n = thdn(-88.0, 1000.0123, 0.034);
    assert_eq!(
        fit_note(&h).as_deref(),
        Some(
            "sine fitted at 1000.0123 Hz · +12.3 ppm from 1000 Hz · 3 % of the residual \
             beside the sine"
        )
    );
    h.thd_n = ThdnReading::Unreadable {
        reason: ThdnUnreadable::OffNominal { f_fit: Hz(1000.4) },
    };
    assert_eq!(
        fit_note(&h).as_deref(),
        Some("sine fitted at 1000.4000 Hz · +400.0 ppm from 1000 Hz")
    );
    // An offset that would print as no ppm at all is not told, however small the spread.
    h.thd_n = ThdnReading::Read {
        ratio: Db(-88.0),
        f_fit: Hz(1000.0 + 1e-7),
        f_fit_sigma: Hz(0.0),
        close_in: 0.034,
    };
    assert_eq!(
        fit_note(&h).as_deref(),
        Some("sine fitted at 1000.0000 Hz · 3 % of the residual beside the sine")
    );
    h.thd_n = ThdnReading::Unreadable {
        reason: ThdnUnreadable::Settling,
    };
    assert_eq!(fit_note(&h), None);
}

/// Harmonics still settling keep their rows, dim; THD+N reads on its own.
#[test]
fn settling_harmonics_keep_their_rows() {
    let mut h = on_bin();
    h.reading = HarmonicReading::Settling;
    let r = rows(&h, LevelScale::Dbfs, 24_000.0);
    assert_eq!(r.len(), rows(&on_bin(), LevelScale::Dbfs, 24_000.0).len());
    assert_eq!(r[0].text, "sine 999.02 Hz · settling");
    let thd = &r[r.len() - 2];
    assert_eq!((thd.text.as_str(), thd.absent), ("THD  — · settling", true));
    assert_eq!(
        r[r.len() - 1].text,
        "THD+N  −88.0 dB · 0.00398 %  (20 Hz–20 kHz)"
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
        *thd_bound = Some(Db(-112.3));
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
         THD  < −112.3 dB  (20 Hz–20 kHz)\n\
         THD+N  −88.0 dB · 0.00398 %  (20 Hz–20 kHz)"
    );
    // With no harmonic in the band there is nothing to bound.
    if let HarmonicReading::Read { thd_bound, .. } = &mut h.reading {
        *thd_bound = None;
    }
    let r = rows(&h, LevelScale::Dbfs, 24_000.0);
    let thd = &r[r.len() - 2];
    assert_eq!(
        (thd.text.as_str(), thd.absent),
        ("THD  — · no harmonic in band", true)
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
/// such row is a limit at what a sample resolves, as a sweep's and level steps' are.
#[test]
fn digital_silence_reads_as_a_limit_never_as_minus_400() {
    let h = SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: true,
        band: BAND,
        reading: HarmonicReading::Read {
            fundamental: -6.0,
            harmonics: vec![harmonic(2, HARMONIC_DB_MIN, HARMONIC_DB_MIN, false)],
            thd: None,
            thd_bound: Some(Db(HARMONIC_DB_MIN)),
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: thdn(HARMONIC_DB_MIN, 1000.0, 0.0),
    };
    assert_eq!(
        text(&h, LevelScale::Dbfs),
        "sine 1000 Hz · on bin\n\
         H1  −6.0 dBFS\n\
         H2  < −144.4 dB\n\
         THD  < −144.4 dB  (20 Hz–20 kHz)\n\
         THD+N  < −144.4 dB  (20 Hz–20 kHz)"
    );
}

/// Another tone at the second harmonic: that row, THD and THD+N say so without a figure and
/// keep their places, and the harmonic is not marked. One beyond the band leaves THD its text.
#[test]
fn another_tone_at_a_harmonic_leaves_its_row_and_the_sums_without_a_figure() {
    let mut h = on_bin();
    let marks = |h: &SpecHarmonics| {
        scene_of(Some(h), &view(PlotChrome::Full)).harmonics[0]
            .marks
            .len()
    };
    let (before, marked) = (text(&h, LevelScale::Dbfs), marks(&h));
    let HarmonicReading::Read {
        harmonics,
        thd,
        thd_bound,
        ..
    } = &mut h.reading
    else {
        unreachable!("read");
    };
    harmonics[0] = HarmonicLevel {
        other_tone: true,
        ..harmonic(2, -6.1, -120.0, false)
    };
    (*thd, *thd_bound) = (None, None);
    h.thd_n = ThdnReading::Unreadable {
        reason: ThdnUnreadable::OtherTone,
    };
    let after = text(&h, LevelScale::Dbfs);
    assert_eq!(after.lines().count(), before.lines().count());
    assert!(!after.contains("6.1"), "{after}");
    let l: Vec<&str> = after.lines().collect();
    assert_eq!(l[2], "H2  — · another tone here, or drift");
    let sums = "— · another tone at a harmonic, or drift";
    assert_eq!(
        l[l.len() - 2..],
        [format!("THD  {sums}"), format!("THD+N  {sums}")]
    );
    assert_eq!(marks(&h), marked - 1);

    let mut sine = unreadable(HarmonicUnreadable::OtherTone);
    sine.thd_n = h.thd_n;
    let t = text(&sine, LevelScale::Dbfs);
    assert!(t.ends_with("THD+N  — · another tone here, or drift"), "{t}");
}

/// A sine that is not read keeps every row a reading of it has, each without a value and
/// marked absent (drawn dim): the plate is the same height read or not.
#[test]
fn an_unreadable_sine_says_why_and_keeps_its_rows() {
    let why = |r| text(&unreadable(r), LevelScale::Dbfs);
    let empty = "H1  —\nH2  —\nH3  —\nH4  —\nH5  —\nH6  —\nH7  —\nH8  —\nH9  —\nH10  —\n\
                 THD  —\nTHD+N  — · no 1000 Hz sine on this input";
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
            "not read: no sine on this input",
        ),
        (
            HarmonicUnreadable::OtherTone,
            "not read: another tone here, or the sine drifts",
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
        [
            "H1  —",
            "H2  —",
            "H3  —",
            "THD  —",
            "THD+N  — · no 1000 Hz sine on this input"
        ]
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
    for (m, (hz, level)) in marks.iter().zip([(1, -12.3), (2, -108.7), (3, -113.5)]) {
        // On the line at the harmonic's own frequency: its column is drawn there.
        let hz = 999.0234375 * f64::from(hz);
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
        column: crate::grid::nearest_column(&f, 1000.0).expect("a column"),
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
        .find(|l| l.text == "THD  −95.1 dB · 0.00176 %  (20 Hz–20 kHz)")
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
