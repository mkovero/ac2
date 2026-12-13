//! Hand-overs between slots and the history of a trimmed loopback channel.

use super::*;

#[test]
fn a_release_while_blocked_frees_the_output_for_the_slot_below() {
    let (a, b, c) = (Slot::new(0), Slot::new(1), Slot::new(2));
    let (mut handle, port) = generator(3).expect("outputs");
    handle.set_ceiling_rms(1.0).expect("ceiling");
    handle.set_routes(c, &[Route::unity(2)]).expect("routes");
    handle.set_routes(b, &[Route::unity(1)]).expect("routes");
    play(&mut handle, c, Sine::new(250.0, RATE, 0.02));
    let gb = queue(&mut handle, b, Sine::new(500.0, RATE, 0.03));
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run_blocks(&mut r, 0, 2048);
    assert_eq!(handle.state(c), OutputState::Active);
    assert_eq!(handle.state(b), OutputState::Silent);

    // C stops and lets 2 go, B (silent, on 1) moves to 2, A takes 1: A waits on B, B on C.
    handle.stop(c);
    handle.set_routes(c, &[]).expect("release");
    handle.set_routes(b, &[Route::unity(2)]).expect("move");
    handle.fire(b, gb, None).expect("fire");
    handle.set_routes(a, &[Route::unity(1)]).expect("take");
    play(&mut handle, a, Sine::new(1000.0, RATE, 0.05));
    let out = run(&mut r, 2048, 256);
    assert_eq!(handle.state(c), OutputState::FadingOut, "C still fading");
    assert_eq!(handle.state(b), OutputState::Silent, "B has not sounded");
    assert_eq!(handle.state(a), OutputState::FadingIn, "A on 1 already");
    assert!(peak(out.iter().map(|f| f[1])) > 0.005, "A sounds on 1");
    assert!(
        peak(out[..48].iter().map(|f| f[2])) > 0.015,
        "C's fade, no cut"
    );

    // Once C's fade ended, B takes 2.
    let out = run_blocks(&mut r, 2304, 4 * FADE);
    assert_eq!(handle.state(c), OutputState::Silent);
    assert_eq!(handle.state(b), OutputState::Active);
    let p = peak(out[3 * FADE..].iter().map(|f| f[2]));
    assert!((p - 0.03).abs() < 0.0005, "B on 2: {p}");
}

#[test]
fn the_latest_routing_survives_a_dropped_change_while_its_blocker_is_held() {
    let (a, b, c) = (Slot::new(0), Slot::new(1), Slot::new(2));
    let (mut handle, port) = generator(3).expect("outputs");
    handle.set_ceiling_rms(1.0).expect("ceiling");
    handle.set_routes(a, &[Route::unity(0)]).expect("routes");
    handle.set_routes(b, &[Route::unity(1)]).expect("routes");
    play(&mut handle, a, Sine::new(1000.0, RATE, 0.05));
    play(&mut handle, b, Sine::new(500.0, RATE, 0.03));
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run_blocks(&mut r, 0, 2048);

    // B lets 1 go but keeps sounding on it until its own fade ends; A asks for 1 (blocked
    // by B in the callback), then for 2.
    handle.set_routes(b, &[]).expect("release");
    handle.set_routes(a, &[Route::unity(1)]).expect("blocked");
    handle.set_routes(a, &[Route::unity(2)]).expect("latest");
    let out = run_blocks(&mut r, 2048, 4 * FADE);
    let p = peak(out[3 * FADE..].iter().map(|f| f[2]));
    assert!((p - 0.05).abs() < 0.0005, "A lands on 2: {p}");
    assert!(out[2 * FADE..].iter().all(|f| f[0] == 0.0 && f[1] == 0.0));

    // Output 0 is free: another slot takes it at once.
    handle.set_routes(c, &[Route::unity(0)]).expect("take 0");
    play(&mut handle, c, Sine::new(250.0, RATE, 0.02));
    let out = run_blocks(&mut r, 2048 + 4 * FADE as u64, 3 * FADE);
    let p = peak(out[2 * FADE..].iter().map(|f| f[0]));
    assert!((p - 0.02).abs() < 0.0005, "C on 0: {p}");
}

#[test]
fn the_history_is_the_trimmed_loopback_channel() {
    let (mut handle, port) = generator(3).expect("outputs");
    handle.set_ceiling_rms(1.0).expect("ceiling");
    let half = Gain::from_db(-6.0).expect("gain");
    handle
        .set_routes(
            S0,
            &[
                Route::unity(0),
                Route {
                    output: 1,
                    trim: half,
                },
            ],
        )
        .expect("routes");
    play(&mut handle, S0, Sine::new(1000.0, RATE, 0.05));
    let (mut r, parts) = renderer(OutputSource::Generator(port), -6.0);
    let out = run_blocks(&mut r, 0, 4800);
    let mut h = vec![f32::NAN; 4800];
    parts
        .history
        .as_ref()
        .expect("history")
        .read(0, &mut h)
        .expect("read");
    assert!(
        h.iter().zip(&out).all(|(x, f)| *x == f[1]),
        "the history is what left on output 1"
    );
    assert!(
        out.iter().all(|f| f[1] == f[0] * half.linear()),
        "output 1 is the trimmed signal"
    );
    assert!(peak(h.iter().copied()) > 0.024);
}

#[test]
fn routes_settle_only_once_the_fade_out_ended() {
    let (mut handle, port) = slot0(&[0]);
    play(&mut handle, S0, Sine::new(1000.0, RATE, 0.05));
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run_blocks(&mut r, 0, 2048);
    assert!(handle.routes_settled(S0), "nothing queued");
    assert_eq!(handle.frames_rendered(), 2048);

    handle.stop(S0);
    handle.set_routes(S0, &[]).expect("release");
    assert!(!handle.routes_settled(S0), "queued");
    run_blocks(&mut r, 2048, FADE / 2);
    assert!(!handle.routes_settled(S0), "mid-fade");
    assert_eq!(handle.state(S0), OutputState::FadingOut);
    run_blocks(&mut r, 2048 + FADE as u64 / 2, FADE);
    assert!(handle.routes_settled(S0), "after the fade");
    assert_eq!(handle.state(S0), OutputState::Silent);
    assert_eq!(
        handle.frames_rendered(),
        2048 + FADE as u64 / 2 + FADE as u64
    );
}

#[test]
fn a_cut_slot_resumes_silent_and_its_output_goes_to_the_next_owner() {
    let (a, b) = (Slot::new(0), Slot::new(1));
    let (mut handle, port) = generator(3).expect("outputs");
    handle.set_ceiling_rms(1.0).expect("ceiling");
    handle.set_routes(b, &[Route::unity(0)]).expect("routes");
    play(&mut handle, b, Sine::new(1000.0, RATE, 0.05));
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run_blocks(&mut r, 0, 2048);
    assert_eq!(handle.state(b), OutputState::Active);

    // The device stands still: B is stopped and lets 0 go, A takes 0, and B is cut before
    // any block ran its fade.
    handle.stop(b);
    handle.set_routes(b, &[]).expect("release");
    handle.set_routes(a, &[Route::unity(0)]).expect("take");
    play(&mut handle, a, Sine::new(250.0, RATE, 0.02));
    handle.cut(b);
    assert!(!handle.routes_settled(b), "nothing ran yet");

    // Resumed: B renders nothing, its routing is taken at once, and A fades in on 0.
    let out = run_blocks(&mut r, 2048, 3 * FADE);
    assert!(handle.routes_settled(b));
    assert_eq!(handle.state(b), OutputState::Silent);
    assert_eq!(handle.state(a), OutputState::Active);
    assert!(
        peak(out.iter().map(|f| f[0])) <= 0.02 + 1e-6,
        "only A's samples on 0"
    );
    let p = peak(out[2 * FADE..].iter().map(|f| f[0]));
    assert!((p - 0.02).abs() < 0.0005, "A on 0: {p}");

    // The cut slot plays again only on a source queued and fired after the cut.
    handle.set_routes(b, &[Route::unity(2)]).expect("routes");
    play(&mut handle, b, Sine::new(500.0, RATE, 0.03));
    let out = run_blocks(&mut r, 2048 + 3 * FADE as u64, 3 * FADE);
    let p = peak(out[2 * FADE..].iter().map(|f| f[2]));
    assert!((p - 0.03).abs() < 0.0005, "B on 2: {p}");
}

#[test]
fn a_cut_drops_a_fire_issued_before_it() {
    let (mut handle, port) = slot0(&[0]);
    let g = queue(&mut handle, S0, Sine::new(1000.0, RATE, 0.05));
    handle.fire(S0, g, None).expect("fire");
    handle.cut(S0);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    let out = run_blocks(&mut r, 0, 3 * FADE);
    assert!(out.iter().all(|f| f[0] == 0.0), "nothing sounds");
    assert_eq!(handle.take_dropped(S0), Some(g));
    assert_eq!(handle.state(S0), OutputState::Silent);
}
