use super::*;

mod gate;

const S0: Slot = Slot::FIRST;

#[test]
fn routes_are_checked_against_the_outputs() {
    assert_eq!(
        generator(MAX_ROUTED_CHANNELS + 1).err(),
        Some(RouteError::TooManyOutputs(MAX_ROUTED_CHANNELS + 1))
    );
    let (mut h, _port) = generator(4).expect("outputs");
    h.set_ceiling_rms(1.0).expect("ceiling");
    assert_eq!(
        h.set_routes(S0, &Route::unity_all(&[0, 1, 0])),
        Err(RouteError::Duplicate(0))
    );
    assert_eq!(
        h.set_routes(S0, &Route::unity_all(&[4])),
        Err(RouteError::OutOfRange {
            output: 4,
            outputs: 4
        })
    );
    assert_eq!(
        h.set_routes(Slot::new(4), &Route::unity_all(&[0])),
        Err(RouteError::NoSlot(Slot::new(4)))
    );
    h.set_routes(S0, &Route::unity_all(&[0, 1]))
        .expect("routes");
    assert_eq!(
        h.set_routes(S0, &Route::unity_all(&[3, 3])),
        Err(RouteError::Duplicate(3))
    );
    assert_eq!(
        h.routes(S0),
        Route::unity_all(&[0, 1]),
        "a refused routing changes nothing"
    );
    h.set_routes(S0, &Route::unity_all(&[2, 3]))
        .expect("routes");
    assert_eq!(h.routes(S0), Route::unity_all(&[2, 3]));
    assert_eq!((h.owner(0), h.owner(2)), (None, Some(S0)));
}

#[test]
fn a_slot_count_per_output_channel() {
    for n in [0u16, 1, 2, 64] {
        let (h, port) = generator(n).expect("outputs");
        assert_eq!((h.output_channels(), port.output_channels()), (n, n));
        assert_eq!(port.shared.slots().len(), usize::from(n));
    }
}

#[test]
fn an_overlapping_route_set_is_refused() {
    let (mut h, _port) = generator(4).expect("outputs");
    h.set_ceiling_rms(1.0).expect("ceiling");
    let s1 = Slot::new(1);
    h.set_routes(S0, &Route::unity_all(&[0, 1]))
        .expect("routes");
    assert_eq!(
        h.set_routes(s1, &Route::unity_all(&[2, 1])),
        Err(RouteError::Owned {
            output: 1,
            owner: S0
        })
    );
    assert!(h.routes(s1).is_empty(), "a refused routing changes nothing");
    assert_eq!(h.owner(1), Some(S0));
    h.set_routes(s1, &Route::unity_all(&[2, 3]))
        .expect("distinct");
    // Releasing an output lets another slot take it; re-routing a slot over its own
    // outputs is not an overlap.
    h.set_routes(S0, &Route::unity_all(&[0])).expect("routes");
    h.set_routes(s1, &Route::unity_all(&[1, 2, 3]))
        .expect("freed");
    assert_eq!(h.owner(1), Some(s1));
}

#[test]
fn source_queue_is_bounded_and_hands_back() {
    let (mut h, _port) = generator(1).expect("outputs");
    h.set_ceiling_rms(1.0).expect("ceiling");
    let sine = || {
        let s = Sine::new(1000.0, 48_000, 0.1);
        let l = s.level();
        (Box::new(s), l)
    };
    for n in 1..=SOURCE_QUEUE as u64 {
        let (s, l) = sine();
        assert!(h.takes_replacement(S0));
        assert_eq!(h.set_source(S0, s, l).expect("room").get(), n);
    }
    assert!(!h.takes_replacement(S0));
    assert!(!h.takes_replacement(Slot::new(1)), "no such slot");
    let (s, l) = sine();
    assert!(matches!(
        h.set_source(S0, s, l),
        Err(SourceError::QueueFull(_))
    ));
    let (s, l) = sine();
    assert!(matches!(
        h.set_source(Slot::new(1), s, l),
        Err(SourceError::NoSlot(_, _))
    ));
}

#[test]
fn a_trim_only_lowers() {
    assert_eq!(route::clamp_trim(2.0), 1.0);
    assert_eq!(route::clamp_trim(0.5), 0.5);
    assert_eq!(route::clamp_trim(-1.0), 0.0);
    assert_eq!(route::clamp_trim(f32::NAN), 0.0);
}
