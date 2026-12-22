//! K in a pane with several live curves smooths every one of them.

use super::compared_row::l_with_r_compared;
use super::*;

/// Each measurement the requests update, with its spectrum smoothing.
fn smoothed(r: &[Request]) -> Vec<(MeasId, Option<SmoothingFraction>)> {
    r.iter()
        .filter_map(|r| match r {
            Request::Call {
                cmd: Command::MeasUpdate { meas, config, .. },
                ..
            } => match &config.kind {
                MeasKind::Spectrum { config } => Some((*meas, config.smoothing)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn k_smooths_the_lead_and_the_compared_curve() {
    let mut t = l_with_r_compared();
    let r = t.key("K");
    let got = smoothed(&r);
    assert_eq!(got.len(), 2, "{r:?}");
    assert_eq!(got[0].0, MeasId(2));
    assert_eq!(got[1].0, MeasId(9));
    assert!(got[0].1.is_some());
    assert_eq!(got[0].1, got[1].1, "one smoothing for both");
}
