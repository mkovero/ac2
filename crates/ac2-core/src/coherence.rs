//! How coherent a transfer function is as a whole.

/// The median γ² of the columns `judged`; `None` when none is. A column without a value counts
/// as 0: there the measurement holds nothing of the stimulus.
///
/// The median, so that a few reflection notches do not decide it and a broadly noisy response
/// does; of an even count the mean of the middle two.
pub fn median(coh: &[f32], judged: impl Fn(usize) -> bool) -> Option<f64> {
    let mut v: Vec<f64> = coh
        .iter()
        .enumerate()
        .filter(|(i, _)| judged(*i))
        .map(|(_, c)| if c.is_finite() { f64::from(*c) } else { 0.0 })
        .collect();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_is_of_the_judged_columns_and_a_missing_value_counts_as_none() {
        assert_eq!(median(&[], |_| true), None);
        assert_eq!(median(&[0.5, 0.75], |_| false), None);
        assert_eq!(median(&[0.5], |_| true), Some(0.5));
        // In any order; an even count reads the mean of the middle two.
        assert_eq!(median(&[1.0, 0.25, 0.5], |_| true), Some(0.5));
        assert_eq!(median(&[1.0, 0.25, 0.5, 0.75], |_| true), Some(0.625));
        // A column left out does not count, one that is judged without a value is a 0.
        assert_eq!(median(&[1.0, 0.25, 0.5, 0.75], |i| i != 1), Some(0.75));
        assert_eq!(median(&[f32::NAN, 0.25, 0.5], |_| true), Some(0.25));
        assert_eq!(median(&[f32::NAN], |_| true), Some(0.0));
    }
}
