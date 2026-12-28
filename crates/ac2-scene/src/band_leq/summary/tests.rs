use super::*;
use ac2_proto::units::{Db, DbSpl, Seconds};

#[test]
fn the_predicted_window_reads_its_length_and_limits() {
    let mut p = PredictedWindow {
        duration: Seconds(900.0),
        day: Some(DbSpl(35.5)),
        night: None,
        warn_margin: Db(3.0),
        cue: None,
    };
    assert_eq!(
        predicted_summary(&p),
        "predicted LAeq 15 min day ≤ 35.5 dB SPL"
    );
    p.night = Some(DbSpl(25.0));
    assert_eq!(
        predicted_summary(&p),
        "predicted LAeq 15 min day ≤ 35.5 dB SPL, night ≤ 25.0 dB SPL"
    );
    (p.day, p.night) = (None, None);
    assert_eq!(predicted_summary(&p), "predicted LAeq 15 min no limits");
    assert!(predicted_note(Some("flat 4")).starts_with("the A-weighted level in flat 4,"));
    assert!(predicted_note(None).contains("nothing is predicted without a band transfer (T)"));
}
