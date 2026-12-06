use super::*;

const S: i64 = 1_000_000_000;

#[test]
fn no_residual_until_sixteen_seconds_are_held() {
    let mut l = TrailingLine::new();
    for k in 0..TRAILING_S as i64 {
        assert_eq!(l.residual(k * S, k * S), None, "{k}");
        l.accept(k * S, k * S);
    }
    assert!(l.full());
    assert_eq!(l.residual(16 * S, 16 * S), Some(0.0));
    l.reset();
    assert!(l.is_empty());
    assert_eq!(l.residual(16 * S, 16 * S), None);
}

/// A clock 1 ppm fast, on Unix-epoch nanoseconds: the line takes the rate, and the residual of
/// the next second is its offset from the line to the nanosecond.
#[test]
fn a_rate_is_taken_and_an_offset_read_to_the_nanosecond_on_any_origin() {
    let epoch: i64 = 1_765_000_000 * S;
    let mut l = TrailingLine::new();
    let y = |k: i64| epoch + k * S + k * 1_000;
    for k in 0..40 {
        l.accept(k * S, y(k));
    }
    let r = l.residual(40 * S, y(40)).expect("full");
    assert!(r.abs() < 1e-9, "{r}");
    let r = l.residual(40 * S, y(40) + 23_350_000).expect("full");
    assert!((r - 23.35e-3).abs() < 1e-9, "{r}");
    // Between seconds too: the line is read at any x.
    let r = l
        .residual(40 * S + S / 2, y(40) + 500 + S / 2)
        .expect("full");
    assert!(r.abs() < 1e-9, "{r}");
}

/// A second left out leaves the line as it was: a level that moved keeps reading its full size.
#[test]
fn a_second_not_accepted_leaves_the_line() {
    let mut l = TrailingLine::new();
    for k in 0..16 {
        l.accept(k * S, 0);
    }
    for k in 16..30 {
        let r = l.residual(k * S, 2_000_000).expect("full");
        assert!((r - 2e-3).abs() < 1e-12, "{k}: {r}");
    }
    assert_eq!(l.newest(), Some((15 * S, 0)));
}

/// Below sixteen seconds the line through what is held: one second is a level.
#[test]
fn off_reads_a_level_from_one_second_and_a_line_from_two() {
    let mut l = TrailingLine::new();
    assert_eq!(l.off(0, 0), None);
    l.accept(0, 100);
    let r = l.off(5 * S, 400).expect("one");
    assert!((r - 300e-9).abs() < 1e-15, "{r}");
    l.accept(S, 200);
    let r = l.off(2 * S, 300).expect("two");
    assert!(r.abs() < 1e-15, "{r}");
}
