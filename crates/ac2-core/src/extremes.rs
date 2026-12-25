//! Extremes: per column, the lowest and the highest level a curve has had since the start.
//! The highest alone is a peak hold; both are the band a curve has wandered in.

/// Which of the extremes a fold moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    /// A column's lowest level.
    pub lo: bool,
    /// A column's highest level.
    pub hi: bool,
}

/// The extremes of one curve, column-aligned; NaN where no level has been folded in yet.
#[derive(Debug, Clone, Default)]
pub struct Extremes {
    lo: Vec<f32>,
    hi: Vec<f32>,
}

impl Extremes {
    /// Folds in a curve's levels, dB. A column whose level is not finite adds nothing. A
    /// curve of another column count starts over: its columns are other frequencies.
    pub fn fold(&mut self, levels: impl ExactSizeIterator<Item = f32>) -> Moved {
        let n = levels.len();
        let mut moved = Moved {
            lo: false,
            hi: false,
        };
        if self.lo.len() != n {
            self.lo.clear();
            self.lo.resize(n, f32::NAN);
            self.hi.clone_from(&self.lo);
            moved = Moved { lo: true, hi: true };
        }
        for ((l, lo), hi) in levels.zip(&mut self.lo).zip(&mut self.hi) {
            if !l.is_finite() {
                continue;
            }
            // A column of no level yet is NaN and takes the first one.
            if lo.is_nan() || l < *lo {
                *lo = l;
                moved.lo = true;
            }
            if hi.is_nan() || l > *hi {
                *hi = l;
                moved.hi = true;
            }
        }
        moved
    }

    /// Forgets every level; the columns stay.
    pub fn clear(&mut self) {
        self.lo.fill(f32::NAN);
        self.hi.fill(f32::NAN);
    }

    /// Lowest level per column.
    pub fn lo(&self) -> &[f32] {
        &self.lo
    }

    /// Highest level per column.
    pub fn hi(&self) -> &[f32] {
        &self.hi
    }
}

/// A transfer function's magnitude in a column of coherence γ² `coh` where its curve is
/// drawn, NaN under the coherence mask `below`. There the estimate is mostly noise, whose
/// extremes would outlast it. A column of no known coherence is drawn, so it stays.
pub fn trusted(mag: f32, coh: f32, below: Option<f32>) -> f32 {
    if below.is_some_and(|b| coh.is_finite() && coh < b) {
        f32::NAN
    } else {
        mag
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAN: f32 = f32::NAN;

    fn fold(e: &mut Extremes, l: &[f32]) -> Moved {
        e.fold(l.iter().copied())
    }

    /// Equality with NaN equal to NaN.
    fn same(a: &[f32], b: &[f32]) {
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(a), bits(b), "{a:?} vs {b:?}");
    }

    #[test]
    fn a_burst_stays_in_both_directions() {
        let mut e = Extremes::default();
        fold(&mut e, &[-40.0, -40.0]);
        fold(&mut e, &[-10.0, -90.0]);
        fold(&mut e, &[-40.0, -40.0]);
        same(e.hi(), &[-10.0, -40.0]);
        same(e.lo(), &[-40.0, -90.0]);
    }

    #[test]
    fn a_fold_says_which_edge_moved() {
        let mut e = Extremes::default();
        let m = |lo, hi| Moved { lo, hi };
        assert_eq!(fold(&mut e, &[-40.0]), m(true, true));
        assert_eq!(fold(&mut e, &[-40.0]), m(false, false));
        assert_eq!(fold(&mut e, &[-30.0]), m(false, true));
        assert_eq!(fold(&mut e, &[-50.0]), m(true, false));
        assert_eq!(fold(&mut e, &[-35.0]), m(false, false));
    }

    #[test]
    fn a_level_that_is_none_adds_nothing() {
        let mut e = Extremes::default();
        fold(&mut e, &[NAN, f32::NEG_INFINITY, f32::INFINITY, -20.0]);
        same(e.hi(), &[NAN, NAN, NAN, -20.0]);
        fold(&mut e, &[-30.0, -30.0, -30.0, NAN]);
        same(e.hi(), &[-30.0, -30.0, -30.0, -20.0]);
        same(e.lo(), &[-30.0, -30.0, -30.0, -20.0]);
    }

    #[test]
    fn another_grid_starts_over() {
        let mut e = Extremes::default();
        fold(&mut e, &[0.0, 0.0]);
        fold(&mut e, &[-20.0, NAN, -20.0]);
        same(e.hi(), &[-20.0, NAN, -20.0]);
        same(e.lo(), &[-20.0, NAN, -20.0]);
    }

    #[test]
    fn cleared_it_holds_nothing_and_folds_on() {
        let mut e = Extremes::default();
        fold(&mut e, &[0.0, -10.0]);
        e.clear();
        same(e.hi(), &[NAN, NAN]);
        same(e.lo(), &[NAN, NAN]);
        fold(&mut e, &[-20.0, NAN]);
        same(e.hi(), &[-20.0, NAN]);
    }

    #[test]
    fn a_magnitude_under_the_coherence_mask_is_left_out() {
        assert!(trusted(1.0, 0.4, Some(0.5)).is_nan());
        for (coh, below) in [
            (0.5, Some(0.5)),
            (0.9, Some(0.5)),
            (NAN, Some(0.5)),
            (0.1, None),
        ] {
            assert_eq!(trusted(1.0, coh, below), 1.0, "{coh} under {below:?}");
        }
    }
}
