//! Unwrapping a phase curve: how many whole turns each column lies from its wrapped value.
//! Whole numbers, so the unwrapped curve differs from the wrapped one by exact multiples of
//! 360° and by nothing else.

/// Wraps degrees into (−180, 180].
pub fn wrap_deg(d: f64) -> f64 {
    let w = (d + 180.0).rem_euclid(360.0) - 180.0;
    if w == -180.0 { 180.0 } else { w }
}

/// The turns to add to each of `phase_deg` (degrees, NaN where a column has none) so that
/// every step to the last column with a phase lies in (−180°, 180°]; a column without one
/// repeats the turns before it. The first phase is wrapped. Gaps do not restart the
/// unwrapping: the next phase is unwrapped against the last one.
pub fn phase_turns(phase_deg: impl IntoIterator<Item = f64>) -> Vec<i32> {
    let (mut last, mut turns): (Option<f64>, f64) = (None, 0.0);
    phase_deg
        .into_iter()
        .map(|p| {
            if p.is_finite() {
                let u = match last {
                    None => wrap_deg(p),
                    Some(l) => l + wrap_deg(p - l),
                };
                turns = ((u - p) / 360.0).round();
                // From the whole turns, so rounding never adds up along the columns.
                last = Some(p + 360.0 * turns);
            }
            turns as i32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_degrees_lie_in_one_turn_open_below() {
        assert_eq!(wrap_deg(180.0), 180.0);
        assert_eq!(wrap_deg(-180.0), 180.0);
        assert_eq!(wrap_deg(190.0), -170.0);
        assert_eq!(wrap_deg(-540.0), 180.0);
    }

    /// 2 ms of delay: the phase falls 0.72° per hertz, whatever turn it is read in and
    /// across a gap shorter than half a turn.
    #[test]
    fn a_delays_phase_is_a_straight_line() {
        let line = |i: usize| -0.72 * (i as f64) * 50.0;
        let mut p: Vec<f64> = (0..400).map(|i| wrap_deg(line(i))).collect();
        p[100] = f64::NAN;
        p[101] = f64::NAN;
        let turns = phase_turns(p.iter().copied());
        for (i, (p, k)) in p.iter().zip(&turns).enumerate() {
            if p.is_nan() {
                assert_eq!(*k, turns[i - 1]);
            } else {
                let u = p + 360.0 * f64::from(*k);
                assert!((u - line(i)).abs() < 1e-6, "{i}: {u}");
            }
        }
    }

    /// Half a turn either way is the same phase: it is read as +180°, the first column's
    /// −180° too.
    #[test]
    fn half_a_turn_steps_up() {
        assert_eq!(phase_turns([-180.0, 0.0, -180.0, -90.0]), [1, 1, 2, 2]);
        assert_eq!(phase_turns([0.0, 180.0, 0.0]), [0, 0, 1]);
    }
}
