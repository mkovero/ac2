//! A sweep's level list: 1 … 16 finite levels (the samples' round trip covers its order).

use ac2_proto::model::{SweepLevelsError, check_sweep_levels};
use ac2_proto::units::Dbfs;

#[test]
fn a_level_list_holds_one_to_sixteen_finite_levels() {
    assert_eq!(check_sweep_levels(&[]), Err(SweepLevelsError::None));
    assert_eq!(check_sweep_levels(&[Dbfs(-20.0)]), Ok(()));
    // A level twice is a repeatability check, not a mistake.
    assert_eq!(check_sweep_levels(&[Dbfs(-20.0), Dbfs(-20.0)]), Ok(()));
    assert_eq!(check_sweep_levels(&[Dbfs(-20.0); 16]), Ok(()));
    assert_eq!(
        check_sweep_levels(&[Dbfs(-20.0); 17]),
        Err(SweepLevelsError::TooMany(17))
    );
    assert_eq!(
        check_sweep_levels(&[Dbfs(-20.0), Dbfs(f64::NAN)]),
        Err(SweepLevelsError::NotFinite(2))
    );
    assert_eq!(
        check_sweep_levels(&[Dbfs(f64::NEG_INFINITY)]),
        Err(SweepLevelsError::NotFinite(1))
    );
}
