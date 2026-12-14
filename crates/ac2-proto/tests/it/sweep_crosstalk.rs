//! A sweep's stated undriven inputs: read re the one measurement input, none the reference,
//! none a measurement input, none twice, and counted with the measurement inputs.

use ac2_proto::model::{SweepConfig, SweepInputsError, check_sweep_inputs};

#[test]
fn crosstalk_inputs_are_read_re_one_measurement_input() {
    assert_eq!(check_sweep_inputs(0, &[4], &[5]), Ok(()));
    assert_eq!(check_sweep_inputs(0, &[4], &[5, 6]), Ok(()));
    assert_eq!(check_sweep_inputs(0, &[4, 7], &[]), Ok(()));
    let two = check_sweep_inputs(0, &[4, 7], &[5]);
    assert_eq!(two, Err(SweepInputsError::CrosstalkNeedsOne(2)));
    assert_eq!(
        two.expect_err("two inputs").to_string(),
        "a crosstalk input is read re the one measurement input: 2 are listed"
    );
}

#[test]
fn a_crosstalk_input_overlapping_another_role_is_refused() {
    assert_eq!(
        check_sweep_inputs(0, &[4], &[0]),
        Err(SweepInputsError::IsReference(0))
    );
    let same = check_sweep_inputs(0, &[4], &[4]);
    assert_eq!(same, Err(SweepInputsError::CrosstalkIsMeasurement(4)));
    assert_eq!(
        same.expect_err("listed twice").to_string(),
        "input 5 is a measurement input: it cannot also be a crosstalk input"
    );
    assert_eq!(
        check_sweep_inputs(0, &[4], &[5, 5]),
        Err(SweepInputsError::CrosstalkTwice(5))
    );
}

#[test]
fn crosstalk_inputs_count_toward_the_input_limit() {
    let xt: Vec<u16> = (2..2 + SweepConfig::MAX_INPUTS as u16 - 1).collect();
    assert_eq!(check_sweep_inputs(0, &[1], &xt), Ok(()));
    let more: Vec<u16> = (2..2 + SweepConfig::MAX_INPUTS as u16).collect();
    assert_eq!(
        check_sweep_inputs(0, &[1], &more),
        Err(SweepInputsError::TooMany(SweepConfig::MAX_INPUTS + 1))
    );
}
