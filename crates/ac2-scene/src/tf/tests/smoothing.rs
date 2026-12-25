//! A smoothed transfer function (served smoothed): the cursor, its mark and the tracked
//! peaks and dips read each pane's curve where it is drawn.

use super::*;
use crate::view::PlotChrome;

/// A served 1/3-octave-smoothed response on 1/12 octave: a +6 dB hill at 1 kHz, a −12 dB dip at 5.7 kHz, a phase
/// falling 30° an octave, coherence falling away from 1 kHz.
fn smoothed_cols() -> Cols {
    let mut c = cols(100);
    let oct: Vec<f64> = c.freqs.iter().map(|f| (f / 1000.0).log2()).collect();
    c.mag = oct
        .iter()
        .map(|o| (6.0 * (-o * o).exp() - 12.0 * (-(o - 2.5) * (o - 2.5) * 4.0).exp()) as f32)
        .collect();
    c.phase = oct.iter().map(|o| (-30.0 * o) as f32).collect();
    c.coh = oct
        .iter()
        .map(|o| (0.98 - 0.05 * o.abs()).max(0.3) as f32)
        .collect();
    c
}

/// The level `points` stands at over `x`, through `ym`.
fn drawn_at(points: &[[f32; 2]], x: f32, ym: &crate::axis::Mapping) -> f64 {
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
        .expect("the line runs over x");
    ym.from_px(y)
}

/// The number a reading starts with: `+5.8 dB` → 5.8, `−30.0°` → −30.0, `0.95` → 0.95.
fn number(text: &str) -> f64 {
    let t = text.replace('−', "-").replace('+', "");
    let n: String = t
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '.')
        .collect();
    n.parse()
        .unwrap_or_else(|_| panic!("no number in {text:?}"))
}

#[test]
fn a_smoothed_transfer_reads_each_pane_where_it_is_drawn() {
    let c = smoothed_cols();
    let mut t = trace(&c, TraceKey::Live(MeasId(1)), 0.0);
    t.smoothing = Some(Smoothing {
        fraction: SmoothingFraction::Third,
        mode: SmoothingMode::MagnitudePhase,
    });
    t = crate::served_tests::tracking(t);
    for k in [40usize, 50, 57, 79] {
        let hz = c.freqs[k];
        let v = ViewState {
            cursor_hz: Some(hz),
            cursor_mark_hz: Some(1000.0),
            chrome: PlotChrome::Full,
            ..ViewState::default()
        };
        let s = transfer_scene(
            std::slice::from_ref(&t),
            &DisplayCache::default(),
            &Status::default(),
            &v,
            &Theme::dark(),
            SIZE,
        );
        let x = s.x_axis.mapping.to_px(hz);
        let lines = &s.scene.layers[1].polylines;
        let row = &s.cursor.as_ref().expect("cursor").rows[0];
        // Each pane's resolution: the rounding of the text and a pixel of its axis.
        for (pane, said, line) in [
            (0, &row.magnitude, &lines[0]),
            (1, &row.phase, &lines[1]),
            (2, &row.coherence, &lines[2]),
        ] {
            let ym = s.panes[pane].y_axis.mapping;
            let drawn = drawn_at(&line.points, x, &ym);
            let tol = 0.05 + ym.range.span() / f64::from(s.panes[pane].plot.h);
            assert!(
                (number(said) - drawn).abs() <= tol,
                "{:?} at {hz:.0} Hz says {said}, drawn at {drawn:.3}",
                s.panes[pane].kind
            );
        }
        let mag = &s.panes[0];
        let ym = mag.y_axis.mapping;
        let tol = 0.05 + ym.range.span() / f64::from(mag.plot.h);
        let m = s.mark.as_ref().expect("mark");
        let delta = number(m.lines[1].split(" · ").nth(1).expect("Δ level"));
        let rise = drawn_at(&lines[0].points, x, &ym)
            - drawn_at(&lines[0].points, s.x_axis.mapping.to_px(1000.0), &ym);
        assert!((delta - rise).abs() <= tol, "{} vs {rise:.2}", m.lines[1]);
        let ex = s.extremes.as_ref().expect("tracked");
        assert!(!ex.max.is_empty() && !ex.min.is_empty());
        for r in ex.max.iter().chain(&ex.min) {
            let drawn = drawn_at(&lines[0].points, s.x_axis.mapping.to_px(r.freq_hz), &ym);
            assert!((r.level - drawn).abs() <= tol, "{} at {drawn:.2}", r.text);
        }
    }
}
