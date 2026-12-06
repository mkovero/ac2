use super::*;

#[test]
fn nothing_pushed_reads_none() {
    let l = LeastSpread::<8>::new();
    assert_eq!(l.over(5.0), None);
}

/// A spread growing by a microsecond a second: the least over a span is the value at its
/// start, so a window judged by it is judged by the spread from before its own seconds.
#[test]
fn the_least_over_a_span_is_the_value_at_its_start() {
    let mut l = LeastSpread::<62>::new();
    for s in 0..200u64 {
        l.push(s, 100e-6 + s as f64 * 1e-6);
    }
    let at = |s: u64| 100e-6 + s as f64 * 1e-6;
    assert_eq!(l.over(0.0), Some(at(199)));
    assert_eq!(l.over(10.0), Some(at(189)));
    assert_eq!(l.over(10.2), Some(at(188)));
    // The span is capped by the ring.
    assert_eq!(l.over(1e6), Some(at(199 - 61)));
}

/// Seconds passed over hold the spread as it was; reset forgets.
#[test]
fn passed_seconds_hold_the_last_value_and_reset_forgets() {
    let mut l = LeastSpread::<16>::new();
    l.push(10, 50e-6);
    l.push(14, 200e-6);
    assert_eq!(l.over(0.0), Some(200e-6));
    assert_eq!(l.over(3.0), Some(50e-6), "second 11 held the old value");
    assert_eq!(l.over(4.0), Some(50e-6));
    // A gap longer than the ring overwrites every slot with the old value, then the new.
    l.push(100, 300e-6);
    assert_eq!(l.over(15.0), Some(200e-6));
    l.reset();
    assert_eq!(l.over(15.0), None);
    l.push(5, 80e-6);
    assert_eq!(l.over(15.0), Some(80e-6), "unwritten slots are no figure");
}
