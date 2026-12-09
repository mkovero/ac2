use super::render::{CHUNK, OutputRenderer};
use super::*;
use crate::generator::{
    GeneratorHandle, GeneratorPort, Route, SignalSource, Sine, Slot, generator,
};

const RATE: u32 = 48_000;
const FADE: usize = 960;

const S0: Slot = Slot::FIRST;

/// A generator for the 3-output test stream with slot 0 routed to `routes`.
fn slot0(routes: &[u16]) -> (GeneratorHandle, GeneratorPort) {
    let (mut h, port) = generator(3).expect("outputs");
    h.set_routes(S0, &Route::unity_all(routes)).expect("routes");
    (h, port)
}

fn stamp(start: u64, frames: u32) -> OutputStamp {
    OutputStamp {
        start_sample: start,
        frames,
        flags: BlockFlags::NONE,
        callback_ns: 0,
        playback_ns: None,
    }
}

fn renderer(source: OutputSource, max_db: f64) -> (OutputRenderer, RendererParts) {
    OutputRenderer::new(RendererConfig {
        source,
        output_channels: 3,
        sample_rate: RATE,
        max_level: MaxLevel::from_peak_db(max_db).expect("level"),
        history: Some((1, 8192)),
    })
}

/// Renders `frames` frames of a 3-channel buffer starting at `start`.
fn run(r: &mut OutputRenderer, start: u64, frames: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[f32::NAN; 3]; frames];
    r.render(stamp(start, frames as u32), 3, |f, c, v| out[f][c] = v);
    out
}

/// As [`run`], in device-sized blocks of 256 frames, so queued changes are taken between
/// blocks as on a device.
fn run_blocks(r: &mut OutputRenderer, start: u64, frames: usize) -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity(frames);
    let mut at = start;
    while out.len() < frames {
        let n = (frames - out.len()).min(256);
        out.extend(run(r, at, n));
        at += n as u64;
    }
    out
}

fn peak(xs: impl Iterator<Item = f32>) -> f32 {
    xs.fold(0.0, |m, v| m.max(v.abs()))
}

#[test]
fn silence_writes_only_zeros_and_ticks() {
    let (mut r, mut parts) = renderer(OutputSource::Silence, -20.0);
    let out = run(&mut r, 0, 3000);
    assert!(out.iter().flatten().all(|&v| v == 0.0));
    let t = parts.ticks.pop().expect("tick");
    assert_eq!(
        (t.start_sample, t.frames, t.state),
        (0, 3000, OutputState::Silent)
    );
    assert!(!parts.shared.has_emitted());
    let mut h = [1.0; 3000];
    parts
        .history
        .as_ref()
        .expect("history")
        .read(0, &mut h)
        .expect("read");
    assert!(h.iter().all(|&v| v == 0.0));
}

#[test]
fn generator_fades_in_routes_records_and_fades_out_on_stop() {
    let (mut handle, port) = slot0(&[1, 2]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    let (mut r, parts) = renderer(OutputSource::Generator(port), -20.0);
    // Not started: silent even with a source.
    assert!(run(&mut r, 0, 256).iter().flatten().all(|&v| v == 0.0));
    handle.start(S0);
    let out = run(&mut r, 256, 4800);
    assert_eq!(handle.state(S0), OutputState::Active);
    assert!(out.iter().all(|f| f[0] == 0.0), "channel 0 is not routed");
    assert!(
        out.iter().all(|f| f[1] == f[2]),
        "routed channels carry one signal"
    );
    // Linear ramp: the first millisecond stays far below the target level.
    assert!(peak(out[..48].iter().map(|f| f[1])) < 0.05 * 0.06);
    let settled = peak(out[FADE..].iter().map(|f| f[1]));
    assert!((settled - 0.05).abs() < 0.05 * 0.01, "{settled}");
    // History holds exactly what channel 1 got, at output indices.
    let mut h = vec![0.0; 4800];
    parts
        .history
        .as_ref()
        .expect("history")
        .read(256, &mut h)
        .expect("read");
    assert!(h.iter().zip(&out).all(|(a, f)| *a == f[1]));

    handle.stop(S0);
    let tail = run(&mut r, 5056, FADE + 100);
    assert_eq!(handle.state(S0), OutputState::Silent);
    assert!(
        peak(tail[..48].iter().map(|f| f[1])) > 0.05 * 0.8,
        "no hard cut"
    );
    assert!(tail[FADE..].iter().flatten().all(|&v| v == 0.0));
    assert_eq!(parts.shared.stats().limited_samples, 0);
}

#[test]
fn shutdown_fades_out_within_fade_time_and_is_final() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(440.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    parts.shared.begin_shutdown();
    let tail = run(&mut r, 2000, FADE);
    assert_eq!(parts.shared.state(), OutputState::Silent);
    assert_eq!(tail[FADE - 1][0], 0.0);
    handle.start(S0);
    assert!(run(&mut r, 2960, 2000).iter().flatten().all(|&v| v == 0.0));
}

#[test]
fn a_cut_fades_out_within_the_cut_time_and_is_final() {
    const CUT: usize = 96;
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(440.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    parts.shared.cut();
    let tail = run(&mut r, 2000, 256);
    assert_eq!(parts.shared.state(), OutputState::Silent);
    // A ramp, not a step to zero.
    assert!(
        peak(tail[..CUT / 2].iter().map(|f| f[0])) > 0.0,
        "no hard cut"
    );
    assert!(tail[CUT..].iter().flatten().all(|&v| v == 0.0));
    handle.start(S0);
    assert!(run(&mut r, 2256, 2000).iter().flatten().all(|&v| v == 0.0));
}

#[test]
fn max_level_limits_and_counts() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 1.0)))
        .expect("queue");
    handle.start(S0);
    let (mut r, mut parts) = renderer(OutputSource::Generator(port), -20.0);
    let out = run(&mut r, 0, 4800);
    let cap = MaxLevel::from_peak_db(-20.0).expect("level").linear();
    assert!(out.iter().all(|f| f[0].abs() <= cap));
    let limited = parts.shared.stats().limited_samples;
    assert!(limited > 1000, "{limited}");
    assert_eq!(
        parts.ticks.pop().map(|t| u64::from(t.limited_samples)),
        Ok(limited)
    );
}

#[test]
fn a_limit_set_while_running_tightens_but_never_loosens() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 1.0)))
        .expect("queue");
    handle.start(S0);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -20.0);
    let open = MaxLevel::from_peak_db(-20.0).expect("level").linear();
    run(&mut r, 0, 4800);
    handle.set_max_level(MaxLevel::from_peak_db(-30.0).expect("level"));
    let tight = MaxLevel::from_peak_db(-30.0).expect("level").linear();
    let out = run(&mut r, 4800, 4800);
    assert!(out.iter().all(|f| f[0].abs() <= tight));
    assert!(peak(out.iter().map(|f| f[0])) > tight * 0.99);
    // Above the limit the stream was opened with: that one still holds.
    handle.set_max_level(MaxLevel::from_peak_db(0.0).expect("level"));
    let out = run(&mut r, 9600, 4800);
    assert!(out.iter().all(|f| f[0].abs() <= open));
    assert!(peak(out.iter().map(|f| f[0])) > open * 0.99);
}

#[test]
fn non_finite_source_output_becomes_zero_and_is_counted() {
    struct Bad;
    impl SignalSource for Bad {
        fn fill(&mut self, out: &mut [f32]) {
            out.fill(f32::NAN);
        }
    }
    let (mut handle, port) = slot0(&[0]);
    handle.set_source(S0, Box::new(Bad)).expect("queue");
    handle.start(S0);
    let (mut r, parts) = renderer(OutputSource::Generator(port), -20.0);
    let out = run(&mut r, 0, 100);
    assert!(out.iter().flatten().all(|&v| v == 0.0));
    assert_eq!(parts.shared.stats().limited_samples, 100);
}

#[test]
fn gain_ramps_and_source_swap_fades_through_silence() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    handle.set_gain(S0, Gain::from_db(-6.0).expect("gain"));
    let out = run(&mut r, 2000, 2000);
    let late = peak(out[FADE..].iter().map(|f| f[0]));
    assert!((late - 0.05 * 0.501).abs() < 0.001, "{late}");

    handle
        .set_source(S0, Box::new(Sine::new(250.0, RATE, 0.05)))
        .expect("queue");
    // Swap: fade out the old source...
    let a = run(&mut r, 4000, FADE);
    assert_eq!(a[FADE - 1][0], 0.0);
    // ...then the new one fades in at the next block.
    let b = run(&mut r, 4960, 2000);
    assert!(peak(b[..48].iter().map(|f| f[0])) < 0.01);
    assert!(peak(b[FADE..].iter().map(|f| f[0])) > 0.02);
    assert_eq!(handle.collect_retired(), 1);
}

#[test]
fn routing_changes_without_reopening_and_fades_through_silence() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    let (mut r, parts) = renderer(OutputSource::Generator(port), -6.0);
    // Silent: a routing change applies at once.
    handle
        .set_routes(S0, &Route::unity_all(&[2]))
        .expect("routes");
    assert!(run(&mut r, 0, 256).iter().flatten().all(|&v| v == 0.0));
    handle.start(S0);
    let out = run(&mut r, 256, 4800);
    assert!(out.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    assert!(peak(out[FADE..].iter().map(|f| f[2])) > 0.04, "plays on 2");

    // Audible: fade out on the old channel, then fade in on the new one.
    handle
        .set_routes(S0, &Route::unity_all(&[0, 1]))
        .expect("routes");
    let a = run(&mut r, 5056, FADE);
    assert!(a.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    assert!(peak(a[..48].iter().map(|f| f[2])) > 0.04, "no hard cut");
    assert_eq!(a[FADE - 1][2], 0.0);
    let b = run(&mut r, 5056 + FADE as u64, 4800);
    assert!(b.iter().all(|f| f[2] == 0.0), "2 no longer routed");
    assert!(peak(b[..48].iter().map(|f| f[0])) < 0.01, "fades in");
    assert!(peak(b[FADE..].iter().map(|f| f[0])) > 0.04);
    assert!(b.iter().all(|f| f[0] == f[1]));
    // The history follows its channel's routing (channel 1 now carries the signal).
    let mut h = vec![0.0; 4800];
    parts
        .history
        .as_ref()
        .expect("history")
        .read(5056 + FADE as u64, &mut h)
        .expect("read");
    assert!(h.iter().zip(&b).all(|(a, f)| *a == f[1]));
    assert_eq!(parts.shared.stats().limited_samples, 0);
}

#[test]
fn extra_device_channels_get_zeros_and_large_blocks_render_in_chunks() {
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    let frames = CHUNK * 3 + 17;
    let mut out = vec![[f32::NAN; 5]; frames];
    r.render(stamp(0, frames as u32), 5, |f, c, v| out[f][c] = v);
    assert!(out.iter().all(|f| f[1..].iter().all(|&v| v == 0.0)));
    assert!(out.iter().all(|f| f[0].is_finite()));
}

#[test]
fn a_trim_is_clamped_to_zero_through_one() {
    let (mut handle, port) = generator(3).expect("outputs");
    let routes = [
        Route {
            output: 0,
            trim: Gain::from_bits(2.0f32.to_bits()),
        },
        Route {
            output: 1,
            trim: Gain::from_bits(f32::NAN.to_bits()),
        },
        Route {
            output: 2,
            trim: Gain::from_bits((-1.0f32).to_bits()),
        },
    ];
    handle.set_routes(S0, &routes).expect("routes");
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, parts) = renderer(OutputSource::Generator(port), -6.0);
    let out = run(&mut r, 0, 4800);
    let p = peak(out[FADE..].iter().map(|f| f[0]));
    assert!((p - 0.05).abs() < 0.0005, "above unity is unity: {p}");
    assert!(
        out.iter().all(|f| f[1] == 0.0 && f[2] == 0.0),
        "NaN and negative mute"
    );
    // History is what leaves on its channel, trim included.
    let mut h = vec![1.0; 4800];
    parts
        .history
        .as_ref()
        .expect("history")
        .read(0, &mut h)
        .expect("read");
    assert!(h.iter().all(|&v| v == 0.0));
}

#[test]
fn an_output_changes_slot_only_after_the_old_owner_faded_out() {
    let s1 = Slot::new(1);
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    // Slot 0 stops and lets output 0 go; slot 1 takes it at once on the control side.
    handle.stop(S0);
    handle.set_routes(S0, &[]).expect("release");
    handle.set_routes(s1, &[Route::unity(0)]).expect("take");
    handle
        .set_source(s1, Box::new(Sine::new(250.0, RATE, 0.02)))
        .expect("queue");
    handle.start(s1);
    let a = run(&mut r, 2000, FADE);
    // Slot 0's fade-out alone: a ramp down from its level, with slot 1 not mixed in.
    assert!(peak(a[..48].iter().map(|f| f[0])) > 0.04, "no hard cut");
    assert_eq!(a[FADE - 1][0], 0.0);
    assert_eq!(
        handle.state(s1),
        OutputState::Silent,
        "waits for the output"
    );
    let b = run(&mut r, 2000 + FADE as u64, 4800);
    let p = peak(b[FADE..].iter().map(|f| f[0]));
    assert!((p - 0.02).abs() < 0.0005, "slot 1 now: {p}");
    assert_eq!(handle.state(S0), OutputState::Silent);
    assert_eq!(handle.state(s1), OutputState::Active);
}

#[test]
fn crossed_hand_overs_within_one_fade_leave_no_slot_stuck() {
    let s1 = Slot::new(1);
    let (mut handle, port) = slot0(&[0]);
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    handle
        .set_source(s1, Box::new(Sine::new(250.0, RATE, 0.02)))
        .expect("queue");
    handle.start(s1);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    // Output 0 goes to slot 1 and straight back, all while slot 0 is still fading.
    handle.set_routes(S0, &[]).expect("release");
    handle.set_routes(s1, &[Route::unity(0)]).expect("take");
    handle.set_routes(s1, &[]).expect("release");
    handle
        .set_routes(S0, &[Route::unity(0)])
        .expect("take back");
    let mut at = 2000;
    let out = run_blocks(&mut r, at, 3 * FADE + 4800);
    at += 3 * FADE as u64 + 4800;
    let p = peak(out[3 * FADE..].iter().map(|f| f[0]));
    assert!((p - 0.05).abs() < 0.0005, "slot 0 owns output 0 again: {p}");
    assert!(out.iter().all(|f| f[1] == 0.0 && f[2] == 0.0));
    // Slot 1 ended with no routes and still takes later changes.
    handle.set_routes(s1, &[Route::unity(1)]).expect("routes");
    let out = run_blocks(&mut r, at, 3 * FADE + 4800);
    let p = peak(out[3 * FADE..].iter().map(|f| f[1]));
    assert!((p - 0.02).abs() < 0.0005, "slot 1 on output 1: {p}");
    assert!(peak(out[3 * FADE..].iter().map(|f| f[0])) > 0.049);
}

#[test]
fn a_lower_slot_takes_an_output_from_a_higher_one_the_block_after_its_fade() {
    let s1 = Slot::new(1);
    let (mut handle, port) = generator(3).expect("outputs");
    handle.set_routes(s1, &[Route::unity(0)]).expect("routes");
    handle
        .set_source(s1, Box::new(Sine::new(250.0, RATE, 0.02)))
        .expect("queue");
    handle.start(s1);
    let (mut r, _parts) = renderer(OutputSource::Generator(port), -6.0);
    run(&mut r, 0, 2000);
    handle.stop(s1);
    handle.set_routes(s1, &[]).expect("release");
    handle.set_routes(S0, &[Route::unity(0)]).expect("take");
    handle
        .set_source(S0, Box::new(Sine::new(1000.0, RATE, 0.05)))
        .expect("queue");
    handle.start(S0);
    let a = run(&mut r, 2000, FADE);
    assert_eq!(a[FADE - 1][0], 0.0, "slot 1 faded out alone");
    assert_eq!(
        handle.state(S0),
        OutputState::Silent,
        "waits for the output"
    );
    let b = run(&mut r, 2000 + FADE as u64, 256);
    assert_eq!(handle.state(S0), OutputState::FadingIn, "the next block");
    assert!(b[1..].iter().any(|f| f[0] != 0.0));
}

#[test]
fn limited_samples_count_every_slot() {
    let one = |slots: u16| {
        let (mut handle, port) = generator(3).expect("outputs");
        for i in 0..slots {
            let s = Slot::new(i);
            handle.set_routes(s, &[Route::unity(i)]).expect("routes");
            handle
                .set_source(s, Box::new(Sine::new(1000.0, RATE, 1.0)))
                .expect("queue");
            handle.start(s);
        }
        let (mut r, parts) = renderer(OutputSource::Generator(port), -20.0);
        run(&mut r, 0, 4800);
        parts.shared.stats().limited_samples
    };
    let single = one(1);
    assert!(single > 1000, "{single}");
    assert_eq!(one(2), 2 * single);
}
