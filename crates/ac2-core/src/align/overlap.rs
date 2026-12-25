//! Where two systems overlap, read from their magnitudes: the band an alignment is offered.

/// How far apart in level two curves may be and still overlap, dB: within 6 dB a sum can
/// gain or lose more than 3.5 dB by phase, so their alignment matters there.
pub const OVERLAP_DB: f64 = 6.0;
/// How far below its own peak a curve still counts as playing, dB.
pub const PLAYING_DB: f64 = 20.0;
/// The fewest columns in a row that make a band.
const FEWEST: usize = 3;

/// `v` to two significant digits: a band offered reads as a round number.
fn round2(v: f64) -> f64 {
    let mag = v.abs().log10().floor() as i32;
    let scale = 10f64.powi(1 - mag);
    (v * scale).round() / scale
}

/// Where two curves (dB, at `freqs`) overlap: the widest run of columns where both play
/// (within [`PLAYING_DB`] of their own peak) and are within [`OVERLAP_DB`] of each other,
/// its lowest and highest frequency to two significant digits; the lower of two as wide.
/// `None` without three such columns in a row.
pub fn overlap(freqs: &[f64], a_db: &[f32], b_db: &[f32]) -> Option<(f64, f64)> {
    let peak = |v: &[f32]| {
        v.iter()
            .copied()
            .filter(|x| x.is_finite())
            .fold(f32::NEG_INFINITY, f32::max)
    };
    let (pa, pb) = (peak(a_db), peak(b_db));
    let ok = |(x, y): (&f32, &f32)| {
        x.is_finite()
            && y.is_finite()
            && f64::from(pa - x) <= PLAYING_DB
            && f64::from(pb - y) <= PLAYING_DB
            && f64::from((x - y).abs()) <= OVERLAP_DB
    };
    let n = freqs.len().min(a_db.len()).min(b_db.len());
    let mut best = 0..0;
    let mut run = 0..0;
    for (i, p) in a_db.iter().zip(b_db).take(n).enumerate() {
        if !ok(p) {
            run = i + 1..i + 1;
            continue;
        }
        run.end = i + 1;
        if run.len() > best.len() {
            best = run.clone();
        }
    }
    if best.len() < FEWEST {
        return None;
    }
    let (lo, hi) = (round2(freqs[best.start]), round2(freqs[best.end - 1]));
    (lo < hi).then_some((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAN: f32 = f32::NAN;

    /// Two 40 dB/decade slopes crossing at 90 Hz are 6 dB apart where
    /// `40·|log10(f/90)| = 6`, at 63.7 and 127 Hz: the 3 % columns inside read 65 and 130.
    #[test]
    fn a_crossover_overlaps_where_its_slopes_are_within_6_db() {
        let freqs: Vec<f64> = (0..200).map(|i| 20.0 * 1.03f64.powi(i)).collect();
        let slope = |up: bool| -> Vec<f32> {
            let o = |f: &f64| (f / 90.0).log10();
            freqs
                .iter()
                .map(|f| (40.0 * if up { o(f).min(0.0) } else { -o(f).max(0.0) }) as f32)
                .collect()
        };
        let (main, sub) = (slope(true), slope(false));
        assert_eq!(overlap(&freqs, &main, &sub), Some((65.0, 130.0)));
        assert_eq!(overlap(&freqs, &sub, &main), Some((65.0, 130.0)));
    }

    #[test]
    fn the_widest_run_of_three_or_more_counts() {
        let f = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0];
        let a = [0.0; 8];
        let at = |b: [f32; 8]| overlap(&f, &a, &b);
        assert_eq!(at([0.0; 8]), Some((10.0, 80.0)));
        assert_eq!(
            at([0.0, 6.0, 0.0, 9.0, 0.0, 0.0, 0.0, 0.0]),
            Some((50.0, 80.0))
        );
        // Two as wide: the lower. A gap in either ends a run.
        assert_eq!(
            at([0.0, 0.0, 0.0, NAN, 0.0, 0.0, 0.0, NAN]),
            Some((10.0, 30.0))
        );
        assert_eq!(at([0.0, 0.0, 9.0, 0.0, 0.0, 9.0, 0.0, 0.0]), None);
        assert_eq!(at([NAN; 8]), None);
        assert_eq!(overlap(&[], &[], &[]), None);
        assert_eq!(overlap(&f, &a, &[]), None);
    }

    /// Alike but over 20 dB under their peaks: neither plays there.
    #[test]
    fn neither_curve_plays_far_under_its_peak() {
        let f = [100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0];
        let a = [0.0, -20.5, -20.5, -20.5, -30.0, -30.0, -30.0];
        let b = [-30.0, -20.5, -20.5, -20.5, -30.0, -30.0, 0.0];
        assert_eq!(overlap(&f, &a, &b), None);
        let a = a.map(|v| v + if v == -20.5 { 0.5 } else { 0.0 });
        let b = b.map(|v| v + if v == -20.5 { 0.5 } else { 0.0 });
        assert_eq!(overlap(&f, &a, &b), Some((200.0, 400.0)));
    }

    /// Three columns that round to one number are no band.
    #[test]
    fn a_band_has_two_edges() {
        let f = [100.0, 101.0, 102.0];
        assert_eq!(overlap(&f, &[0.0; 3], &[0.0; 3]), None);
    }
}
