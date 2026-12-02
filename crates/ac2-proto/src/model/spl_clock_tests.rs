use super::{LogBoardClock, LogClock, LogSystemTime, UnstampableLogClock};

/// All eight pairs: the six a row is stamped with build and read back as themselves; the
/// two never stamped (a counted-back or not-stated time with the RTC agreeing) are refused
/// by the constructor, by serde and so on the wire, never taken as another pair.
#[test]
fn every_pair_of_parts_is_one_of_the_six_or_refused() {
    use LogBoardClock as B;
    use LogSystemTime as S;
    let table = [
        (S::Corrected, B::None, Some(LogClock::CORRECTED)),
        (S::Corrected, B::Agrees, Some(LogClock::CORRECTED_AGREES)),
        (S::NotCorrected, B::None, Some(LogClock::NOT_CORRECTED)),
        (
            S::NotCorrected,
            B::Agrees,
            Some(LogClock::NOT_CORRECTED_AGREES),
        ),
        (S::CountedBack, B::None, Some(LogClock::COUNTED_BACK)),
        (S::CountedBack, B::Agrees, None),
        (S::NotStated, B::None, Some(LogClock::NOT_STATED)),
        (S::NotStated, B::Agrees, None),
    ];
    for (s, b, want) in table {
        let got = LogClock::new(s, b);
        match want {
            Some(c) => {
                assert_eq!(got, Ok(c));
                assert_eq!((c.system_time(), c.board_clock()), (s, b));
                let json = serde_json::to_string(&c).expect("encode");
                assert_eq!(serde_json::from_str::<LogClock>(&json).expect("decode"), c);
            }
            None => {
                assert_eq!(got, Err(UnstampableLogClock(s)));
                let json = format!(
                    r#"{{"system_time":{},"board_clock":{}}}"#,
                    serde_json::to_string(&s).expect("encode"),
                    serde_json::to_string(&b).expect("encode")
                );
                assert!(serde_json::from_str::<LogClock>(&json).is_err(), "{json}");
            }
        }
    }
    assert_eq!(LogClock::ALL.len(), 6);
    let snake = serde_json::to_string(&LogClock::NOT_CORRECTED_AGREES).expect("encode");
    assert_eq!(
        snake,
        r#"{"system_time":"not_corrected","board_clock":"agrees"}"#
    );
}

/// Across a reboot a gap is measured only between wall times on one time base: the
/// corrected clock at both ends (a counted-back time counts from it, and a desktop OS that
/// states nothing keeps its time by network time); or an RTC that agreed before the cut and
/// the RTC alone after it. The same answers as the cases spelt out one by one.
#[test]
fn a_distance_across_a_reboot_is_known_only_on_one_time_base() {
    let c = LogClock::CORRECTED;
    let ca = LogClock::CORRECTED_AGREES;
    let n = LogClock::NOT_CORRECTED;
    let na = LogClock::NOT_CORRECTED_AGREES;
    let d = LogClock::COUNTED_BACK;
    let ns = LogClock::NOT_STATED;
    let on_sync = |x: LogClock| [c, ca, d, ns].contains(&x);
    let on_rtc = |x: LogClock| [na, ca].contains(&x);
    let known = |a: LogClock, b: LogClock| (on_sync(a) && on_sync(b)) || (on_rtc(a) && b == na);
    assert!(known(na, na));
    assert!(known(c, c));
    assert!(known(ca, na));
    assert!(known(ca, ca));
    assert!(!known(na, ca));
    assert!(!known(c, na));
    assert!(!known(na, c));
    assert!(!known(d, na));
    assert!(!known(n, n));
    for a in LogClock::ALL {
        for b in LogClock::ALL {
            assert_eq!(a.spans_to(b), known(a, b), "{a:?} -> {b:?}");
        }
    }
}
