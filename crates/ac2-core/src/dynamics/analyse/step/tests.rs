use super::*;

/// Four equal harmonics, three of them under their own floor but the four together above
/// theirs: the point reads the total the row's window reads, not the one that is left.
#[test]
fn a_points_thd_is_its_windows() {
    let h = [1e-6; HARMONICS];
    let powers = |h, leak| Powers {
        h,
        leak,
        noise: [0.0; HARMONICS],
    };
    let floor = [1e-9, 0.26e-6, 0.26e-6, 0.26e-6];
    let mut window = HarmonicSums::default();
    for _ in 0..100 {
        window.add(&powers(h, floor));
    }
    let row = window.reading(48);
    assert!(matches!(row.h[0], Reading::Db(_)));
    assert_eq!(row.h[1..], [Reading::BelowFloor; 3]);
    let Reading::Db(thd) = row.thd else {
        panic!("{row:?}")
    };
    assert!((thd - (10.0 * 4e-6f64.log10())).abs() < 1e-9, "{thd}");
    let (h_db, thd_db) = point_levels(&powers(h, floor), 48);
    assert!((h_db[0] + 60.0).abs() < 1e-3 && h_db[1..].iter().all(|v| v.is_nan()));
    assert!(
        (f64::from(thd_db) - thd).abs() < 1e-3,
        "point {thd_db} dB, row {thd} dB"
    );
    // Together under their floors, or more than the fundamental: no total.
    assert!(
        point_levels(&powers(h, [0.26e-6; HARMONICS]), 48)
            .1
            .is_nan()
    );
    assert!(
        point_levels(&powers([0.3; HARMONICS], floor), 48)
            .1
            .is_nan()
    );
    assert!(
        point_levels(&powers([0.3; HARMONICS], [0.2; HARMONICS]), 48)
            .1
            .is_nan()
    );
}
