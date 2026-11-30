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
    assert_eq!(format!("{:?}", s.legend), format!("{:?}", plain.legend));

    t.style = SpectrumStyle::Line;
    t.quantity = Quantity::Band;
    let line = spectrum_scene(&[t], &Status::default(), &view, &Theme::dark(), SIZE);
    let b = line.scene.layers.iter().flat_map(|l| &l.bands).count();
    assert_eq!(b, 1, "one band under the line");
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
