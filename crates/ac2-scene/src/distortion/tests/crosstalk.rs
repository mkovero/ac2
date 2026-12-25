//! A sweep's crosstalk inputs: a curve each in the lower plot, in its own colour after the
//! orders', dashed at its floor where it is under it; a legend row and a cursor row each.

use super::*;

/// `data()` with crosstalk from "pupu in 6" at −86.2 dB (floor −101.3 dB) up to 1 kHz and
/// within its noise (floor −95 dB) above.
fn with_crosstalk() -> TraceData {
    let mut d = data();
    let f = grid().centres();
    d.sweep.as_mut().unwrap().crosstalk = vec![CrosstalkCurve {
        input: 32_773,
        name: "pupu in 6".into(),
        mic: None,
        mic_curve: None,
        curve: DistortionCurve {
            level_db: f
                .iter()
                .map(|x| if *x <= 1000.0 { -86.2 } else { -97.0 })
                .collect(),
            floor_db: f
                .iter()
                .map(|x| if *x <= 1000.0 { -101.3 } else { -95.0 })
                .collect(),
        },
    }];
    read(d)
}

fn scene(d: &TraceData, view: &ViewState) -> DistortionScene {
    let f = grid().centres();
    distortion_scene(
        Some(SweepView {
            data: d,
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
}

#[test]
fn a_crosstalk_input_has_a_legend_row_and_a_cursor_row() {
    let d = with_crosstalk();
    let mut view = ViewState {
        cursor_hz: Some(500.0),
        ..ViewState::default()
    };
    let sc = scene(&d, &view);
    let names: Vec<&str> = sc.legend.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "1083 sweep",
            "H2",
            "H3",
            "THD",
            "crosstalk pupu in 6",
            "< floor+6 dB",
            "noise"
        ]
    );
    let theme = Theme::dark();
    let s = d.sweep.as_ref().unwrap();
    let color = crosstalk_color(&theme, s, 0);
    assert_eq!(sc.legend[4].color, color);
    for o in [0, 2, 3] {
        assert_ne!(color, order_color(&theme, o));
    }
    let row = |sc: &DistortionScene| {
        sc.cursor
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .find(|(n, _)| n == "xtalk pupu in 6")
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(row(&sc), "\u{2212}86.2 dB");
    view.cursor_hz = Some(2000.0);
    assert_eq!(row(&scene(&d, &view)), "< \u{2212}89.0 dB");
    // The unit toggle applies, as to the orders.
    view.cursor_hz = Some(500.0);
    view.distortion.unit = DistortionUnit::Percent;
    assert_eq!(row(&scene(&d, &view)), percent_text(-86.2));
}

/// An undriven input of digital silence reads level and floor at the ETC's floor: its
/// cursor row reads no value, not `< −200.0 dB`.
#[test]
fn a_silent_crosstalk_input_reads_no_value_at_the_cursor() {
    let mut d = with_crosstalk();
    let n = grid().centres().len();
    let silent = CROSSTALK_SILENT_DB as f32;
    d.sweep.as_mut().unwrap().crosstalk[0].curve = DistortionCurve {
        level_db: vec![silent; n],
        floor_db: vec![silent; n],
    };
    let d = read(d);
    let view = ViewState {
        cursor_hz: Some(500.0),
        ..ViewState::default()
    };
    let sc = scene(&d, &view);
    let rows = &sc.cursor.as_ref().unwrap().rows;
    let row = rows.iter().find(|(n, _)| n == "xtalk pupu in 6").unwrap();
    assert_eq!(row.1, format::NO_VALUE);
}

#[test]
fn a_crosstalk_curve_is_solid_where_valid_and_dashed_at_its_bound() {
    let d = with_crosstalk();
    let sc = scene(&d, &ViewState::default());
    let color = crosstalk_color(&Theme::dark(), d.sweep.as_ref().unwrap(), 0);
    let mine: Vec<_> = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|p| p.stroke.color == color || p.stroke.color == color.with_alpha(0.6))
        .collect();
    let solid = mine
        .iter()
        .find(|p| p.stroke.dash.is_none())
        .expect("solid");
    let dashed = mine
        .iter()
        .find(|p| p.stroke.dash.is_some())
        .expect("dashed");
    let x1k = sc.x_axis.mapping.to_px(1000.0);
    // Valid up to 1 kHz, at its floor above (cells straddle the column).
    assert!(solid.points.iter().all(|p| p[0] <= x1k + 30.0));
    assert!(dashed.points.iter().all(|p| p[0] >= x1k - 30.0));
    let y = |db: f64| sc.y_axis.mapping.to_px(db);
    assert!(solid.points.iter().all(|p| (p[1] - y(-86.2)).abs() < 0.5));
    assert!(dashed.points.iter().all(|p| (p[1] - y(-89.0)).abs() < 0.5));
}

#[test]
fn the_summary_reads_each_crosstalk_input() {
    let d = with_crosstalk();
    let f = grid().centres();
    let sum = summary(
        d.sweep.as_ref().unwrap(),
        d.sweep_readings.as_ref().unwrap(),
    );
    assert_eq!(sum.crosstalk.len(), 1);
    let x = &sum.crosstalk[0];
    assert_eq!((x.input, x.name.as_str()), (32_773, "pupu in 6"));
    assert_eq!(x.at.len(), 1);
    assert_eq!(x.at[0].0, 1000.0);
    assert!(matches!(x.at[0].1, Reading::Level(v) if (v + 86.2).abs() < 1e-4));
    let (hz, db) = x.max.unwrap();
    assert!(hz <= 1000.0 && (db + 86.2).abs() < 1e-4);
    let above = f.iter().filter(|x| **x > 1000.0).count();
    assert_eq!((x.below, x.measured), (above, f.len()));
    let (lo, hi) = x.below_span.unwrap();
    assert!(lo > 1000.0 && hi == *f.last().unwrap());
}
