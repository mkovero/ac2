use super::*;
use crate::axis::{Range, Scale};

#[test]
fn extremes_grow_both_ways() {
    let mut m = MinMax::default();
    m.update(&[0.0, -3.0, f32::NAN], None);
    m.update(&[2.0, -6.0, 1.0], None);
    m.update(&[1.0, -4.0, f32::NAN], None);
    assert_eq!(m.lo()[..2], [0.0, -6.0]);
    assert_eq!(m.hi()[..2], [2.0, -3.0]);
    // A column shown once is a band of no width, not a gap.
    assert_eq!((m.lo()[2], m.hi()[2]), (1.0, 1.0));
}

#[test]
fn an_invalid_column_adds_nothing() {
    let mut m = MinMax::default();
    let bad = ValidityMask::SETTLING;
    m.update(&[0.0, 0.0], Some(&[ValidityMask::NONE, bad]));
    m.update(&[-9.0, 5.0], Some(&[bad, ValidityMask::NONE]));
    assert_eq!(m.lo(), [0.0, 5.0]);
    assert_eq!(m.hi(), [0.0, 5.0]);
}

#[test]
fn a_new_grid_starts_over() {
    let mut m = MinMax::default();
    m.update(&[10.0, -10.0], None);
    m.update(&[0.0, 0.0, 0.0], None);
    assert_eq!(m.lo(), [0.0; 3]);
    assert_eq!(m.hi(), [0.0; 3]);
    // Edges for a curve on another grid are not this curve's.
    assert!(m.edges(2, 0.0).is_none());
    assert_eq!(m.edges(3, 1.5).expect("same grid").get(0), (1.5, 1.5));
}

/// A band kept with the `(lo, hi)` of each column (NaN: never shown).
fn kept(edges: &[(f32, f32)]) -> MinMax {
    let mut m = MinMax::default();
    m.update(&edges.iter().map(|e| e.0).collect::<Vec<_>>(), None);
    m.update(&edges.iter().map(|e| e.1).collect::<Vec<_>>(), None);
    m
}

fn ym() -> Mapping {
    Mapping::new(Range::new(-20.0, 20.0), Scale::Linear, 400.0, 0.0)
}

fn plot() -> Rect {
    Rect::new(0.0, 0.0, 1000.0, 400.0)
}

#[test]
fn a_pixel_spans_every_column_in_it() {
    // Three columns in pixel 10, one in pixel 11: the first pixel spans the lowest low and
    // the highest high of its three.
    let xs = [10.1, 10.4, 10.8, 11.2];
    let m = kept(&[(-2.0, 2.0), (-10.0, 0.0), (0.0, 8.0), (f32::NAN, f32::NAN)]);
    let edges = m.edges(4, 0.0).expect("edges");
    let b = band(&xs, edges, &ym(), Color::WHITE, plot()).expect("a band");
    assert_eq!(b.points.len(), 2);
    let m = ym();
    assert_eq!(b.points[0].y0, m.to_px(-10.0));
    assert_eq!(b.points[0].y1, m.to_px(8.0));
    assert!(b.points[1].y0.is_nan(), "a gap where nothing was shown");
}

#[test]
fn nothing_shown_is_no_band() {
    let m = kept(&[(f32::NAN, f32::NAN); 3]);
    let edges = m.edges(3, 0.0).expect("edges");
    assert!(band(&[1.0, 2.0, 3.0], edges, &ym(), Color::WHITE, plot()).is_none());
}

#[test]
fn a_bar_band_is_flat_across_its_band() {
    let xm = Mapping::new(Range::new(20.0, 20_000.0), Scale::Log, 0.0, 1000.0);
    let m = kept(&[(-3.0, 3.0), (f32::NAN, f32::NAN)]);
    let b = stepped(
        &[(100.0, 125.0), (125.0, 160.0)],
        m.edges(2, 0.0).expect("edges"),
        (&xm, &ym()),
        Color::WHITE,
        plot(),
    )
    .expect("a band");
    assert_eq!(b.points.len(), 4);
    assert_eq!(b.points[0].y0, b.points[1].y0);
    assert_eq!(b.points[0].x, xm.to_px(100.0));
    assert_eq!(b.points[1].x, xm.to_px(125.0));
    assert!(b.points[2].y0.is_nan());
}
