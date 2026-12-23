//! The generator mixer through the fake backend: one slot per output, each slot on its own
//! outputs with its own trims, fades and checks; outputs no slot carries stay silent. Every
//! output is looped back to the input of the same number, so the capture shows exactly
//! what each output carried.

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use ac2_audio::fake::FakePath;
use ac2_audio::generator::Sine;
use ac2_audio::{
    BlockHeader, DuplexRequest, DuplexStream, FakeBackend, FakeConfig, FakeDriver, Gain,
    GeneratorHandle, HistoryRequest, MaxLevel, OutputSource, OutputState, Route, SignalSource,
    Slot, SourceLevel, generator,
};

const RATE: u32 = 48_000;
const OUTPUTS: u16 = 4;
/// Frames of the 20 ms fade at 48 kHz.
const FADE: usize = 960;

/// A 4-output stream with output `n` looped back to input `n`, driven manually.
fn mixer_rig() -> (DuplexStream, FakeDriver, GeneratorHandle) {
    let backend = FakeBackend::new(FakeConfig {
        inputs: OUTPUTS,
        outputs: OUTPUTS,
        paths: (0..OUTPUTS).map(|n| FakePath::loopback(n, n, 0)).collect(),
        ..FakeConfig::default()
    })
    .expect("config");
    let (mut g, port) = generator(OUTPUTS).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    let mut req = DuplexRequest::new(
        (0..OUTPUTS).collect(),
        OUTPUTS,
        MaxLevel::from_peak_db(-6.0).expect("level"),
    );
    req.output = OutputSource::Generator(port);
    let (stream, driver) = backend.open_manual(req).expect("open");
    (stream, driver, g)
}

/// Every captured channel since the last call, one `Vec` per input.
fn capture(stream: &mut DuplexStream) -> Vec<Vec<f32>> {
    let mut chans = vec![Vec::new(); usize::from(OUTPUTS)];
    let mut buf = Vec::new();
    while let Some(BlockHeader {
        frames, channels, ..
    }) = stream.capture().pop_into(&mut buf)
    {
        let n = usize::from(channels);
        for f in 0..frames as usize {
            for (c, ch) in chans.iter_mut().enumerate() {
                ch.push(buf[f * n + c]);
            }
        }
    }
    chans
}

fn peak(xs: &[f32]) -> f32 {
    xs.iter().fold(0.0, |m, v| m.max(v.abs()))
}

fn play(g: &mut GeneratorHandle, slot: Slot, routes: &[Route], source: Box<dyn SignalSource>) {
    g.set_routes(slot, routes).expect("routes");
    let gen_ = g
        .set_source(
            slot,
            source,
            SourceLevel::fixed(0.05 * FRAC_1_SQRT_2, SQRT_2),
        )
        .expect("queue");
    g.fire(slot, gen_, None).expect("fire");
}

#[test]
fn two_slots_on_distinct_outputs_each_render_only_their_own() {
    let (mut s, mut d, mut g) = mixer_rig();
    let (a, b) = (Slot::new(0), Slot::new(3));
    play(
        &mut g,
        a,
        &[Route::unity(0)],
        Box::new(Sine::new(1000.0, RATE, 0.05)),
    );
    play(
        &mut g,
        b,
        &[Route::unity(2)],
        Box::new(Sine::new(250.0, RATE, 0.02)),
    );
    d.run_blocks(20);
    let ch = capture(&mut s);
    assert!((peak(&ch[0][FADE..]) - 0.05).abs() < 0.0005, "slot a on 0");
    assert!((peak(&ch[2][FADE..]) - 0.02).abs() < 0.0005, "slot b on 2");
    // Not a sum: each output is exactly one of the two sines.
    let a_alone: Vec<f32> = {
        let mut x = Sine::new(1000.0, RATE, 0.05);
        let mut v = vec![0.0; ch[0].len()];
        x.fill(&mut v);
        v
    };
    assert!(
        ch[0][FADE..]
            .iter()
            .zip(&a_alone[FADE..])
            .all(|(x, y)| (x - y).abs() < 1e-6)
    );
    assert!(
        ch[1].iter().chain(&ch[3]).all(|&v| v == 0.0),
        "unowned outputs stay silent"
    );
    assert_eq!(
        (g.state(a), g.state(b)),
        (OutputState::Active, OutputState::Active)
    );
    assert_eq!(g.state(Slot::new(1)), OutputState::Silent);
    assert_eq!(s.output_stats().limited_samples, 0);
}

#[test]
fn a_trim_scales_its_route_only() {
    let (mut s, mut d, mut g) = mixer_rig();
    let half = Gain::from_db(-6.0).expect("gain");
    let routes = [
        Route::unity(0),
        Route {
            output: 1,
            trim: half,
        },
    ];
    play(
        &mut g,
        Slot::FIRST,
        &routes,
        Box::new(Sine::new(1000.0, RATE, 0.05)),
    );
    d.run_blocks(20);
    let ch = capture(&mut s);
    assert!(peak(&ch[0][FADE..]) > 0.049);
    assert!(
        ch[0]
            .iter()
            .zip(&ch[1])
            .all(|(u, t)| *t == *u * half.linear()),
        "output 1 is output 0 times its trim"
    );
    assert!(ch[2].iter().chain(&ch[3]).all(|&v| v == 0.0));
}

#[test]
fn a_not_finite_slot_is_zeroed_alone() {
    struct Bad;
    impl SignalSource for Bad {
        fn fill(&mut self, out: &mut [f32]) {
            out.fill(f32::NAN);
        }

        fn sweeps(&self) -> bool {
            false
        }
    }
    let (mut s, mut d, mut g) = mixer_rig();
    play(
        &mut g,
        Slot::new(0),
        &[Route::unity(0)],
        Box::new(Sine::new(1000.0, RATE, 0.05)),
    );
    play(
        &mut g,
        Slot::new(1),
        &[Route::unity(1), Route::unity(3)],
        Box::new(Bad),
    );
    d.run_blocks(20);
    let ch = capture(&mut s);
    assert!(
        ch[1].iter().chain(&ch[3]).all(|&v| v == 0.0),
        "the bad slot's outputs"
    );
    assert!(peak(&ch[0][FADE..]) > 0.049, "the good slot plays on");
    assert!(ch[0].iter().all(|v| v.is_finite()));
    assert!(s.output_stats().limited_samples > 0, "counted");
}

#[test]
fn a_stopped_slot_reports_silent_once_its_fade_ends() {
    let (mut s, mut d, mut g) = mixer_rig();
    let (a, b) = (Slot::new(0), Slot::new(1));
    play(
        &mut g,
        a,
        &[Route::unity(0)],
        Box::new(Sine::new(1000.0, RATE, 0.05)),
    );
    play(
        &mut g,
        b,
        &[Route::unity(1)],
        Box::new(Sine::new(500.0, RATE, 0.05)),
    );
    d.run_blocks(20);
    capture(&mut s);
    g.stop(b);
    d.run_blocks(1); // 256 frames: still fading
    assert_eq!(g.state(b), OutputState::FadingOut);
    d.run_blocks(3); // 1024 frames > the 960-frame fade
    assert_eq!(g.state(b), OutputState::Silent);
    assert_eq!(g.state(a), OutputState::Active, "the other slot plays on");
    assert_eq!(s.output_stats().state, OutputState::Active);
    let ch = capture(&mut s);
    assert!(peak(&ch[1][..48]) > 0.04, "no hard cut");
    assert!(ch[1][FADE..].iter().all(|&v| v == 0.0));
    assert!(peak(&ch[0][FADE..]) > 0.049);
}

#[test]
fn slot_zero_at_unity_plays_its_source_bit_for_bit_and_records_it() {
    let backend = FakeBackend::new(FakeConfig {
        inputs: OUTPUTS,
        outputs: OUTPUTS,
        paths: (0..OUTPUTS).map(|n| FakePath::loopback(n, n, 0)).collect(),
        ..FakeConfig::default()
    })
    .expect("config");
    let (mut g, port) = generator(OUTPUTS).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    play(
        &mut g,
        Slot::FIRST,
        &Route::unity_all(&[0, 1]),
        Box::new(Sine::new(997.0, RATE, 0.05)),
    );
    let mut req = DuplexRequest::new(
        (0..OUTPUTS).collect(),
        OUTPUTS,
        MaxLevel::from_peak_db(-6.0).expect("level"),
    );
    req.output = OutputSource::Generator(port);
    req.history = Some(HistoryRequest::channel(0));
    let (mut s, mut d) = backend.open_manual(req).expect("open");
    d.run_blocks(20);
    let ch = capture(&mut s);
    let mut reference = vec![0.0; ch[0].len()];
    Sine::new(997.0, RATE, 0.05).fill(&mut reference);
    for c in [0, 1] {
        assert!(
            ch[c][FADE..] == reference[FADE..],
            "output {c} is the source, bit for bit"
        );
    }
    let mut h = vec![0.0; ch[0].len()];
    s.history().expect("history").read(0, &mut h).expect("read");
    assert!(
        h == ch[0],
        "the history is what left on the loopback output"
    );
    assert!(ch[2].iter().chain(&ch[3]).all(|&v| v == 0.0));
}
