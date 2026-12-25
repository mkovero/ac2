use super::*;
use ac2_proto::units::Hz;

/// A mark takes the level of the curve it is shown on, and none where the curve has none.
#[test]
fn marks_read_the_curve_they_stand_on() {
    let at = |freq: f64, column: u32| PeakAt {
        freq: Hz(freq),
        column,
    };
    let peaks = CurvePeaks {
        max: vec![at(1001.0, 2), at(100.0, 0), at(9000.0, 7)],
        min: vec![at(500.0, 1), at(4000.0, 3)],
        comb: None,
    };
    let m = Marks::of(&peaks, &[-20.0, -60.0, -10.0, f32::NAN]);
    let read = |p: &[Peak]| p.iter().map(|p| (p.freq_hz, p.level)).collect::<Vec<_>>();
    assert_eq!(read(m.tracked().max), [(1001.0, -10.0), (100.0, -20.0)]);
    assert_eq!(read(m.tracked().min), [(500.0, -60.0)]);
}

/// Maxima found among columns `shown` of `v` on a linear axis, rounded to the column.
fn linear_maxima(v: &[f64], shown: std::ops::Range<usize>) -> Vec<f64> {
    let xs: Vec<f64> = (0..v.len()).map(|i| i as f64).collect();
    let found = find_extremes_linear(&xs, v, shown, Extreme::Max, 0.5, 3.0);
    let mut at: Vec<f64> = found.iter().map(|p| p.freq_hz.round()).collect();
    at.sort_by(f64::total_cmp);
    at
}

/// On a linear axis the column just off each edge of the view is the curve going on: a
/// shown column at the edge that beats it is a maximum, one still rising into the edge (the
/// curve higher off view) is none, and nothing off view is reported.
#[test]
fn a_linear_view_edge_is_judged_on_the_curve_beyond_it() {
    // Shown 2..7 of 9. Lower off view at both edges: the edge columns are maxima.
    let v = [-20.0, -30.0, -10.0, -30.0, -5.0, -30.0, -12.0, -30.0, -20.0];
    assert_eq!(linear_maxima(&v, 2..7), vec![2.0, 4.0, 6.0]);
    // Higher off view at both edges: the curve rises into them, and the maxima off view
    // are not the view's.
    let v = [-20.0, -2.0, -10.0, -30.0, -5.0, -30.0, -12.0, -1.0, -20.0];
    assert_eq!(linear_maxima(&v, 2..7), vec![4.0]);
}

/// The curve's own first and last columns, with no neighbour to beat, may be maxima.
#[test]
fn a_linear_curves_own_ends_may_be_maxima() {
    let v = [-10.0, -30.0, -5.0, -30.0, -12.0];
    assert_eq!(linear_maxima(&v, 0..5), vec![0.0, 2.0, 4.0]);
    let v = [-30.0, -10.0, -5.0, -10.0, -30.0];
    assert_eq!(linear_maxima(&v, 0..5), vec![2.0], "rising from the ends");
}

/// An impulse response of 200 000 samples, its arrivals in the first thousand and silence
/// (−∞) after: finding them reads each side only until it falls, so the columns read stay
/// within a few per sample, however long the silence behind each arrival.
#[test]
fn a_long_silent_tail_is_not_walked_once_per_arrival() {
    let n = 200_000;
    let xs: Vec<f64> = (0..n).map(|i| f64::from(i as u32)).collect();
    let v: Vec<f64> = (0..n)
        .map(|i| {
            if i < 1000 {
                // A decaying comb: a local maximum every 4 samples.
                -(i as f64) * 0.05 - if i % 4 == 0 { 0.0 } else { 10.0 }
            } else {
                f64::NEG_INFINITY
            }
        })
        .collect();
    VISITS.with(|c| c.set(0));
    let found = find_extremes_linear(&xs, &v, 0..n, Extreme::Max, 1.0, 3.0);
    let visits = VISITS.with(std::cell::Cell::get);
    assert!(found.len() > 200, "{}", found.len());
    assert!(visits < 4 * 1000, "{visits} columns read");
}
