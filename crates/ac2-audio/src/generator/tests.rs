use super::*;

#[test]
fn duplicate_routes_are_rejected() {
    assert_eq!(generator([0, 1, 0]).err(), Some(RouteError::Duplicate(0)));
    assert_eq!(
        generator([MAX_ROUTED_CHANNELS]).err(),
        Some(RouteError::OutOfRange(MAX_ROUTED_CHANNELS))
    );
    let (mut h, _port) = generator([0, 1]).expect("routes");
    assert_eq!(h.set_routes(&[3, 3]), Err(RouteError::Duplicate(3)));
    assert_eq!(h.routes(), [0, 1], "a refused routing changes nothing");
    h.set_routes(&[2, 200]).expect("routes");
    assert_eq!(h.routes(), [2, 200]);
    let set = RouteSet::new(&[2, 200]).expect("set");
    assert!(set.contains(2) && set.contains(200) && !set.contains(0));
    assert!(!set.contains(10_000));
}

#[test]
fn source_queue_is_bounded_and_hands_back() {
    let (mut h, _port) = generator([0]).expect("routes");
    for _ in 0..SOURCE_QUEUE {
        h.set_source(Box::new(Sine::new(1000.0, 48_000, 0.1)))
            .expect("room");
    }
    assert!(h.set_source(Box::new(Sine::new(1.0, 48_000, 0.1))).is_err());
}
