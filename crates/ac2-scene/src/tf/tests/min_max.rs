use super::extremes::comb_cols;
use super::*;
use crate::min_max::MinMax;

fn scene(t: TfTrace<'_>) -> TfScene {
    transfer_scene(
        &[t],
        &DisplayCache::default(),
        &Status::default(),
        &ViewState {
            cursor_hz: Some(1000.0),
            ..ViewState::default()
        },
        &Theme::dark(),
        SIZE,
    )
}

fn bands(s: &TfScene) -> Vec<&crate::primitives::Band> {
    s.scene.layers.iter().flat_map(|l| &l.bands).collect()
}

/// The band is drawn once, in the magnitude pane alone, with the curve's offset, in the
/// curve's colour and fainter; the plates read as without it.
#[test]
fn the_band_is_the_magnitudes_alone() {
    let c = comb_cols();
    let mut mm = MinMax::default();
    mm.update(&c.mag, None);
    let lower: Vec<f32> = c.mag.iter().map(|m| m - 4.0).collect();
    mm.update(&lower, None);
    let plain = scene(TfTrace {
        offset_db: 2.0,
        ..trace(&c, TraceKey::Live(MeasId(1)), 0.0)
    });
    let with = scene(TfTrace {
        offset_db: 2.0,
        min_max: Some(&mm),
        ..trace(&c, TraceKey::Live(MeasId(1)), 0.0)
    });
    assert_eq!(plain.panes.len(), 3, "magnitude, phase, coherence");
    assert_eq!(bands(&with).len(), bands(&plain).len() + 1);
    let n = with.traces[0].freqs.len();
    let edges = mm.edges(n, 2.0).expect("edges");
    assert_eq!(
        edges.get(5),
        (f64::from(c.mag[5]) - 2.0, f64::from(c.mag[5]) + 2.0)
    );
    let band = bands(&with)
        .into_iter()
        .find(|b| !bands(&plain).contains(b))
        .expect("the new band");
    assert_eq!(with.panes[0].kind, TfPaneKind::Magnitude);
    // Each point's edges are a column's, with the curve's offset.
    let ym = with.panes[0].y_axis.mapping;
    for p in band.points.iter().filter(|p| p.y0.is_finite()) {
        assert!((0..n).any(|j| ym.to_px(edges.get(j).0) == p.y0), "{p:?}");
        assert!((0..n).any(|j| ym.to_px(edges.get(j).1) == p.y1), "{p:?}");
    }
    let mag = with.panes[0].plot;
    assert!(
        band.points
            .iter()
            .all(|p| !p.y0.is_finite() || p.y0 <= mag.bottom() + 1.0)
    );
    let colour = with.traces[0].color;
    assert_eq!(band.color, colour.with_alpha(Theme::dark().fill_alpha));
    // No plate gains or loses a row; the curve's row names its band.
    assert_eq!(
        with.legend.iter().map(|l| &l.text).collect::<Vec<_>>(),
        plain
            .legend
            .iter()
            .map(|l| format!("{} · min/max", l.text))
            .collect::<Vec<_>>()
            .iter()
            .collect::<Vec<_>>()
    );
    assert_eq!(
        format!("{:?}", with.cursor.as_ref().map(|r| &r.rows)),
        format!("{:?}", plain.cursor.as_ref().map(|r| &r.rows))
    );
}

/// A band kept on another grid (the resolution changed under it) is not drawn: its keeper
/// starts it over with the next frame.
#[test]
fn a_band_of_another_grid_is_not_drawn() {
    let c = comb_cols();
    let mut mm = MinMax::default();
    mm.update(&c.mag[1..], None);
    let s = scene(TfTrace {
        min_max: Some(&mm),
        ..trace(&c, TraceKey::Live(MeasId(1)), 0.0)
    });
    let plain = scene(trace(&c, TraceKey::Live(MeasId(1)), 0.0));
    assert_eq!(bands(&s).len(), bands(&plain).len());
}
