use super::*;
use crate::min_max::MinMax;

fn bands(s: &SpectrumScene) -> Vec<&crate::primitives::Band> {
    s.scene.layers.iter().flat_map(|l| &l.bands).collect()
}

/// Bars: the band is flat across each band, from the lowest to the highest level shown,
/// with the curve's offset; a line: one band under it. The legend reads as without it.
#[test]
fn the_band_follows_the_style_and_the_offset() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let mut mm = MinMax::default();
    mm.update(&level, None);
    mm.update(&vec![-30.0f32; f.len()], None);
    let view = ViewState::default();
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.offset_db = 3.0;
    let plain = spectrum_scene(
        &[t.clone()],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    t.min_max = Some(&mm);
    let s = spectrum_scene(
        &[t.clone()],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(bands(&s).len(), bands(&plain).len() + 1);
    let band = bands(&s)
        .into_iter()
        .find(|b| !bands(&plain).contains(b))
        .expect("the band");
    let ym = s.y_axis.mapping;
    let (lo, hi) = (ym.to_px(-37.0), ym.to_px(-27.0));
    assert!(band.points.iter().filter(|p| p.y0.is_finite()).count() >= 2 * 30);
    assert!(
        band.points
            .iter()
            .filter(|p| p.y0.is_finite())
            .all(|p| (p.y0 - lo).abs() < 1e-3 && (p.y1 - hi).abs() < 1e-3)
    );
    assert_eq!(
        band.color,
        Color::WHITE.with_alpha(Theme::dark().fill_alpha)
    );
    // The row names the band drawn in the curve's colour, and a held line beside it.
    assert_eq!(plain.legend[0].text, "RTA · offset +3.0 dB");
    assert_eq!(s.legend[0].text, "RTA · offset +3.0 dB · min/max");
    let held = SpectrumTrace {
        peak: Some(&level),
        ..t.clone()
    };
    let h = spectrum_scene(&[held], &Status::default(), &view, &Theme::dark(), SIZE);
    assert_eq!(
        h.legend[0].text,
        "RTA · offset +3.0 dB · peak hold · min/max"
    );

    t.style = SpectrumStyle::Line;
    t.quantity = Quantity::Band;
    let line = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let b = line.scene.layers.iter().flat_map(|l| &l.bands).count();
    assert_eq!(b, 1, "one band under the line");
}

/// Over a filled curve the band is shaded stronger than the fill and edged by a thin line at
/// its low and its high edge, so it does not read as more fill.
#[test]
fn over_a_fill_the_band_is_stronger_and_edged() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let mut mm = MinMax::default();
    mm.update(&level, None);
    mm.update(&vec![-30.0f32; f.len()], None);
    let view = ViewState::default();
    let theme = Theme::dark();
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.style = SpectrumStyle::Fill;
    t.quantity = Quantity::Band;
    let plain = spectrum_scene(&[t.clone()], &Status::default(), &view, &theme, SIZE);
    t.min_max = Some(&mm);
    let s = spectrum_scene(&[t], &Status::default(), &view, &theme, SIZE);
    let fill = bands(&plain)[0];
    let band = bands(&s)
        .into_iter()
        .find(|b| b.points.iter().any(|p| p.y1 < s.plot.bottom()))
        .expect("the band");
    assert_ne!(band.color, fill.color);
    assert!(band.color.a > 2.0 * fill.color.a, "{band:?} vs {fill:?}");

    let lines = |sc: &SpectrumScene| -> Vec<crate::primitives::Polyline> {
        sc.scene
            .layers
            .iter()
            .flat_map(|l| l.polylines.clone())
            .collect()
    };
    let (before, after) = (lines(&plain), lines(&s));
    assert_eq!(after.len(), before.len() + 2, "a line at each edge");
    let ym = s.y_axis.mapping;
    let edges: Vec<_> = after.iter().filter(|l| !before.contains(l)).collect();
    for (edge, db) in edges.iter().zip([-40.0, -30.0]) {
        let y = ym.to_px(db);
        assert!(edge.stroke.width < theme.trace_width);
        let shown: Vec<_> = edge.points.iter().filter(|p| p[1].is_finite()).collect();
        assert!(shown.len() >= 30);
        assert!(shown.iter().all(|p| (p[1] - y).abs() < 1e-3), "{db} dB");
    }
}

/// Off (`None`), or kept on another grid: no band.
#[test]
fn no_band_when_off_or_of_another_grid() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let mut mm = MinMax::default();
    mm.update(&level[1..], None);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    let view = ViewState::default();
    let off = spectrum_scene(
        &[t.clone()],
        &Status::default(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    t.min_max = Some(&mm);
    let other = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    assert_eq!(bands(&off).len(), bands(&other).len());
}
