//! Outputs as capture columns through the fake backend: each column is what the device got
//! on its output, sample for sample at the same index as the inputs, after the level clamp
//! and the fades. Each output is looped back without delay to the input of its number, so
//! the inputs show what left the device.

use std::f64::consts::FRAC_1_SQRT_2;

use ac2_audio::fake::FakePath;
use ac2_audio::generator::Sine;
use ac2_audio::{
    AudioError, BlockHeader, DuplexRequest, FakeBackend, FakeConfig, FakeEndpoints, HistoryRequest,
    MaxLevel, OutputSource, RequestError, Route, Slot, SourceLevel, Unsupported, generator,
};

const RATE: u32 = 48_000;
const OUTPUTS: u16 = 2;

fn backend(endpoints: FakeEndpoints) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        inputs: OUTPUTS,
        outputs: OUTPUTS,
        endpoints,
        paths: (0..OUTPUTS).map(|n| FakePath::loopback(n, n, 0)).collect(),
        ..FakeConfig::default()
    })
    .expect("config")
}

fn request(columns: Vec<u16>) -> DuplexRequest {
    let mut req = DuplexRequest::new(
        (0..OUTPUTS).collect(),
        OUTPUTS,
        MaxLevel::from_peak_db(-12.0).expect("level"),
    );
    req.output_columns = columns;
    req
}

#[test]
fn a_column_is_what_the_device_got_on_its_output_at_the_same_index() {
    let (mut g, port) = generator(OUTPUTS).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    // Out 0 louder than the −12 dB bound, so the clamp shapes what the device gets; out 1
    // below it.
    let mut fire = |slot: Slot, out: u16, amplitude: f64| {
        g.set_routes(slot, &Route::unity_all(&[out]))
            .expect("routes");
        // Declared at a crest of 1 so the handle admits it: the clamp must run here.
        let gen_ = g
            .set_source(
                slot,
                Box::new(Sine::new(997.0, RATE, amplitude)),
                SourceLevel::fixed(amplitude * FRAC_1_SQRT_2, 1.0),
            )
            .expect("queue");
        g.fire(slot, gen_, None).expect("fire");
    };
    fire(Slot::new(0), 0, 0.5);
    fire(Slot::new(1), 1, 0.05);
    let mut req = request(vec![1, 0]);
    req.output = OutputSource::Generator(port);
    req.history = Some(HistoryRequest::channel(0));
    let (mut s, mut d) = backend(FakeEndpoints::Duplex)
        .open_manual(req)
        .expect("open");
    assert_eq!(s.negotiated().input_channels, 4);
    d.run_blocks(40);
    s.begin_stop();
    d.run_blocks(10);

    // Block channels: in 0, in 1, out 1, out 0.
    let mut ch = vec![Vec::new(); 4];
    let mut buf = Vec::new();
    let mut next = 0u64;
    while let Some(BlockHeader {
        start_sample,
        frames,
        channels,
        ..
    }) = s.capture().pop_into(&mut buf)
    {
        assert_eq!(channels, 4);
        assert_eq!(start_sample, next, "no block dropped or moved");
        next += u64::from(frames);
        for f in 0..frames as usize {
            for (c, v) in ch.iter_mut().enumerate() {
                v.push(buf[f * 4 + c]);
            }
        }
    }
    assert!(
        ch[3] == ch[0],
        "out 0 column is what in 0 heard, index for index"
    );
    assert!(
        ch[2] == ch[1],
        "out 1 column is what in 1 heard, index for index"
    );
    let mut h = vec![0.0; ch[3].len()];
    s.history().expect("history").read(0, &mut h).expect("read");
    assert!(h == ch[3], "the column is what the renderer wrote on out 0");

    let bound = MaxLevel::from_peak_db(-12.0).expect("level").linear();
    let peak = |xs: &[f32]| xs.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak(&ch[3]) <= bound, "post-clamp samples");
    assert!(peak(&ch[3]) > 0.9 * bound, "clamped at the bound");
    assert!(s.output_stats().limited_samples > 0);
    assert!(
        ch[3][..48].iter().all(|v| v.abs() < 0.1 * bound),
        "the fade-in is in the column"
    );
    assert!(peak(&ch[2]) > 0.04 && peak(&ch[2]) <= 0.05);
    let tail = ch[3].len() - 256;
    assert!(
        ch[3][tail..]
            .iter()
            .chain(&ch[2][tail..])
            .all(|&v| v == 0.0),
        "silent after the fade-out"
    );
}

#[test]
fn a_column_of_an_output_nothing_plays_on_is_zeros() {
    let (mut s, mut d) = backend(FakeEndpoints::Duplex)
        .open_manual(request(vec![1]))
        .expect("open");
    d.run_blocks(5);
    let mut buf = Vec::new();
    let mut blocks = 0;
    while let Some(h) = s.capture().pop_into(&mut buf) {
        assert_eq!(h.channels, 3);
        assert!(buf.iter().skip(2).step_by(3).all(|&v| v == 0.0));
        blocks += 1;
    }
    assert_eq!(blocks, 5);
}

#[test]
fn invalid_output_columns_are_refused_each_by_its_kind() {
    let b = backend(FakeEndpoints::Duplex);
    assert!(matches!(
        b.open_manual(request(vec![2])),
        Err(AudioError::InvalidRequest(
            RequestError::OutputColumnOutOfRange {
                output: 2,
                output_channels: 2
            }
        ))
    ));
    assert!(matches!(
        b.open_manual(request(vec![1, 0, 1])),
        Err(AudioError::InvalidRequest(
            RequestError::DuplicateOutputColumn { output: 1 }
        ))
    ));
    // Two devices: capture and playback indices are not one counter.
    assert!(matches!(
        backend(FakeEndpoints::Split).open_manual(request(vec![0])),
        Err(AudioError::Unsupported(
            Unsupported::OutputColumnsWithoutCommonIndex { .. }
        ))
    ));
    assert!(
        backend(FakeEndpoints::Split)
            .open_manual(request(Vec::new()))
            .is_ok(),
        "the same stream without columns opens"
    );
}
