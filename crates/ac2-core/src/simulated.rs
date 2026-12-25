//! Figures read off a room simulation's result: how loud each reflection arrives and how far a
//! coverage map's cells lie under its loudest.

/// Each arrival's energy summed over its bands, dB re that of arrival `direct`; `None` for one
/// of no energy, and for all when `direct` has none.
pub fn arrival_levels(energy: &[&[f32]], direct: usize) -> Vec<Option<f64>> {
    let broadband = |e: &[f32]| e.iter().map(|&v| f64::from(v)).sum::<f64>();
    let re = energy.get(direct).map_or(0.0, |e| broadband(e));
    energy
        .iter()
        .map(|e| {
            let e = broadband(e);
            // An energy that is no number gives a level that is none, not an absent sound.
            if re <= 0.0 || e <= 0.0 {
                None
            } else {
                Some(10.0 * (e / re).log10())
            }
        })
        .collect()
}

/// The median and the lowest of a map's cell levels; `None` without a cell. Of an even count
/// the median is the higher of the middle two, a level some cell has.
pub fn spread(cells_db: &[f32]) -> Option<(f32, f32)> {
    let mut db = cells_db.to_vec();
    db.sort_by(f32::total_cmp);
    Some((*db.get(db.len() / 2)?, *db.first()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reflections_level_is_its_bands_together_re_the_direct_sound() {
        // 1 in all; a tenth of it; a hundredth, in one band; nothing.
        let e: [&[f32]; 4] = [&[0.5, 0.5], &[0.05, 0.05], &[0.0, 0.01], &[0.0, 0.0]];
        let l = arrival_levels(&e, 0);
        assert_eq!(l[0], Some(0.0));
        for (l, want) in [(l[1], -10.0), (l[2], -20.0)] {
            assert!((l.unwrap_or(f64::NAN) - want).abs() < 1e-6, "{l:?}");
        }
        assert_eq!(l[3], None);
        // Re another arrival, where the direct sound is not the first; re one of no energy.
        assert_eq!(arrival_levels(&e, 1)[1], Some(0.0));
        assert_eq!(arrival_levels(&e, 3), [None; 4]);
        assert!(arrival_levels(&[], 0).is_empty());
    }

    #[test]
    fn a_maps_spread_is_its_median_and_quietest_cell() {
        assert_eq!(spread(&[]), None);
        assert_eq!(spread(&[0.0]), Some((0.0, 0.0)));
        assert_eq!(spread(&[-6.0, 0.0, -3.0]), Some((-3.0, -6.0)));
        assert_eq!(spread(&[-6.0, 0.0, -3.0, -40.0]), Some((-3.0, -40.0)));
    }
}
