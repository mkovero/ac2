#![allow(clippy::unwrap_used)]

use super::*;
use crate::grid::nearest_column;
use crate::plate::PlateKind;
use ac2_proto::GridDef;
use ac2_proto::model::*;
use ac2_proto::units::*;

pub(crate) mod chrome;
mod crosstalk;
mod level_steps;
mod peaks;
mod summary;

const SIZE: Viewport = Viewport::new(900.0, 500.0);
/// What the pane is told to say without a run.
const MISSING: &str = "Genelec 1 m: no run yet — Space arms the sweep, Enter fires it";

pub(crate) fn grid() -> GridDef {
    GridDef::Log {
        ppo: 12,
        k_min: -60,
        k_max: 50,
    }
}

/// `d` as the daemon serves it: with what its curves say.
pub(crate) fn read(mut d: TraceData) -> TraceData {
    ac2_traces::readings::read(&mut d, &grid().centres());
    d
}

/// The reading of `c`'s column 0 against `margin` dB, on its one column.
fn reading_of(c: &DistortionCurve, margin: f64) -> Reading {
    let mut s = data().sweep.expect("a sweep");
    s.info.floor_margin = Db(margin);
    s.thd = c.clone();
    reading(c, &ac2_traces::readings::sweep(&[1000.0], &s).thd, 0)
}

/// H2 at −40 dB (valid) up to 2 kHz, H3 within the noise, nothing above f2/k.
pub(crate) fn data() -> TraceData {
    let f = grid().centres();
    let n = f.len();
    let curve = |level: f32, floor: f32, top: f64| DistortionCurve {
        level_db: f
            .iter()
            .map(|x| if *x <= top { level } else { f32::NAN })
            .collect(),
        floor_db: f
            .iter()
            .map(|x| if *x <= top { floor } else { f32::NAN })
            .collect(),
    };
    read(TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        meta: TraceMeta {
            id: TraceId(3),
            edit: TraceEdit {
                owner: ac2_proto::model::TraceOwner::Imported,
                name: "1083 sweep".into(),
                colour: Rgb { r: 1, g: 2, b: 3 },
                visible: true,
                locked: false,
                order: 3,
                offset: Db(0.0),
                polarity: Polarity::Normal,
                delay_nudge: Seconds(0.0),
                slot: None,
                smoothing: None,
            },
            kind: TraceKind::Sweep,
            source: TraceSource::Sweep {
                meas: ac2_proto::units::MeasId(1),
                meas_name: "Sweep".into(),
                number: 1,
                run: SweepId(1),
                epoch: StreamEpoch(1),
                sweep: EssSpec::with_fades(Hz(20.0), Hz(4000.0), Seconds(3.0)),
                level: Dbfs(-50.0),
                repeats: 2,
                lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
                reference_input: 1,
                measurement_input: 0,
                input_name: "Input 1".into(),
                input_kind: ac2_proto::model::SweepInputKind::Mic,
            },
            grid_id: grid().id(),
            delay: Seconds(0.00332),
            depth: None,
            lf_window: None,
            spectrum: None,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(0),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            stale: None,
            superseded: false,
            crosstalk_mic_rev: 0,
            clocks_lost: Vec::new(),
        },
        mag_db: vec![-6.0; n],
        phase_deg: Some(vec![0.0; n]),
        coherence: None,
        group_delay_s: None,
        ir: None,
        dynamics: None,
        level_steps: None,
        sweep: Some(SweepData {
            unresolved: None,
            harmonics: vec![
                HarmonicCurve {
                    order: 2,
                    curve: curve(-40.0, -70.0, 2000.0),
                },
                HarmonicCurve {
                    order: 3,
                    curve: curve(-68.0, -70.0, 1333.0),
                },
            ],
            thd: curve(-39.9, -67.0, 2000.0),
            reference_harmonics: None,
            crosstalk: Vec::new(),
            ir: TraceIr {
                t0: Seconds(-0.75),
                dt: Seconds(0.001),
                linear: (0..1000)
                    .map(|i| if i == 750 { 1.0 } else { 0.0 })
                    .collect(),
                etc_db: (0..1000)
                    .map(|i| if i == 750 { 0.0 } else { -90.0 })
                    .collect(),
            },
            info: SweepInfo {
                sample_rate_hz: Hz(48_000.0),
                rate: Seconds(0.4),
                duration: Seconds(3.1),
                repeats: 2,
                arrival: Seconds(0.00332),
                reference_level: Db(2.3),
                window_pre: Seconds(0.008),
                window_post: Seconds(0.087),
                gate_pre: Seconds(0.03),
                gate: Seconds(0.88),
                floor_margin: Db(6.0),
                clipped: false,
            },
            room: None,
        }),
    })
}

fn status() -> Status {
    Status {
        daemon_silence_s: 0.0,
        protection: ac2_proto::frame::ProtectionFlags::NONE,
        frame_age_s: None,
        stale_after_s: None,
        timing: None,
        clock_drift_ppm: None,
        audio_stopped: None,
        no_delay_estimate: None,
        math: None,
        log_not_saved: None,
        file_damaged: None,
        drive: Default::default(),
        inputs: String::new(),
        advice: None,
        between_rigs: Vec::new(),
    }
}

/// What is printed is true of the value: a value printed with "<" lies under the figure
/// beside it, whatever its floor and the margin.
#[test]
fn a_printed_bound_is_never_under_the_value() {
    let printed = |t: &str| -> Option<f64> {
        let n = t.strip_prefix("< ")?.split(' ').next()?;
        Some(n.replace('−', "-").parse().expect("a number"))
    };
    let mut seed = 0x9e37_79b9_u32;
    let mut random = |lo: f64, hi: f64| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        lo + (hi - lo) * f64::from(seed >> 8) / f64::from(1u32 << 24)
    };
    let mut bounds = 0;
    for _ in 0..20_000 {
        let floor = random(-190.0, 0.0);
        let margin = random(0.0, 12.0);
        let level = floor + random(-10.0, 14.0);
        let c = DistortionCurve {
            level_db: vec![level as f32],
            floor_db: vec![floor as f32],
        };
        let level = f64::from(c.level_db[0]);
        let r = reading_of(&c, margin);
        if let Some(b) = printed(&reading_text(r, DistortionUnit::Db)) {
            assert!(level <= b, "{level} dB printed as < {b} dB");
            bounds += 1;
        }
        if let Some(b) = printed(&reading_text(r, DistortionUnit::Percent)) {
            assert!(
                percent(level) <= b,
                "{} % printed as < {b} %",
                percent(level)
            );
        }
    }
    assert!(bounds > 5000, "{bounds}");
    // A THD of −74.56 dB over a floor of −80.05 dB.
    let c = DistortionCurve {
        level_db: vec![-74.56],
        floor_db: vec![-80.05],
    };
    assert_eq!(
        reading_text(reading_of(&c, 6.0), DistortionUnit::Db),
        "< −74.0 dB"
    );
}

#[test]
fn readings_and_their_text() {
    let d = data();
    let (s, said) = super::read(&d).unwrap();
    let f = grid().centres();
    let at1k = nearest_column(&f, 1000.0).unwrap();
    assert_eq!(
        reading(&s.harmonics[0].curve, &said.harmonics[0], at1k),
        Reading::Level(-40.0)
    );
    assert_eq!(
        reading(&s.harmonics[1].curve, &said.harmonics[1], at1k),
        Reading::BelowFloor(-64.0)
    );
    let at3k = nearest_column(&f, 3000.0).unwrap();
    assert_eq!(
        reading(&s.harmonics[0].curve, &said.harmonics[0], at3k),
        Reading::NotMeasured
    );
    assert_eq!(
        reading_text(Reading::Level(-40.0), DistortionUnit::Db),
        "−40.0 dB"
    );
    assert_eq!(
        reading_text(Reading::Level(-40.0), DistortionUnit::Percent),
        "1.00 %"
    );
    assert_eq!(
        reading_text(Reading::BelowFloor(-70.0), DistortionUnit::Db),
        "< −70.0 dB"
    );
    assert_eq!(
        reading_text(Reading::BelowFloor(-70.0), DistortionUnit::Percent),
        "< 0.0317 %"
    );
    assert_eq!(reading_text(Reading::NotMeasured, DistortionUnit::Db), "—");
    assert_eq!(percent_text(-20.0), "10.0 %");
    assert_eq!(percent_text(0.0), "100 %");

    let sum = summary(s, said);
    assert_eq!(sum.thd[1], (1000.0, Reading::Level(-39.9_f32 as f64)));
    // 10 kHz is above the sweep: not measured.
    assert_eq!(sum.thd[2].1, Reading::NotMeasured);
    assert_eq!(sum.peaks[0].0, 2);
    assert!((sum.peaks[0].1.unwrap().1 + 40.0).abs() < 1e-9);
    // H3 never leaves the noise: no peak.
    assert_eq!(sum.peaks[1], (3, None));
}

#[test]
fn the_summary_names_orders_near_the_references_own() {
    let mut d = data();
    let f = grid().centres();
    let curve = |level: f32, floor: f32, top: f64| DistortionCurve {
        level_db: f
            .iter()
            .map(|x| if *x <= top { level } else { f32::NAN })
            .collect(),
        floor_db: f
            .iter()
            .map(|x| if *x <= top { floor } else { f32::NAN })
            .collect(),
    };
    let s = d.sweep.as_mut().unwrap();
    // The loopback's own H2 4 dB under the measured −40 dB up to 1 kHz; its H3 valid but the
    // measured H3 within the noise, so nothing to compare.
    s.reference_harmonics = Some(vec![
        HarmonicCurve {
            order: 2,
            curve: curve(-44.0, -90.0, 1000.0),
        },
        HarmonicCurve {
            order: 3,
            curve: curve(-90.0, -110.0, 1333.0),
        },
    ]);
    let sum = summary(s, &ac2_traces::readings::sweep(&f, s));
    assert_eq!(sum.reference_peaks[0].0, 2);
    assert!((sum.reference_peaks[0].1.unwrap().1 + 44.0).abs() < 1e-9);
    assert_eq!(sum.near_reference.len(), 1);
    let n = &sum.near_reference[0];
    assert_eq!(n.order, 2);
    assert_eq!(n.span_hz.0, f[0]);
    assert!(n.span_hz.1 <= 1000.0);
    assert_eq!(
        near_reference_text(n),
        format!(
            "H2 within 6 dB of reference H2 at {} points, {} – {}",
            n.columns,
            format::freq_readout(n.span_hz.0),
            format::freq_readout(n.span_hz.1)
        )
    );
    assert_eq!(reference_order_name(3), "reference H3");

    // Without the reference's own orders: nothing to compare.
    s.reference_harmonics = None;
    let sum = summary(s, &ac2_traces::readings::sweep(&f, s));
    assert!(sum.reference_peaks.is_empty() && sum.near_reference.is_empty());
}

#[test]
fn distortion_view_draws_valid_points_and_shades_the_floor() {
    let d = data();
    let f = grid().centres();
    let mut view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let sc = distortion_scene(
        Some(SweepView {
            data: &d,
            freqs: &f,
            color: Color::from_rgba8([1, 2, 3, 255]),
            selected: false,
        }),
        &[],
        MISSING,
        &status(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    assert!(sc.note.is_none());
    assert!(
        sc.fundamental.bottom() < sc.plot.y,
        "fundamental above distortion"
    );
    let names: Vec<&str> = sc.legend.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["1083 sweep", "H2", "H3", "THD", "< floor+6 dB", "noise"]
    );
    assert_eq!(sc.legend[4].mark, LegendMark::Dashed);
    assert_eq!(sc.legend[5].mark, LegendMark::Shade);
    // The caption is the inputs (none here), the repeats × duration and the window that
    // shapes every curve.
    assert_eq!(sc.caption, "2 × 3.10 s · window 8 ms + 87 ms");
    // The legend is on its plate, a row each, as on the transfer view: every row a click
    // selects the run by, the floor and the noise with a sample of their own.
    assert_eq!(sc.legend_shown, names);
    let b = sc.legend_box.as_ref().expect("legend plate");
    assert_eq!(b.plate.kind, PlateKind::Legend);
    assert!(b.rect.y >= sc.plot.y && b.rect.bottom() <= sc.plot.bottom());
    assert_eq!(sc.legend_hits.len(), names.len());
    let run = crate::trace::TraceKey::Stored(d.meta.id);
    assert!(sc.legend_hits.iter().all(|h| h.key == run));
    let overlay = &sc.scene.layers[2];
    let dashed = b.swatch(4).unwrap();
    assert!(
        overlay.polylines.iter().any(
            |p| p.stroke.dash.is_some() && p.points[0] == [dashed.x, dashed.y + dashed.h / 2.0]
        ),
        "the floor's dashed sample"
    );
    assert!(
        overlay.rects.iter().any(|r| r.rect == b.swatch(5).unwrap()),
        "the noise's shaded sample"
    );
    // The run's summary on its plate, the lines `ac2 sweep run` prints.
    let text = summary_text(
        d.sweep.as_ref().expect("a sweep"),
        d.sweep_readings.as_ref().expect("its readings"),
    );
    assert_eq!(sc.summary[0], text.head);
    assert_eq!(sc.summary[1..], text.readings[..]);
    assert!(sc.summary[1].starts_with("THD at"), "{:?}", sc.summary);
    assert_eq!(
        sc.summary_box.expect("summary plate").kind,
        PlateKind::Summary
    );
    // H2 is drawn at −40 dB up to 2 kHz, solid; H3 (all within the noise) at its bound,
    // dashed, in its own colour.
    let data_layer = &sc.scene.layers[1];
    let at = |db: f64| sc.y_axis.mapping.to_px(db);
    let on = |p: &Polyline, y: f32| p.points.iter().all(|q| (q[1] - y).abs() < 0.01);
    let h2 = data_layer
        .polylines
        .iter()
        .find(|p| p.clip == Some(sc.plot) && on(p, at(-40.0)))
        .expect("H2 line");
    assert!(h2.stroke.dash.is_none());
    let x2k = sc.x_axis.mapping.to_px(2000.0);
    assert!(h2.points.iter().all(|q| q[0] <= x2k + 0.5));
    let h3 = data_layer
        .polylines
        .iter()
        .find(|p| p.clip == Some(sc.plot) && on(p, at(-64.0)))
        .expect("H3 at its bound");
    assert!(h3.stroke.dash.is_some());
    assert_eq!(
        h3.stroke.color,
        order_color(&Theme::dark(), 3).with_alpha(0.6)
    );
    let drawn_in_plot = data_layer
        .polylines
        .iter()
        .filter(|p| p.clip == Some(sc.plot))
        .count();
    assert_eq!(drawn_in_plot, 3, "H2, THD solid; H3 dashed at its bound");
    assert_eq!(data_layer.bands.len(), 1, "noise shaded");
    // The cursor values on their plate, each a `name  value` row in its curve's colour.
    let r = sc.readout_box.expect("cursor values' plate");
    assert_eq!(r.kind, PlateKind::Readout);
    assert_eq!(
        sc.plates().len(),
        3,
        "legend, cursor values and the run's summary; no mark set"
    );
    let in_plate = |text: &str| {
        overlay
            .labels
            .iter()
            .find(|l| l.text == text && l.pos[1] > r.rect.y && l.pos[1] < r.rect.bottom())
            .unwrap_or_else(|| panic!("{text:?} on the plate"))
            .color
    };
    assert_eq!(in_plate("1.00 kHz"), Theme::dark().text);
    assert_eq!(in_plate("fund  −6.0 dB"), Color::from_rgba8([1, 2, 3, 255]));
    assert_eq!(in_plate("H2  −40.0 dB"), order_color(&Theme::dark(), 2));
    assert_eq!(in_plate("H3  < −64.0 dB"), order_color(&Theme::dark(), 3));
    let cur = sc.cursor.expect("cursor");
    assert_eq!(cur.freq, "1.00 kHz");
    let row = |n: &str| cur.rows.iter().find(|r| r.0 == n).unwrap().1.clone();
    assert_eq!(row("H2"), "−40.0 dB");
    assert_eq!(row("H3"), "< −64.0 dB");
    assert_eq!(row("fund"), "−6.0 dB");

    // Percent: a log axis over the same ratios (0.001 … 100 %), decade labels; the curves
    // land where they did in dB, the readouts in percent.
    view.distortion.unit = DistortionUnit::Percent;
    let pc = distortion_scene(
        Some(SweepView {
            data: &d,
            freqs: &f,
            color: Color::from_rgba8([1, 2, 3, 255]),
            selected: false,
        }),
        &[],
        MISSING,
        &status(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    let m = pc.y_axis.mapping;
    assert_eq!(m.scale, crate::axis::Scale::Log);
    assert!((m.range.lo - 0.001).abs() < 1e-12 && (m.range.hi - 100.0).abs() < 1e-9);
    let labels = pc.y_axis.labels();
    for l in ["0.01", "0.1", "1", "10", "100"] {
        assert!(labels.contains(&l), "{labels:?}");
    }
    assert!((m.to_px(1.0) - sc.y_axis.mapping.to_px(-40.0)).abs() < 1e-3);
    let pc_lines = pc.scene.layers[1].polylines.clone();
    let h2_pc = pc_lines
        .iter()
        .find(|p| p.clip == Some(pc.plot) && on(p, m.to_px(1.0)))
        .expect("H2 at 1 %");
    assert_eq!(h2_pc.points.len(), h2.points.len());
    let cur = pc.cursor.expect("cursor");
    let row = |n: &str| cur.rows.iter().find(|r| r.0 == n).unwrap().1.clone();
    assert_eq!(row("H2"), "1.00 %");
    assert_eq!(row("H3"), "< 0.0631 %");
    assert_eq!(row("THD"), "1.01 %");
    assert_eq!(row("fund"), "−6.0 dB", "the response stays in dB");
}

#[test]
fn the_caption_and_the_plates_keep_their_places_in_small_panes() {
    use crate::canvas::tests::{intersects, label_box};
    let mut d = data();
    d.meta.edit.name = "Main L 1083 on stand".into();
    d.sweep.as_mut().unwrap().info.clipped = true;
    let f = grid().centres();
    for unit in [DistortionUnit::Db, DistortionUnit::Percent] {
        let mut view = ViewState {
            cursor_hz: Some(1000.0),
            ..ViewState::default()
        };
        view.distortion.unit = unit;
        // A quarter of a 1290 px window (≈ 520 × 330) and smaller, up to maximised.
        for (w, h) in [
            (300.0, 220.0),
            (400.0, 260.0),
            (520.0, 330.0),
            (640.0, 400.0),
            (900.0, 500.0),
            (1290.0, 780.0),
        ] {
            let size = Viewport::new(w, h);
            let sc = distortion_scene(
                Some(SweepView {
                    data: &d,
                    freqs: &f,
                    color: Color::from_rgba8([1, 2, 3, 255]),
                    selected: false,
                }),
                &[],
                MISSING,
                &status(),
                &view,
                &Theme::dark(),
                size,
            );
            // The plates stay whole inside the distortion plot (the operator moves one off
            // another); the legend scrolls the rows a small pane has no room for.
            let plates = sc.plates();
            assert_eq!(plates.len(), 3, "{w}×{h}");
            let legend = sc.legend_box.as_ref().unwrap();
            let r = legend.rect;
            assert!(
                r.x >= sc.plot.x
                    && r.right() <= sc.plot.right()
                    && r.y >= sc.plot.y
                    && r.bottom() <= sc.plot.bottom(),
                "{w}×{h}: legend {r:?} in {:?}",
                sc.plot
            );
            assert_eq!(legend.total, sc.legend.len());
            assert!(legend.shown >= 1 && legend.shown == sc.legend_shown.len());
            // Every text placed inside the two plots and on no plate: the axis titles and
            // the caption.
            let inside = |p: [f32; 2], r: &Rect| {
                p[0] >= r.x && p[0] <= r.right() && p[1] >= r.y && p[1] <= r.bottom()
            };
            let labels: Vec<_> = sc
                .scene
                .layers
                .iter()
                .flat_map(|l| &l.labels)
                .filter(|l| [sc.fundamental, sc.plot].iter().any(|r| inside(l.pos, r)))
                .filter(|l| !plates.iter().any(|p| inside(l.pos, &p.rect)))
                .collect();
            assert!(labels.len() >= 2, "{w}×{h}");
            for (i, a) in labels.iter().enumerate() {
                let ba = label_box(a);
                assert!(
                    ba.x >= sc.plot.x && ba.right() <= sc.plot.right() + 0.5,
                    "{w}×{h} {unit:?}: {:?} leaves the plot",
                    a.text
                );
                for b in &labels[i + 1..] {
                    assert!(
                        !intersects(ba, label_box(b)),
                        "{w}×{h} {unit:?}: {:?} over {:?}",
                        a.text,
                        b.text
                    );
                }
            }
            // The repeats go first, the window is kept as long as it fits; CLIPPED always.
            assert!(sc.caption.contains("CLIPPED"), "{w}×{h}: {:?}", sc.caption);
            if w >= 400.0 {
                assert!(
                    sc.caption.ends_with("window 8 ms + 87 ms · CLIPPED"),
                    "{w}×{h}: {:?}",
                    sc.caption
                );
            }
        }
    }
}

#[test]
fn lone_valid_points_are_short_lines_and_noise_is_dashed() {
    // H2 alternates: valid at even columns, within the noise at odd ones (a curve hovering
    // at its floor), as on a speaker measured near the noise.
    let mut d = data();
    let s = d.sweep.as_mut().unwrap();
    let h2 = &mut s.harmonics[0].curve;
    for (i, (l, fl)) in h2.level_db.iter_mut().zip(&mut h2.floor_db).enumerate() {
        if l.is_finite() {
            *fl = -70.0;
            *l = if i % 2 == 0 { -50.0 } else { -66.0 };
        }
    }
    let d = read(d);
    let f = grid().centres();
    // Columns closer than the pixels of a 1/4 pane would make dots.
    let size = Viewport::new(420.0, 300.0);
    let sc = distortion_scene(
        Some(SweepView {
            data: &d,
            freqs: &f,
            color: Color::from_rgba8([1, 2, 3, 255]),
            selected: false,
        }),
        &[],
        MISSING,
        &status(),
        &ViewState::default(),
        &Theme::dark(),
        size,
    );
    let y50 = sc.y_axis.mapping.to_px(-50.0);
    let y64 = sc.y_axis.mapping.to_px(-64.0);
    let lines = &sc.scene.layers[1].polylines;
    let solid = lines
        .iter()
        .find(|p| p.stroke.dash.is_none() && p.points.iter().any(|q| (q[1] - y50).abs() < 0.01))
        .expect("H2 valid points");
    let segs = crate::canvas::tests::segments(&solid.points);
    assert!(segs.len() > 10);
    for s in &segs {
        assert_eq!(s.len(), 2, "each lone point is a level across its cell");
        assert!(s[1][0] - s[0][0] > 0.5, "visible length: {s:?}");
        assert_eq!(s[0][1], s[1][1]);
    }
    // The odd columns are the order's bound, dashed: distinguishable from the level.
    let dashed = lines
        .iter()
        .find(|p| {
            p.stroke.dash.is_some()
                && p.stroke.color == order_color(&Theme::dark(), 2).with_alpha(0.6)
        })
        .expect("H2 floor where within the noise");
    assert!(
        dashed
            .points
            .iter()
            .all(|q| !q[1].is_finite() || (q[1] - y64).abs() < 0.01)
    );
    // Cells meet: a lone level and its neighbours' floor share their edges.
    let first = segs[0][1][0];
    assert!(
        dashed.points.iter().any(|q| (q[0] - first).abs() < 0.01),
        "floor cell starts where the level's ends"
    );
}

#[test]
fn runs_join_neighbours_and_widen_lone_points() {
    let xs = [0.0, 10.0, 20.0, 30.0, 40.0];
    let nan = f32::NAN;
    let r = runs(&xs, &[1.0, 2.0, nan, 4.0, nan]);
    assert_eq!(r.len(), 5);
    assert_eq!(r[..2], [[0.0, 1.0], [10.0, 2.0]]);
    assert!(r[2][0].is_nan());
    // A lone point spans its cell, half-way to each neighbour.
    assert_eq!(r[3..], [[25.0, 4.0], [35.0, 4.0]]);
    // At the edge: as wide on the open side as on the other.
    assert_eq!(
        runs(&xs, &[1.0, nan, nan, nan, nan]),
        [[-5.0, 1.0], [5.0, 1.0]]
    );
    assert!(runs(&xs, &[nan; 5]).is_empty());
}

#[test]
fn without_a_sweep_the_view_says_so() {
    let sc = distortion_scene(
        None,
        &[],
        MISSING,
        &status(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(sc.note.as_deref(), Some(MISSING));
    let said = sc.scene.layers.iter().flat_map(|l| &l.labels);
    assert_eq!(said.filter(|l| l.text == MISSING).count(), 1);
    assert!(sc.legend_box.is_none() && sc.plates().is_empty());
    assert!(sc.legend.is_empty());
}

#[test]
fn the_sweep_ir_marks_the_harmonics() {
    let d = data();
    let sc = sweep_ir_scene(
        &d,
        Color::from_rgba8([255, 0, 0, 255]),
        &status(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    )
    .expect("ir");
    assert!(
        sc.origin.starts_with("t = 0 at the arrival 3.32 ms"),
        "{}",
        sc.origin
    );
    let marks: Vec<&str> = sc.scene.layers[2]
        .labels
        .iter()
        .map(|l| l.text.as_str())
        .filter(|t| t.starts_with('H'))
        .collect();
    assert_eq!(marks, ["H2", "H3"]);
    // H2 at −L·ln 2.
    let (s, said) = super::read(&d).unwrap();
    assert!((harmonic_marks(s, said)[0].0 + 400.0 * 2f64.ln()).abs() < 1e-9);
}

/// The sweep's IR view keeps its own time axis and cursor: the IR pane's zoom does not
/// move it, its own does, and its cursor reads the sweep IR.
#[test]
fn the_sweep_ir_has_its_own_axes_and_cursor() {
    use crate::view::{IrAxes, IrMode};
    let d = data();
    let mut view = ViewState::default();
    view.ir.axes.time_ms = Some(Range::new(0.0, 1.0));
    let draw = |view: &ViewState| {
        sweep_ir_scene(
            &d,
            Color::from_rgba8([255, 0, 0, 255]),
            &status(),
            view,
            &Theme::dark(),
            SIZE,
        )
        .expect("ir")
    };
    let sc = draw(&view);
    assert_eq!(sc.x_axis.mapping.range, Range::new(-750.0, 249.0));
    view.distortion.ir = IrAxes {
        time_ms: Some(Range::new(-10.0, 30.0)),
        cursor_ms: Some(0.2),
        ..IrAxes::default()
    };
    view.ir.mode = IrMode::Etc;
    let sc = draw(&view);
    assert_eq!(sc.x_axis.mapping.range, Range::new(-10.0, 30.0));
    let cur = sc.cursor.expect("cursor");
    assert_eq!(cur.text(), "0 ms · 0.0 dB");
    assert!(
        sc.scene.layers[2]
            .labels
            .iter()
            .any(|l| l.text == cur.value),
        "the readout is drawn"
    );
}

/// The response's unresolved ranges shade the fundamental's pane, the harmonics' (wider:
/// a harmonic's cell on the fundamental's axis is its window's cell over its order) the
/// distortion pane; the cursor names the one it is in.
#[test]
fn unresolved_ranges_mark_both_panes() {
    let mut d = data();
    let range = |lo: f64, hi: f64| FreqRange {
        lo_hz: Hz(lo),
        hi_hz: Hz(hi),
    };
    d.sweep.as_mut().unwrap().unresolved = Some(SweepUnresolved {
        response: Unresolved {
            resolution: Resolution::FortyEighth,
            ranges: vec![range(30.0, 45.0)],
        },
        harmonics: Unresolved {
            resolution: Resolution::FortyEighth,
            ranges: vec![range(30.0, 140.0)],
        },
    });
    let f = grid().centres();
    let theme = Theme::dark();
    let view = ViewState {
        cursor_hz: Some(100.0),
        ..ViewState::default()
    };
    let scene = |view: &ViewState| {
        distortion_scene(
            Some(SweepView {
                data: &d,
                freqs: &f,
                color: Color::from_rgba8([1, 2, 3, 255]),
                selected: false,
            }),
            &[],
            MISSING,
            &status(),
            view,
            &theme,
            SIZE,
        )
    };
    let sc = scene(&view);
    let text = |m: &[crate::unresolved::RangeMark]| -> Vec<String> {
        m.iter().map(|m| m.text.clone()).collect()
    };
    assert_eq!(
        text(&sc.unresolved_response),
        ["below 45 Hz: coarser than 1/48 oct (interpolated)"]
    );
    assert_eq!(
        text(&sc.unresolved_harmonics),
        ["below 140 Hz: harmonics coarser than 1/48 oct (interpolated)"]
    );
    let cur = sc.cursor.as_ref().unwrap();
    assert!(
        cur.freq
            .ends_with(" · harmonics coarser than 1/48 oct (interpolated)"),
        "{}",
        cur.freq
    );
    let shades: Vec<_> = sc.scene.layers[0]
        .rects
        .iter()
        .filter(|r| r.color == theme.unresolved_shade)
        .map(|r| r.rect)
        .collect();
    assert_eq!(shades.len(), 2);
    assert!(shades[0].bottom() <= sc.fundamental.bottom() + 0.01);
    assert!(shades[1].y >= sc.plot.y - 0.01);
    assert!(shades[1].w > shades[0].w);

    let off = scene(&ViewState {
        unresolved: false,
        ..view
    });
    assert!(off.unresolved_response.is_empty() && off.unresolved_harmonics.is_empty());
    assert!(!off.cursor.unwrap().freq.contains("coarser"));
}

/// `data()` with the loopback's own H2 4 dB under the measured −40 dB up to 1 kHz and its
/// own H3 valid at −90 dB.
fn with_reference() -> TraceData {
    let mut d = data();
    let f = grid().centres();
    let curve = |level: f32, floor: f32, top: f64| DistortionCurve {
        level_db: f
            .iter()
            .map(|x| if *x <= top { level } else { f32::NAN })
            .collect(),
        floor_db: f
            .iter()
            .map(|x| if *x <= top { floor } else { f32::NAN })
            .collect(),
    };
    d.sweep.as_mut().unwrap().reference_harmonics = Some(vec![
        HarmonicCurve {
            order: 2,
            curve: curve(-44.0, -90.0, 1000.0),
        },
        HarmonicCurve {
            order: 3,
            curve: curve(-90.0, -110.0, 1333.0),
        },
    ]);
    read(d)
}

#[test]
fn the_references_own_orders_are_drawn_dotted_and_hide() {
    let d = with_reference();
    let f = grid().centres();
    let mut view = ViewState {
        cursor_hz: Some(500.0),
        ..ViewState::default()
    };
    let scene = |view: &ViewState| {
        distortion_scene(
            Some(SweepView {
                data: &d,
                freqs: &f,
                color: Color::from_rgba8([1, 2, 3, 255]),
                selected: false,
            }),
            &[],
            MISSING,
            &status(),
            view,
            &Theme::dark(),
            SIZE,
        )
    };
    let sc = scene(&view);
    let names: Vec<&str> = sc.legend.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "1083 sweep",
            "H2",
            "H3",
            "THD",
            "reference",
            "< floor+6 dB",
            "noise"
        ]
    );
    assert_eq!(sc.legend[4].mark, LegendMark::Dotted);
    // Each reference order dotted, faint, in its order's colour, at its own level.
    let at = |db: f64| sc.y_axis.mapping.to_px(db);
    let on = |p: &Polyline, y: f32| p.points.iter().all(|q| (q[1] - y).abs() < 0.01);
    let data_layer = &sc.scene.layers[1];
    for (order, db) in [(2u8, -44.0), (3, -90.0)] {
        let r = data_layer
            .polylines
            .iter()
            .find(|p| p.clip == Some(sc.plot) && on(p, at(db)))
            .unwrap_or_else(|| panic!("reference H{order}"));
        assert_eq!(
            r.stroke.color,
            order_color(&Theme::dark(), order).with_alpha(0.45)
        );
        assert!(r.stroke.dash.is_some_and(|d| d.on < 2.0), "dotted");
    }
    let cur = sc.cursor.as_ref().expect("cursor");
    let row = |n: &str| cur.rows.iter().find(|r| r.0 == n).map(|r| r.1.clone());
    assert_eq!(row("reference H2").as_deref(), Some("−44.0 dB"));
    assert_eq!(row("reference H3").as_deref(), Some("−90.0 dB"));
    // H2 within 6 dB of the loopback's own: the note, in the pane at its full length.
    assert_eq!(sc.near_reference.len(), 1);
    assert!(
        sc.near_reference[0].starts_with("H2 within 6 dB of reference H2 at "),
        "{}",
        sc.near_reference[0]
    );
    let texts: Vec<&str> = sc.scene.layers[2]
        .labels
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert!(texts.contains(&sc.near_reference[0].as_str()), "{texts:?}");

    // Hidden: no lines, no legend mark, no readout; the note stays (it is about the
    // measurement).
    view.distortion.reference = false;
    let hidden = scene(&view);
    let names: Vec<&str> = hidden.legend.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["1083 sweep", "H2", "H3", "THD", "< floor+6 dB", "noise"]
    );
    let in_plot = |sc: &DistortionScene| {
        sc.scene.layers[1]
            .polylines
            .iter()
            .filter(|p| p.clip == Some(sc.plot))
            .count()
    };
    assert_eq!(in_plot(&sc), in_plot(&hidden) + 2);
    let cur = hidden.cursor.as_ref().expect("cursor");
    assert!(!cur.rows.iter().any(|r| r.0.starts_with("reference")));
    assert_eq!(hidden.near_reference, sc.near_reference);
    assert_eq!(reference_toast(false), "reference harmonics hidden");
    assert_eq!(reference_toast(true), "reference harmonics shown");
}

#[test]
fn a_sweep_without_the_references_own_orders_draws_no_reference() {
    let d = data();
    let f = grid().centres();
    let sc = distortion_scene(
        Some(SweepView {
            data: &d,
            freqs: &f,
            color: Color::from_rgba8([1, 2, 3, 255]),
            selected: false,
        }),
        &[],
        MISSING,
        &status(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert!(!sc.legend.iter().any(|e| e.name == REFERENCE));
    assert!(sc.near_reference.is_empty());
}
