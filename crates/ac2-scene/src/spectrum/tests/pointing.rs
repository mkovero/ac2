//! Pointing at a curve as an operator does: at any whole pixel, with a tone at any
//! frequency. The drawn point, the cursor, the cursor's mark, the peak row and its mark, the
//! harmonics' mark and the 3D view's list all give one level.

use super::*;
use crate::spectrum::peaks::{Peak, Tracked};
use ac2_proto::frame::{HarmonicReading, SpecHarmonics, ThdnReading, ThdnUnreadable};
use ac2_proto::model::FreqRange;

const FS: f64 = 48_000.0;
const FLOOR_DB: f64 = -110.0;
/// What reading a level back through an f32 pixel can cost, dB.
const PX_DB: f64 = 0.001;
const WIDTHS: [f32; 2] = [800.0, 1600.0];

/// Display columns of an `n`-point FFT, as the live frame has them.
fn live(n: u32) -> GridDef {
    GridDef::LogBins {
        fs: Hz(FS),
        n,
        ppo: 96,
    }
}

/// Hann-windowed sines (`(Hz, dBFS)`) over a flat floor on `grid`'s FFT of `n` points: each
/// column its highest bin, as the daemon gathers them.
fn hann(grid: &GridDef, n: u32, tones: &[(f64, f64)]) -> Vec<f32> {
    let df = FS / f64::from(n);
    let bin = |k: f64| {
        let mut p = 10f64.powf(FLOOR_DB / 10.0);
        for (hz, db) in tones {
            let d = k - hz / df;
            // The Hann kernel at `d` bins off, 1 at the tone: sinc(d) / (1 − d²).
            let a = if d.abs() < 1e-9 {
                1.0
            } else if (d.abs() - 1.0).abs() < 1e-9 {
                0.5
            } else {
                let x = std::f64::consts::PI * d;
                x.sin() / x / (1.0 - d * d)
            };
            p += a * a * 10f64.powf(db / 10.0);
        }
        10.0 * p.log10()
    };
    grid.edges()
        .iter()
        .map(|(lo, hi)| {
            let (a, b) = ((lo / df).ceil() as i64, (hi / df).ceil() as i64);
            (a..b)
                .map(|k| bin(k as f64))
                .fold(f64::NEG_INFINITY, f64::max) as f32
        })
        .collect()
}

/// The generator's sine at `f0`, read at `db`.
fn sine(f0: f64, db: f64) -> SpecHarmonics {
    SpecHarmonics {
        f0: Hz(f0),
        on_bin: false,
        band: FreqRange {
            lo_hz: Hz(20.0),
            hi_hz: Hz(20_000.0),
        },
        reading: HarmonicReading::Read {
            fundamental: db,
            harmonics: Vec::new(),
            thd: None,
            thd_bound: None,
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: ThdnReading::Unreadable {
            reason: ThdnUnreadable::Settling,
        },
    }
}

/// Every peak and dip of the curve, not only those marked.
fn found(f: &[f64], level: &[f32], narrow: bool) -> (Vec<Peak>, Vec<Peak>) {
    let v: Vec<f64> = level.iter().map(|l| f64::from(*l)).collect();
    let all = ac2_traces::peaks::Found::level(f, &v, |_| narrow);
    let on = |p: &[ac2_core::peaks::Peak]| {
        p.iter()
            .map(|p| Peak {
                freq_hz: p.freq_hz,
                column: p.column,
                level: p.level,
            })
            .collect()
    };
    (on(&all.max), on(&all.min))
}

fn scene(t: &SpectrumTrace<'_>, cursor: f64, mark: Option<f64>, width: f32) -> SpectrumScene {
    let v = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-140.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(cursor),
        cursor_mark_hz: mark,
        chrome: PlotChrome::Full,
        ..ViewState::default()
    };
    spectrum_scene(
        std::slice::from_ref(t),
        &Status::default(),
        &v,
        &Theme::dark(),
        Viewport::new(width, 900.0),
    )
}

/// The drawn line's points.
fn line(s: &SpectrumScene) -> Vec<[f32; 2]> {
    s.scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|p| p.stroke.color == Color::WHITE && p.stroke.dash.is_none())
        .max_by_key(|p| p.points.len())
        .expect("the curve")
        .points
        .clone()
}

/// The highest drawn point within half a pixel of `x`, dB.
fn point_at(s: &SpectrumScene, x: f32) -> Option<f64> {
    line(s)
        .iter()
        .filter(|p| p[1].is_finite() && (p[0] - x).abs() <= 0.5)
        .map(|p| p[1])
        .min_by(f32::total_cmp)
        .map(|y| s.y_axis.mapping.from_px(y))
}

/// The number a reading starts with.
fn number(text: &str) -> f64 {
    text.split_whitespace()
        .next()
        .and_then(|n| n.replace('−', "-").replace('+', "").parse().ok())
        .unwrap_or_else(|| panic!("no number in {text:?}"))
}

fn cursor(s: &SpectrumScene) -> f64 {
    number(&s.cursor.as_ref().expect("cursor").rows[0].1)
}

/// Where the cursor's upright is drawn, if it is.
fn upright(s: &SpectrumScene) -> Option<f32> {
    let stroke = Theme::dark().cursor;
    let lines = s.scene.layers.iter().flat_map(|l| &l.polylines);
    lines
        .filter(|l| l.stroke == stroke && l.points.len() == 2)
        .find(|l| l.points[0][0] == l.points[1][0])
        .map(|l| l.points[0][0])
}

fn delta(s: &SpectrumScene) -> f64 {
    let m = s.mark.as_ref().expect("mark");
    m.lines[1].split(" · ").nth(1).map(number).expect("Δ level")
}

/// The whole pixels a pointer can take on the column `(lo, hi)` Hz, and the one nearest
/// `hz`, which is where a hand puts it on a tone drawn there.
fn pointer(s: &SpectrumScene, (lo, hi): (f64, f64), hz: f64) -> Vec<f32> {
    let xm = s.x_axis.mapping;
    let (a, b) = (xm.to_px(lo).ceil(), xm.to_px(hi));
    let mut v: Vec<f32> = (0..).map(|k| a + k as f32).take_while(|x| *x < b).collect();
    let near = xm.to_px(hz).round();
    if !v.contains(&near) {
        v.push(near);
    }
    v
}

/// Tone frequencies over the audio band, on no bin or column in particular, and the
/// off-bin ones a line's slope was once read at.
fn tones() -> Vec<f64> {
    let mut v: Vec<f64> = (0..240)
        .map(|k| 31.7 * 1.0269f64.powi(k))
        .take_while(|f| *f < 18_000.0)
        .collect();
    v.extend([446.0, 1004.22, 1008.58, 1010.77, 3154.55]);
    v
}

/// The generator's sine at −20 dBFS wherever it stands: every reading of it is −20.0, at
/// every pointer position on it, smoothed (its floor) or not, and what the mark's Δ says is
/// what the two cursor readings differ by.
#[test]
fn a_generator_tone_reads_its_level_at_every_pixel_on_it() {
    let n = 65_536;
    let g = live(n);
    let (f, e) = (g.centres(), g.edges());
    for (q, note) in [
        (Quantity::Tone, "(tone)"),
        (
            Quantity::SmoothedFloor(SmoothingFraction::Sixth),
            "(generator's tone, unsmoothed)",
        ),
    ] {
        for f0 in tones() {
            let mut level = hann(&g, n, &[(f0, -20.0)]);
            let i = crate::grid::column_at(&f, &e, f0).expect("a column");
            level[i] = -20.0;
            let h = sine(f0, -20.0);
            let (max, _) = found(&f, &level, true);
            let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
            t.quantity = q;
            t.style = SpectrumStyle::Line;
            t.harmonics = Some(&h);
            t.tracked = Some(Tracked {
                max: &max,
                min: &[],
            });
            for w in WIDTHS {
                let s = scene(&t, f0, None, w);
                let (xm, ym) = (s.x_axis.mapping, s.y_axis.mapping);
                let what = format!("{f0:.2} Hz, {w} px, {q:?}");
                let drawn = point_at(&s, xm.to_px(f0)).expect("a drawn point");
                assert!((drawn + 20.0).abs() < PX_DB, "{what}: drawn at {drawn}");
                let row = &s.peaks[0].rows[0];
                assert!((row.level + 20.0).abs() < PX_DB, "{what}: {}", row.text);
                assert!(row.text.contains("−20.0 dBFS"), "{what}: {}", row.text);
                assert!(row.text.ends_with(note), "{what}: {}", row.text);
                assert_eq!(row.freq_hz, f0, "{what}");
                let m = row.mark.expect("marked");
                let h1 = s.harmonics[0].marks[0].at;
                for (name, [x, y]) in [
                    ("peak mark", [m.x + m.w / 2.0, m.y + m.h / 2.0]),
                    ("H1", h1),
                ] {
                    assert!((x - xm.to_px(f0)).abs() < 1e-3, "{what}: {name} at {x}");
                    let v = ym.from_px(y);
                    assert!((v + 20.0).abs() < PX_DB, "{what}: {name} at {v}");
                }
                // The 3D view's list and its labels, without a level axis.
                let own = tracked_peaks(std::slice::from_ref(&t), &xm, None, s.plot, false, false);
                assert!((own[0].rows[0].level + 20.0).abs() < PX_DB, "{what}");
                assert!((max[0].level + 20.0).abs() < PX_DB, "{what}");
                let elsewhere = f0 * 1.31;
                let there = cursor(&scene(&t, elsewhere, None, w));
                for x in pointer(&s, e[i], f0) {
                    let s = scene(&t, xm.from_px(x), Some(elsewhere), w);
                    let said = &s.cursor.as_ref().expect("cursor").rows[0].1;
                    assert_eq!(cursor(&s), -20.0, "{what}: pointer at {x}: {said}");
                    assert!(said.ends_with(note), "{what}: pointer at {x}: {said}");
                    assert!(
                        (delta(&s) - (-20.0 - there)).abs() < 0.11,
                        "{what}: pointer at {x}: Δ {} for {there}",
                        delta(&s)
                    );
                }
            }
        }
    }
}

/// Any other tone (no reading of it): the curve draws its highest bin at the column's own
/// place, within the window's scallop of its level, and every reading gives that point.
#[test]
fn a_tone_nobody_reads_is_read_where_it_is_drawn() {
    for n in [65_536, 4096] {
        let g = live(n);
        let (f, e) = (g.centres(), g.edges());
        for f0 in tones() {
            let level = hann(&g, n, &[(f0, -20.0)]);
            let (max, _) = found(&f, &level, true);
            let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
            t.quantity = Quantity::Tone;
            t.style = SpectrumStyle::Line;
            t.tracked = Some(Tracked {
                max: &max,
                min: &[],
            });
            let Some(p) = max.first() else { continue };
            for w in WIDTHS {
                let what = format!("{f0:.2} Hz, {n} points, {w} px");
                let s = scene(&t, f0, None, w);
                let xm = s.x_axis.mapping;
                let i = p.column;
                let drawn = point_at(&s, xm.to_px(f[i])).expect("a drawn point");
                // Hann's worst scallop is 1.42 dB.
                assert!((-21.43..=-19.99).contains(&drawn), "{what}: {drawn}");
                let row = &s.peaks[0].rows[0];
                assert!((row.level - drawn).abs() < PX_DB, "{what}: {}", row.text);
                let m = row.mark.expect("marked");
                assert!(
                    (s.y_axis.mapping.from_px(m.y + m.h / 2.0) - drawn).abs() < PX_DB
                        && (m.x + m.w / 2.0 - xm.to_px(f[i])).abs() < 1e-3,
                    "{what}: the mark is off the drawn point"
                );
                let df = FS / f64::from(n);
                assert!((row.freq_hz - f0).abs() < df.max(f0 * 0.006), "{what}");
                for x in pointer(&s, e[i], f[i]) {
                    let s = scene(&t, xm.from_px(x), None, w);
                    assert!(
                        (cursor(&s) - drawn).abs() < 0.051,
                        "{what}: pointer at {x} reads {}, drawn {drawn}",
                        cursor(&s)
                    );
                }
            }
        }
    }
}

/// The louder tone 4 Hz above the generator's is listed at its own level, and the
/// generator's level is never given to it.
#[test]
fn a_louder_tone_beside_the_generators_is_not_the_generators() {
    let n = 65_536;
    let g = live(n);
    let (f, e) = (g.centres(), g.edges());
    let mut level = hann(&g, n, &[(1000.0, -40.0), (1004.0, -10.0)]);
    let i = crate::grid::column_at(&f, &e, 1000.0).expect("a column");
    level[i] = -40.0;
    let h = sine(1000.0, -40.0);
    let (max, _) = found(&f, &level, true);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.quantity = Quantity::SmoothedFloor(SmoothingFraction::Sixth);
    t.style = SpectrumStyle::Line;
    t.harmonics = Some(&h);
    t.tracked = Some(Tracked {
        max: &max,
        min: &[],
    });
    for w in WIDTHS {
        let s = scene(&t, 1000.0, None, w);
        let rows = &s.peaks[0].rows;
        assert!((rows[0].level + 10.0).abs() < 1.43, "{}", rows[0].text);
        assert!(
            (rows[0].freq_hz - 1004.0).abs() < 3.0,
            "at its own frequency, not the generator's: {}",
            rows[0].freq_hz
        );
        assert!(
            !rows[0].text.contains("(generator's tone, unsmoothed)"),
            "{w}"
        );
        assert!(rows.iter().all(|r| !r.text.contains("−40")), "{rows:?}");
        // The generator's own mark keeps its reading.
        let y = s.harmonics[0].marks[0].at[1];
        assert!((s.y_axis.mapping.from_px(y) + 40.0).abs() < PX_DB);
    }
}

/// Every whole pixel of the plot over a ragged curve, on the live columns and on a
/// capture's every bin: the cursor reads the drawn point under it, else the point of the
/// column it stands in; never a level between two points. Its upright stands on that point.
#[test]
fn every_pixel_reads_a_drawn_point() {
    // A ragged floor: a fixed xorshift, 40 dB of spread.
    let mut seed = 0x9e37_79b9_u32;
    let mut rough = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        -100.0 + 40.0 * (f64::from(seed) / f64::from(u32::MAX)) as f32
    };
    let grids = [
        live(65_536),
        live(4096),
        GridDef::Linear {
            fs: Hz(FS),
            n: 16_384,
        },
    ];
    for g in grids {
        let (f, e) = (g.centres(), g.edges());
        let level: Vec<f32> = f.iter().map(|_| rough()).collect();
        let (max, min) = found(&f, &level, true);
        let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
        t.quantity = Quantity::Tone;
        t.style = SpectrumStyle::Line;
        t.tracked = Some(Tracked {
            max: &max,
            min: &min,
        });
        for w in WIDTHS {
            let s = scene(&t, 1000.0, None, w);
            let xm = s.x_axis.mapping;
            let pts = line(&s);
            let levels: Vec<(f32, f64)> = pts
                .iter()
                .filter(|p| p[1].is_finite())
                .map(|p| (p[0], s.y_axis.mapping.from_px(p[1])))
                .collect();
            for r in s.peaks[0].rows.iter().chain(&s.peaks[0].dips) {
                let Some(m) = r.mark else { continue };
                let x = m.x + m.w / 2.0;
                assert!(
                    levels
                        .iter()
                        .any(|(px, v)| (px - x).abs() < 1e-3 && (v - r.level).abs() < PX_DB),
                    "{w} px: {} is on no drawn point",
                    r.text
                );
            }
            let mut x = s.plot.x.ceil();
            while x < s.plot.right() {
                let hz = xm.from_px(x);
                let at = scene(&t, hz, None, w);
                let said = cursor(&at);
                let up = upright(&at).expect("an upright");
                let crossed = levels
                    .iter()
                    .filter(|(px, _)| {
                        let edge = up == s.plot.x || up == s.plot.right();
                        (px - up).abs() < if edge { 1.51 } else { 1e-3 }
                    })
                    .any(|(_, v)| (said - v).abs() < 0.051);
                assert!(crossed, "{w} px, pointer at {x}: {said}, upright {up}");
                let under = levels
                    .iter()
                    .filter(|(px, _)| (px - x).abs() <= 0.5)
                    .map(|p| p.1)
                    .reduce(f64::max);
                let own = xm.to_px(f[crate::grid::column_at(&f, &e, hz).expect("a column")]);
                // Off the axis, the nearest point inside it.
                let own = if own < s.plot.x - 1.5 || own > s.plot.right() + 1.5 {
                    let inside = levels
                        .iter()
                        .filter(|(px, _)| (s.plot.x..=s.plot.right()).contains(px));
                    inside
                        .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
                        .expect("a point")
                        .0
                } else {
                    own
                };
                let held = levels
                    .iter()
                    .find(|(px, _)| px.floor() == own.floor())
                    .map(|p| p.1);
                let want = under
                    .into_iter()
                    .chain(held)
                    .reduce(f64::max)
                    .expect("a point");
                assert!(
                    (said - want).abs() < 0.051,
                    "{w} px, pointer at {x} ({hz:.2} Hz): {said}, drawn {want}"
                );
                x += 1.0;
            }
        }
    }
}

/// Third-octave bands as a line, zoomed: the upright and the mark stand on the band read,
/// inside the axis when it shows one; with none in view the values name the band and no
/// line is drawn where it is not.
#[test]
fn a_zoomed_line_of_bands_is_read_inside_the_axis() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = (0..f.len()).map(|i| -30.0 - i as f32).collect();
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.style = SpectrumStyle::Line;
    let col = |hz: f64| crate::grid::nearest_column(&f, hz).expect("a column");
    let zoomed = |lo: f64, hi: f64, hz: f64, mark: Option<f64>| {
        let v = ViewState {
            cursor_hz: Some(hz),
            cursor_mark_hz: mark,
            chrome: PlotChrome::Full,
            freq: crate::view::FreqRange { lo, hi },
            ..ViewState::default()
        };
        spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &v,
            &Theme::dark(),
            Viewport::new(1600.0, 900.0),
        )
    };
    for (lo, hi, hz, reads) in [
        (20.0, 20_000.0, 1100.0, 1000.0),
        (1050.0, 4000.0, 1060.0, 1250.0),
        (300.0, 1200.0, 1190.0, 1000.0),
        (1050.0, 1200.0, 1100.0, 1000.0),
    ] {
        let s = zoomed(lo, hi, hz, None);
        let i = col(reads);
        let what = format!("{hz} Hz on {lo}..{hi}");
        assert!((cursor(&s) - f64::from(level[i])).abs() < 0.051, "{what}");
        let c = s.cursor.as_ref().expect("cursor");
        assert_eq!(c.freq_hz, f[i], "{what}");
        assert_eq!(c.freq, format::freq_readout(f[i]), "{what}");
        let inside = (lo..=hi).contains(&f[i]);
        let want = inside.then(|| s.x_axis.mapping.to_px(f[i]));
        assert_eq!(upright(&s), want, "{what}");
    }
    // Two bands up: the frequencies and the levels are those of the two points.
    let m = zoomed(20.0, 20_000.0, 1700.0, Some(1100.0))
        .mark
        .expect("mark");
    assert_eq!(m.freq_hz, 1000.0);
    assert_eq!(m.lines[..2], ["mark 1.00 kHz", "Δ +585 Hz · −2.0 dB"]);
}

/// Bars: at every pixel the cursor reads the bar it stands on, to the bar's edge.
#[test]
fn every_pixel_on_a_bar_reads_that_bar() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = (0..f.len())
        .map(|i| if i % 2 == 0 { -30.0 } else { -70.0 } - i as f32 / 10.0)
        .collect();
    let (max, _) = found(&f, &level, false);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.tracked = Some(Tracked {
        max: &max,
        min: &[],
    });
    for w in WIDTHS {
        let s = scene(&t, 1000.0, None, w);
        let bars: Vec<_> = s
            .scene
            .layers
            .iter()
            .flat_map(|l| &l.rects)
            .map(|r| r.rect)
            .filter(|r| r.bottom() == s.plot.bottom() && r.w < 0.2 * s.plot.w)
            .collect();
        let mut read = 0;
        let mut x = s.plot.x.ceil();
        while x < s.plot.right() {
            // The one-pixel gap between two bars is neither's.
            if let Some(b) = bars.iter().find(|b| b.x <= x && x < b.right()) {
                let top = s.y_axis.mapping.from_px(b.y);
                let said = cursor(&scene(&t, s.x_axis.mapping.from_px(x), None, w));
                assert!(
                    (said - top).abs() < 0.051,
                    "{w} px at {x}: {said} for {top}"
                );
                read += 1;
            }
            x += 1.0;
        }
        assert!(read as f32 > 0.8 * s.plot.w, "{read} pixels over bars");
    }
}

/// The 0 Hz column of a 1024-point FFT reaches up to 23.4 Hz and has no place on a log
/// axis: a cursor there reads nothing, never the offset of the signal, and the next column
/// from its own edge up.
#[test]
fn a_cursor_in_the_undrawn_0_hz_column_reads_nothing() {
    let g = live(1024);
    let (f, e) = (g.centres(), g.edges());
    let mut level = vec![-60.0f32; f.len()];
    level[0] = -3.0;
    level[1] = -50.0;
    assert_eq!((f[0], e[0].1), (0.0, 23.4375));
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.quantity = Quantity::Tone;
    t.style = SpectrumStyle::Line;
    for w in WIDTHS {
        for hz in [20.0, 21.7, 23.4] {
            let s = scene(&t, hz, Some(1000.0), w);
            let c = s.cursor.as_ref().expect("cursor");
            assert_eq!(c.rows, [], "{hz} Hz, {w}");
            assert!(s.mark.is_none(), "{hz} Hz, {w}: a Δ to nothing");
        }
        for hz in [23.5, 46.9] {
            assert_eq!(cursor(&scene(&t, hz, None, w)), -50.0, "{hz} Hz, {w}");
        }
    }
}

/// The flat-top window's transform `d` bins off a tone, re its peak: a pair of the Hann
/// kernel's sincs per cosine term.
fn flat_top(d: f64) -> f64 {
    let sinc = |x: f64| {
        if x.abs() < 1e-9 {
            1.0
        } else {
            (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
        }
    };
    [1.0, 1.938_337_9, 1.304_520_2, 0.402_827_0, 0.035_066_5]
        .iter()
        .enumerate()
        .map(|(m, a)| 0.5 * a * (sinc(d - m as f64) + sinc(d + m as f64)))
        .sum()
}

/// A flat-top window reads a lone tone alike on its three middle bins, to its ripple and the
/// noise: whichever is higher, the first peak is the generator's tone at its own frequency
/// and level. A tone really louder than it in the column beside it is still its own row.
#[test]
fn a_flat_top_tone_keeps_its_peak_row_whichever_bin_is_higher() {
    let n = 4096;
    let g = live(n);
    let (f, e) = (g.centres(), g.edges());
    let df = FS / f64::from(n);
    let mut seed = 0x9e37_79b9_u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        2.0 * f64::from(seed) / f64::from(u32::MAX) - 1.0
    };
    let mut beside = 0;
    for k in 0..300 {
        // From where the columns' edges fall anywhere between the bins.
        let f0 = 2000.0 * 2f64.powf(f64::from(k) / 100.0);
        // The highest bin of each column, noise up to 74 dB under the tone on each.
        let mut level: Vec<f32> = e
            .iter()
            .map(|(lo, hi)| {
                ((lo / df).ceil() as i64..(hi / df).ceil() as i64)
                    .map(|b| {
                        let a = flat_top(b as f64 - f0 / df) + 2e-4 * noise();
                        20.0 * a.abs().max(1e-5).log10() - 20.0
                    })
                    .fold(f64::NEG_INFINITY, f64::max) as f32
            })
            .collect();
        let i = crate::grid::column_at(&f, &e, f0).expect("a column");
        level[i] = -20.0;
        let h = sine(f0, -20.0);
        for louder in [false, true] {
            if louder {
                level[i + 1] = -19.8;
            }
            let (max, _) = found(&f, &level, true);
            beside += usize::from(!louder && max[0].column != i);
            let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
            t.quantity = Quantity::SmoothedFloor(SmoothingFraction::Sixth);
            t.style = SpectrumStyle::Line;
            t.harmonics = Some(&h);
            t.tracked = Some(Tracked {
                max: &max,
                min: &[],
            });
            for w in WIDTHS {
                let row = &scene(&t, f0, None, w).peaks[0].rows[0];
                let what = format!("{f0:.2} Hz, {w} px: {}", row.text);
                let own = row
                    .text
                    .ends_with("−20.0 dBFS (generator's tone, unsmoothed)");
                assert_eq!(own, !louder, "{what}");
                assert_eq!(row.freq_hz == f0, !louder, "{what}");
                assert_eq!(row.level == -20.0, !louder, "{what}");
            }
        }
    }
    assert!(beside > 20, "the bin beside was higher {beside} times");
}
