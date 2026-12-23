//! A smoothed narrowband spectrum: every number read off the curve is the curve as drawn,
//! and what is read from the unsmoothed spectrum instead (the generator's harmonics) is
//! marked where its level is and says that it is unsmoothed.

use super::*;
use crate::spectrum::peaks::{Peak, PeakInput, PeakTracker, find_dips, find_peaks};
use ac2_proto::frame::{HarmonicLevel, HarmonicReading, SpecHarmonics, ThdnReading};
use ac2_proto::model::FreqRange;
use ac2_proto::units::Db;

const THIRD: SmoothingFraction = SmoothingFraction::Third;

/// 400 log-spaced display columns, 20 Hz–20 kHz, one of them at 1 kHz.
fn columns() -> (Vec<f64>, Vec<(f64, f64)>) {
    let n = 400;
    let step = 1000f64.ln() / f64::from(n - 1);
    let f: Vec<f64> = (0..n).map(|i| 20.0 * (step * f64::from(i)).exp()).collect();
    let k = f
        .iter()
        .position(|x| *x >= 1000.0)
        .expect("a column past 1 kHz");
    let f: Vec<f64> = f.iter().map(|x| x * 1000.0 / f[k]).collect();
    let half = step / 2.0;
    let e = f
        .iter()
        .map(|x| (x * (-half).exp(), x * half.exp()))
        .collect();
    (f, e)
}

/// What a 1/3-octave power average makes of a −12.3 dBFS sine at 1 kHz over a −110 dBFS
/// floor: a broad hill whose top is far below the sine's own level.
fn smoothed(f: &[f64]) -> Vec<f32> {
    f.iter()
        .map(|hz| {
            let oct = (hz / 1000.0).log2();
            let hill = -34.0 - 60.0 * oct * oct;
            (10.0 * (10f64.powf(-11.0) + 10f64.powf(hill / 10.0)).log10()) as f32
        })
        .collect()
}

/// `level` with the columns holding the sine's fundamental (1 kHz, −12.3 dBFS) and its
/// second harmonic (−60 dB re it) at the levels [`sine`] reads, as the daemon draws a
/// smoothed tone curve: the floor smoothed, the tones at their reading.
fn with_tones(f: &[f64], e: &[(f64, f64)], mut level: Vec<f32>) -> Vec<f32> {
    for (hz, db) in [(1000.0, -12.3), (2000.0, -72.3)] {
        let i = crate::grid::column_at(f, e, hz).expect("a column");
        level[i] = db;
    }
    level
}

/// The generator's sine as the daemon reads it, from the unsmoothed spectrum.
fn sine() -> SpecHarmonics {
    let band = FreqRange {
        lo_hz: Hz(20.0),
        hi_hz: Hz(20_000.0),
    };
    SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: true,
        band,
        reading: HarmonicReading::Read {
            fundamental: -12.3,
            harmonics: vec![
                HarmonicLevel {
                    order: 2,
                    level: Db(-60.0),
                    floor: Db(-120.0),
                    resolved: true,
                    other_tone: false,
                },
                HarmonicLevel {
                    order: 3,
                    level: Db(-118.0),
                    floor: Db(-118.0),
                    resolved: false,
                    other_tone: false,
                },
            ],
            thd: Some(Db(-60.0)),
            thd_bound: None,
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: ThdnReading::Read {
            ratio: Db(-59.0),
            f_fit: Hz(1000.0),
            f_fit_sigma: Hz(1e-6),
            close_in: 0.0,
        },
    }
}

fn narrow<'a>(
    f: &'a [f64],
    e: &'a [(f64, f64)],
    level: &'a [f32],
    q: Quantity,
) -> SpectrumTrace<'a> {
    let mut t = rta_trace(f, e, level, LevelScale::Dbfs);
    t.quantity = q;
    t.style = SpectrumStyle::Line;
    t.name = "Spectrum 1".into();
    t.caption = "Hann window".into();
    t
}

fn view(cursor_hz: f64) -> ViewState {
    ViewState {
        spectrum: SpectrumView {
            level: Range::new(-140.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(cursor_hz),
        chrome: PlotChrome::Full,
        ..ViewState::default()
    }
}

fn tracked(f: &[f64], level: &[f32]) -> (Vec<Peak>, Vec<Peak>) {
    let input = PeakInput {
        freqs: f,
        level,
        validity: None,
        unresolved: None,
        narrow: true,
    };
    let mut max = PeakTracker::new(crate::spectrum::peaks::Extreme::Max);
    max.update(&find_peaks(&input));
    let mut min = PeakTracker::new(crate::spectrum::peaks::Extreme::Min);
    min.update(&find_dips(&input));
    (max.peaks().to_vec(), min.peaks().to_vec())
}

/// The drawn line of colour `color`: the longest solid polyline of that colour.
fn curve_of(s: &SpectrumScene, color: Color) -> Vec<[f32; 2]> {
    s.scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|p| p.stroke.color == color && p.stroke.dash.is_none())
        .max_by_key(|p| p.points.len())
        .expect("the curve")
        .points
        .clone()
}

/// The level the drawn line `points` stands at over `hz`, read back through the y axis.
fn drawn_at(s: &SpectrumScene, points: &[[f32; 2]], hz: f64) -> f64 {
    let x = s.x_axis.mapping.to_px(hz);
    let y = points
        .windows(2)
        .find_map(|w| {
            let ([x0, y0], [x1, y1]) = (w[0], w[1]);
            (x0 <= x && x <= x1 && y0.is_finite() && y1.is_finite()).then(|| {
                if x1 > x0 {
                    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
                } else {
                    y0
                }
            })
        })
        .expect("the line runs over hz");
    s.y_axis.mapping.from_px(y)
}

/// The number a reading starts with: `−34.0 dBFS (tone, 1/3 oct smoothed)` → −34.0.
fn number(text: &str) -> f64 {
    text.split_whitespace()
        .next()
        .and_then(|n| n.replace('−', "-").replace('+', "").parse().ok())
        .unwrap_or_else(|| panic!("no number in {text:?}"))
}

/// A displayed level agrees with the line when it is within its own rounding (0.05 dB) and
/// what one pixel of the line is worth on this axis.
fn agrees(said: f64, drawn: f64, s: &SpectrumScene) -> bool {
    let px_db = s.y_axis.mapping.range.span() / f64::from(s.plot.h);
    (said - drawn).abs() <= 0.05 + px_db
}

/// The cursor and its mark read the curve where it is drawn, the peak list and its marks
/// stand on it, and the axis puts a level where the line is.
#[test]
fn a_smoothed_curve_reads_where_it_is_drawn() {
    let (f, e) = columns();
    let level = smoothed(&f);
    let (max, min) = tracked(&f, &level);
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedTone(THIRD));
    t.tracked = Some(crate::spectrum::peaks::Tracked {
        max: &max,
        min: &min,
    });
    let color = t.color;
    // At column centres: between two, the cursor reads the column whose band holds it
    // while the line runs straight to the next centre, up to half a column's step apart
    // on any curve, smoothed or not.
    let at = |hz: f64| f[crate::grid::nearest_column(&f, hz).expect("a column")];
    for hz in [at(700.0), 1000.0, at(1300.0), at(5000.0)] {
        let mut v = view(hz);
        v.cursor_mark_hz = Some(1000.0);
        let s = spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &v,
            &Theme::dark(),
            SIZE,
        );
        let line = curve_of(&s, color);
        let cur = s.cursor.as_ref().expect("cursor");
        let (_, said) = &cur.rows[0];
        assert!(said.ends_with("(tone, 1/3 oct smoothed)"), "{said}");
        let drawn = drawn_at(&s, &line, hz);
        assert!(
            agrees(number(said), drawn, &s),
            "cursor at {hz} Hz says {said}, the line is at {drawn:.2}"
        );
        // The mark's Δ is the line's rise from the mark to the cursor.
        let m = s.mark.as_ref().expect("mark");
        let delta = m.lines[1].split(" · ").nth(1).map(number).expect("Δ level");
        let rise = drawn - drawn_at(&s, &line, 1000.0);
        assert!(
            agrees(delta, rise, &s),
            "Δ {} vs the line's {rise:.2}",
            m.lines[1]
        );
        let peaks = &s.peaks[0];
        assert!(!peaks.rows.is_empty(), "the hill's top is a peak");
        for r in &peaks.rows {
            let drawn = drawn_at(&s, &line, r.freq_hz);
            assert!(
                agrees(r.level, drawn, &s),
                "peak {} at {drawn:.2} on the line",
                r.text
            );
            assert!(agrees(
                number(r.text.split("  ").nth(2).unwrap_or("")),
                drawn,
                &s
            ));
            let m = r.mark.expect("marked");
            let centre = s.y_axis.mapping.from_px(m.y + m.h / 2.0);
            assert!(
                agrees(centre, drawn, &s),
                "{} marked at {centre:.2}",
                r.text
            );
        }
    }
    // The axis: a level's pixel is where the line is drawn at that level.
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &view(1000.0),
        &Theme::dark(),
        SIZE,
    );
    let line = curve_of(&s, color);
    let top = line
        .iter()
        .map(|p| p[1])
        .filter(|y| y.is_finite())
        .fold(f32::INFINITY, f32::min);
    assert!((top - s.y_axis.mapping.to_px(-34.0)).abs() < 1.0);
}

/// The sine's harmonics are measured on the unsmoothed spectrum, and a smoothed tone curve
/// draws each read tone at that level: each mark stands on the curve at the level its row
/// reads, and the block says the levels are unsmoothed.
#[test]
fn harmonic_marks_stand_on_the_curve_at_the_level_their_rows_read() {
    let (f, e) = columns();
    let level = with_tones(&f, &e, smoothed(&f));
    let h = sine();
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedTone(THIRD));
    t.harmonics = Some(&h);
    for offset in [0.0, 6.0] {
        t.offset_db = offset;
        let s = spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &view(1000.0),
            &Theme::dark(),
            SIZE,
        );
        let list = s.harmonic_list.as_deref().expect("the harmonics plate");
        assert!(
            // An offset curve's block is headed by its name, then the sine's line.
            list.lines()
                .find(|l| l.starts_with("sine "))
                .is_some_and(|l| l.ends_with("levels unsmoothed")),
            "{list}"
        );
        let marks = &s.harmonics[0].marks;
        assert_eq!(
            marks.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            ["H1", "H2"]
        );
        let ym = s.y_axis.mapping;
        // H1 reads −12.3 dBFS, H2 −60 dB re H1: −72.3 dBFS; both moved by the offset as
        // the curve is.
        for (m, level) in marks.iter().zip([-12.3, -72.3]) {
            let at = ym.from_px(m.at[1]);
            assert!(
                (at - (level + offset)).abs() < 0.05,
                "{} marked at {at:.2}, reads {level}",
                m.label
            );
            assert!((m.at[0] - s.x_axis.mapping.to_px(m.freq_hz)).abs() < 0.5);
        }
    }
}

/// A harmonic above the shown level range, the smoothed curve in view, is listed and not
/// marked, as a peak zoomed off the plot is; one in range is still marked at its level.
#[test]
fn a_harmonic_above_the_view_is_listed_not_marked() {
    let (f, e) = columns();
    let level = with_tones(&f, &e, smoothed(&f));
    let h = sine();
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedTone(THIRD));
    t.harmonics = Some(&h);
    let mut v = view(1000.0);
    v.spectrum.level = Range::new(-100.0, -20.0);
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &v,
        &Theme::dark(),
        SIZE,
    );
    let marks = &s.harmonics[0].marks;
    assert_eq!(
        marks.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
        ["H2"]
    );
    assert!((s.y_axis.mapping.from_px(marks[0].at[1]) - -72.3).abs() < 0.05);
    let list = s.harmonic_list.as_deref().expect("the harmonics plate");
    assert!(list.lines().any(|l| l == "H1  −12.3 dBFS"), "{list}");
}

/// Without levels on the plate (settling, not read) there is nothing unsmoothed to say.
#[test]
fn a_plate_without_levels_says_nothing_of_smoothing() {
    let (f, e) = columns();
    let level = smoothed(&f);
    let mut h = sine();
    h.reading = HarmonicReading::Settling;
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedTone(THIRD));
    t.harmonics = Some(&h);
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &view(1000.0),
        &Theme::dark(),
        SIZE,
    );
    let list = s.harmonic_list.as_deref().expect("the harmonics plate");
    assert!(list.starts_with("sine 1000 Hz · settling\n"), "{list}");
    assert!(!list.contains("unsmoothed"), "{list}");
    assert!(s.harmonics[0].marks.is_empty());
}

/// Unsmoothed, the column under a harmonic is that harmonic: its mark stays on the curve
/// and the block says nothing of smoothing.
#[test]
fn unsmoothed_harmonic_marks_stay_on_the_curve() {
    let (f, e) = columns();
    let level: Vec<f32> = f
        .iter()
        .map(|hz| {
            if (hz - 1000.0).abs() < 1e-6 {
                -12.3
            } else {
                -110.0
            }
        })
        .collect();
    let h = sine();
    let mut t = narrow(&f, &e, &level, Quantity::Tone);
    t.harmonics = Some(&h);
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &view(1000.0),
        &Theme::dark(),
        SIZE,
    );
    let list = s.harmonic_list.as_deref().expect("the harmonics plate");
    assert!(!list.contains("unsmoothed"), "{list}");
    let ym = s.y_axis.mapping;
    let marks = &s.harmonics[0].marks;
    assert!((ym.from_px(marks[0].at[1]) - -12.3).abs() < 0.05);
    assert!(
        (ym.from_px(marks[1].at[1]) - -110.0).abs() < 0.05,
        "on the curve"
    );
}

/// A stored trace smoothed 1/6 octave over a live one smoothed 1/3: each cursor row reads
/// its own curve where that curve is drawn.
#[test]
fn compared_curves_of_other_smoothings_each_read_their_own_line() {
    let (f, e) = columns();
    let live = smoothed(&f);
    // Narrower: a sixth of an octave spreads the sine half as far.
    let stored: Vec<f32> = f
        .iter()
        .map(|hz| {
            let oct = (hz / 1000.0).log2();
            let hill = -31.0 - 240.0 * oct * oct;
            (10.0 * (10f64.powf(-11.0) + 10f64.powf(hill / 10.0)).log10()) as f32
        })
        .collect();
    let a = narrow(&f, &e, &live, Quantity::SmoothedTone(THIRD));
    let mut b = narrow(
        &f,
        &e,
        &stored,
        Quantity::SmoothedTone(SmoothingFraction::Sixth),
    );
    b.key = TraceKey::Stored(ac2_proto::units::TraceId(4));
    b.name = "stored".into();
    b.color = Theme::dark().trace_color(3);
    b.compared = true;
    b.layer = 1;
    b.offset_db = -3.0;
    let at = |hz: f64| f[crate::grid::nearest_column(&f, hz).expect("a column")];
    for hz in [at(800.0), 1000.0, at(1150.0)] {
        let s = spectrum_scene(
            &[a.clone(), b.clone()],
            &Status::default(),
            &view(hz),
            &Theme::dark(),
            SIZE,
        );
        let cur = s.cursor.as_ref().expect("cursor");
        for (t, (name, said)) in [&a, &b].into_iter().zip(&cur.rows) {
            let drawn = drawn_at(&s, &curve_of(&s, t.color), hz);
            assert!(
                agrees(number(said), drawn, &s),
                "{name} at {hz} Hz says {said}, its line is at {drawn:.2}"
            );
        }
    }
}

/// Curves of one pane at different smoothings each say theirs in the legend; at one
/// smoothing none does (the pane's title says it).
#[test]
fn a_pane_of_curves_at_different_smoothings_names_each() {
    let (f, e) = columns();
    let level = vec![-60.0f32; f.len()];
    let lead = narrow(
        &f,
        &e,
        &level,
        Quantity::SmoothedTone(SmoothingFraction::Sixth),
    );
    let mut cmp = narrow(&f, &e, &level, Quantity::Tone);
    cmp.name = "Limiter R".into();
    cmp.compared = true;
    let s = spectrum_scene(
        &[lead.clone(), cmp.clone()],
        &Status::default(),
        &view(1000.0),
        &Theme::dark(),
        SIZE,
    );
    let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(
        texts,
        ["Spectrum 1 · 1/6 oct", "Limiter R · cmp · unsmoothed"]
    );
    cmp.quantity = lead.quantity;
    let s = spectrum_scene(
        &[lead, cmp],
        &Status::default(),
        &view(1000.0),
        &Theme::dark(),
        SIZE,
    );
    // At one smoothing each still names it: a narrow pane's axis may not.
    let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["Spectrum 1 · 1/6 oct", "Limiter R · cmp · 1/6 oct"]);
}

/// With the sine read, all but its tones is smoothed: the axis and the readings away from
/// the tones say both, a reading on a tone says the tone is unsmoothed, the legend row
/// names the smoothing and what it leaves out.
#[test]
fn a_curve_with_its_tones_kept_out_says_generators_tones_unsmoothed_rest_smoothed() {
    let (f, e) = columns();
    let level = with_tones(&f, &e, vec![-110.0; f.len()]);
    let h = sine();
    let (max, min) = tracked(&f, &level);
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedFloor(THIRD));
    t.harmonics = Some(&h);
    t.bin_hz = Some(5.859375);
    t.tracked = Some(crate::spectrum::peaks::Tracked {
        max: &max,
        min: &min,
    });
    let scene = |traces: &[SpectrumTrace<'_>], hz: f64| {
        spectrum_scene(traces, &Status::default(), &view(hz), &Theme::dark(), SIZE)
    };
    let said = |s: &SpectrumScene| s.cursor.as_ref().expect("cursor").rows[0].1.clone();
    let on = scene(std::slice::from_ref(&t), 1000.0);
    assert_eq!(
        on.unit,
        "dBFS per 5.86 Hz bin (generator's tones unsmoothed, rest 1/3 oct smoothed)"
    );
    assert_eq!(
        on.legend[0].text,
        "Spectrum 1 · 1/3 oct, generator's tones unsmoothed"
    );
    assert_eq!(said(&on), "−12.3 dBFS (generator's tone, unsmoothed)");
    assert_eq!(
        on.peaks[0].rows[0].text,
        "1  1.00 kHz  −12.3 dBFS (generator's tone, unsmoothed)"
    );
    let off = scene(std::slice::from_ref(&t), 300.0);
    assert_eq!(
        said(&off),
        "−110.0 dBFS (generator's tones unsmoothed, rest 1/3 oct smoothed)"
    );
    // Beside a curve at the same smoothing without a sine, the axis is one unit and says
    // what holds of both; each row says its own.
    let plain = smoothed(&f);
    let mut other = narrow(&f, &e, &plain, Quantity::SmoothedTone(THIRD));
    other.name = "Spectrum 2".into();
    other.bin_hz = t.bin_hz;
    for pair in [[t.clone(), other.clone()], [other, t]] {
        let s = scene(&pair, 300.0);
        assert_eq!(s.unit, "dBFS per 5.86 Hz bin (rest 1/3 oct smoothed)");
        let mut rows: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
        rows.sort_unstable();
        assert_eq!(
            rows,
            [
                "Spectrum 1 · 1/3 oct, generator's tones unsmoothed",
                "Spectrum 2 · 1/3 oct"
            ]
        );
    }
}

/// The cursor's plate and the peak list stay inside a narrow plot: there the note says the
/// short form, and the legend's row is cut behind the smoothing it names.
#[test]
fn a_narrow_pane_shortens_the_note_of_the_generators_tones() {
    let (f, e) = columns();
    let level = with_tones(&f, &e, vec![-110.0; f.len()]);
    let h = sine();
    let (max, min) = tracked(&f, &level);
    let mut t = narrow(&f, &e, &level, Quantity::SmoothedFloor(THIRD));
    t.harmonics = Some(&h);
    t.tracked = Some(crate::spectrum::peaks::Tracked {
        max: &max,
        min: &min,
    });
    for (w, long) in [
        (400.0, false),
        (480.0, false),
        (560.0, false),
        (640.0, true),
    ] {
        let s = spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &view(300.0),
            &Theme::dark(),
            Viewport::new(w, 500.0),
        );
        let readout = s.readout_box.expect("cursor values");
        for b in [readout, s.peaks_box.expect("peak list")] {
            assert!(
                b.rect.x >= s.plot.x && b.rect.right() <= s.plot.right(),
                "{w}: {:?} in {:?}",
                b.rect,
                s.plot
            );
        }
        let drawn = |t: &str| s.scene.layers[2].labels.iter().any(|l| l.text.contains(t));
        let note = "−110.0 dBFS (generator's tones unsmoothed, rest 1/3 oct smoothed)";
        assert_eq!(drawn(note), long, "{w}");
        assert_eq!(drawn("−110.0 dBFS (rest 1/3 oct smoothed)"), !long, "{w}");
        let row = &s.legend_box.as_ref().expect("legend").rows[0].0;
        assert_eq!(drawn("dBFS (generator's tone, unsmoothed)"), long, "{w}");
        assert_eq!(drawn("dBFS (tone, unsmoothed)"), !long, "{w}");
        assert!(row.starts_with("Spectrum 1 · 1/3 oct"), "{w}: {row}");
    }
}

/// A smoothed density keeps the sine's lobes out as well and says so.
#[test]
fn a_density_with_its_tones_kept_out_says_so() {
    use crate::spectrum::{BinWidth, level_unit_forms, quantity_note};
    let q = Quantity::SmoothedDensityFloor(SmoothingFraction::Sixth);
    assert!(q.is_density());
    assert_eq!(
        quantity_note(q),
        "density, generator's tones unsmoothed, rest 1/6 oct smoothed"
    );
    assert_eq!(
        level_unit_forms(LevelScale::Dbfs, q, BinWidth::Hz(1.46)),
        [
            "dBFS/Hz (density, generator's tones unsmoothed, rest 1/6 oct smoothed)",
            "dBFS/Hz (density)",
            "dBFS/Hz"
        ]
    );
}

/// A sine so low for its FFT that no lobe is kept out is smoothed with the floor: the
/// frame's axis does not say its tones are unsmoothed.
#[test]
fn a_sine_with_no_lobe_kept_out_is_not_said_unsmoothed() {
    for (lobe_kept, want) in [
        (true, Quantity::SmoothedFloor(THIRD)),
        (false, Quantity::SmoothedTone(THIRD)),
    ] {
        let meta = ac2_proto::frame::SpecMeta {
            window: ac2_proto::model::Window::BlackmanHarris4,
            scale: LevelScale::Dbfs,
            level: ac2_proto::model::SpecLevel::Tone,
            cal: ac2_proto::model::CalStatus::Uncalibrated,
            mic_curve: false,
            mic_range: None,
            smoothing: Some(THIRD),
            math: None,
            bands: None,
            harmonics: Some(Box::new(SpecHarmonics {
                lobe_kept,
                louder: Vec::new(),
                ..sine()
            })),
            no_tone: None,
            noise: None,
        };
        assert_eq!(Quantity::of_frame(&meta), want);
    }
}
