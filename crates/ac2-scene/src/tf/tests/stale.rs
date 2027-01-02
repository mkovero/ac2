//! A curve part of which is from before a pause of the signal: that part dimmed in every
//! pane, its edge drawn and named, and the cursor saying its age where it reads it.

use super::*;
use crate::stale::{Age, Part};

/// 48 columns each side of 1 kHz, at 1/12 octave; stale below 350 Hz.
fn lows_stale(c: &Cols, age: Age) -> TfTrace<'_> {
    TfTrace {
        stale: vec![Part {
            lo_hz: 7.8,
            hi_hz: 350.0,
            age,
        }],
        ..trace(c, TraceKey::Live(MeasId(1)), 0.0)
    }
}

fn drawn(t: TfTrace<'_>, view: &ViewState) -> TfScene {
    transfer_scene(
        &[t],
        &DisplayCache::default(),
        &Status::default(),
        view,
        &Theme::dark(),
        SIZE,
    )
}

fn at(hz: f64) -> ViewState {
    ViewState {
        cursor_hz: Some(hz),
        ..ViewState::default()
    }
}

/// The edge lines under the curves: dashed, in the curve's colour.
fn edges(s: &TfScene) -> Vec<f32> {
    let color = Theme::dark().trace_color(0);
    s.scene.layers[0]
        .polylines
        .iter()
        .filter(|p| p.stroke.color == color && p.stroke.dash.is_some())
        .map(|p| p.points[0][0])
        .collect()
}

fn edge_labels(s: &TfScene) -> Vec<&str> {
    let labels = s.scene.layers[0].labels.iter().map(|l| l.text.as_str());
    labels
        .filter(|t| t.to_lowercase().contains("stale"))
        .collect()
}

#[test]
fn the_stale_part_is_dimmed_edged_and_named_in_every_pane() {
    let c = cols(97);
    let s = drawn(lows_stale(&c, Age::Now(12.2)), &at(100.0));
    assert_eq!(s.panes.len(), 3);
    assert_eq!(s.legend[0].text, "m1 · ref · STALE 12 s below 350 Hz");
    assert!(!s.legend[0].stale, "part of it is new");
    let edge = s.x_axis.mapping.to_px(350.0);
    let dim = Theme::dark().stale_alpha;
    for p in &s.panes {
        let line = s.scene.layers[1]
            .polylines
            .iter()
            .find(|l| l.clip == Some(p.plot) && !l.alpha.is_empty())
            .unwrap_or_else(|| panic!("{:?}", p.kind));
        for (x, a) in line.points.iter().zip(&line.alpha) {
            let want = if x[0] <= edge { dim } else { 1.0 };
            assert!((a - want).abs() < 1e-6, "{:?} at {x:?}: {a}", p.kind);
        }
        assert!(line.points.iter().any(|x| x[0] < edge));
    }
    assert_eq!(edges(&s), vec![edge; 3], "one in each pane");
    assert_eq!(edge_labels(&s), ["STALE 12 s"]);

    let rows = |s: &TfScene| s.cursor.as_ref().expect("cursor").rows[0].stale.clone();
    assert_eq!(rows(&s).as_deref(), Some("STALE 12 s"));
    let labels = &s.scene.layers[2].labels;
    let row = labels.iter().find(|l| l.text.ends_with("  STALE 12 s"));
    let row = row.expect("the cursor's row says it");
    assert_eq!(row.color.a, 1.0, "said in words, the value stays readable");
    let s = drawn(lows_stale(&c, Age::Now(12.2)), &at(1000.0));
    assert_eq!(rows(&s), None);
}

/// Old and of low coherence at once, the curve fades no further than for the coherence alone.
#[test]
fn a_stale_part_of_low_coherence_stays_in_sight() {
    let mut c = cols(97);
    c.coh[10] = 0.0;
    let s = drawn(lows_stale(&c, Age::Now(12.2)), &ViewState::default());
    let mag = &s.scene.layers[1].polylines[0];
    assert_eq!(mag.alpha[10], 0.15);
    assert_eq!(mag.alpha[11], Theme::dark().stale_alpha);
}

#[test]
fn a_captured_part_says_the_age_at_capture() {
    let c = cols(97);
    let s = drawn(lows_stale(&c, Age::AtCapture(12.0)), &at(100.0));
    assert_eq!(
        s.legend[0].text,
        "m1 · ref · stale 12 s at capture below 350 Hz"
    );
    assert_eq!(edge_labels(&s), ["stale 12 s at capture"]);
}

/// Stale over its whole width the curve dims like a late one, its row too, without an edge:
/// there is nothing on its other side.
#[test]
fn a_wholly_stale_curve_has_no_edge() {
    let c = cols(97);
    let mut t = lows_stale(&c, Age::Now(12.2));
    t.stale[0].hi_hz = 21_600.0;
    let s = drawn(t, &at(100.0));
    assert_eq!(s.legend[0].text, "m1 · ref · STALE 12 s");
    assert!(s.legend[0].stale);
    assert_eq!((edges(&s).len(), edge_labels(&s).len()), (0, 0));
}

/// Two stages paused together, a tenth of a second apart by their block timing and a rounding
/// error apart on the axis: one part, one edge, one age.
#[test]
fn stages_paused_together_have_no_edge_between_them() {
    let c = cols(97);
    for (a, b, said) in [
        (Age::Now(15.1), Age::Now(15.0), "STALE 15 s"),
        (
            Age::AtCapture(8.4),
            Age::AtCapture(8.3),
            "stale 8.4 s at capture",
        ),
    ] {
        let mut t = lows_stale(&c, a);
        t.stale.push(Part {
            lo_hz: 350f64.next_up(),
            hi_hz: 1500.0,
            age: b,
        });
        let s = drawn(t, &at(100.0));
        assert_eq!(edges(&s), vec![s.x_axis.mapping.to_px(1500.0); 3]);
        assert_eq!(edge_labels(&s), [said]);
    }
}

/// Averages that hold audio of two different pauses: the edge between them stands, each
/// side's age beside it.
#[test]
fn parts_of_different_ages_keep_the_edge_between_them() {
    let c = cols(97);
    for lo_hz in [350.0, 350f64.next_up()] {
        let mut t = lows_stale(&c, Age::Now(15.0));
        t.stale.push(Part {
            lo_hz,
            hi_hz: 1500.0,
            age: Age::Now(7.0),
        });
        let s = drawn(t, &at(100.0));
        let x = |hz| s.x_axis.mapping.to_px(hz);
        let want = [[x(350.0); 3], [x(1500.0); 3]].concat();
        assert_eq!(edges(&s), want, "{lo_hz}");
        assert_eq!(edge_labels(&s), ["STALE 15 s", "STALE 7.0 s"]);
    }
}

/// Stages of about one age that touch are one part, named by the oldest.
#[test]
fn stages_that_touch_share_one_edge() {
    let c = cols(97);
    let mut t = lows_stale(&c, Age::Now(14.0));
    t.stale[0].hi_hz = 200.0;
    t.stale.push(Part {
        lo_hz: 200.0,
        hi_hz: 800.0,
        age: Age::Now(13.9),
    });
    let s = drawn(t, &at(100.0));
    assert_eq!(edges(&s), vec![s.x_axis.mapping.to_px(800.0); 3]);
    assert_eq!(edge_labels(&s), ["STALE 14 s"]);
}
