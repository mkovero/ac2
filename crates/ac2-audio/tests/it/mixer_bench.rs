//! Bench-style test: callback cost of the generator mixer with 64 outputs, each carried by
//! its own firing generator (a sine per slot, every slot under a gate), against the same
//! stream with every slot silent. Runs through the fake backend's manual driver in blocks
//! of 256 frames at 48 and 96 kHz; the difference is what the mixer adds to a callback.
//! Prints timings and never fails on them:
//!
//! ```text
//! cargo test -p ac2-audio --release --test it mixer_bench:: -- --nocapture
//! ```

use std::time::{Duration, Instant};

use ac2_audio::generator::Sine;
use ac2_audio::{
    DuplexRequest, FakeBackend, FakeConfig, FakeDriver, MaxLevel, OutputSource, OutputState, Route,
    Slot, generator,
};

const OUTPUTS: u16 = 64;
const BLOCK: u32 = 256;

/// Blocks per timed run, and runs: many short runs, so the best of them misses the
/// scheduler on a busy machine; few in debug builds, where the numbers mean nothing and
/// only the code path is exercised.
fn plan() -> (u64, usize) {
    if cfg!(debug_assertions) {
        (20, 1)
    } else {
        (200, 30)
    }
}

/// A 64-output stream; with `firing`, every slot plays its own sine on its own output.
fn rig(
    fs: u32,
    firing: bool,
) -> (
    FakeDriver,
    ac2_audio::DuplexStream,
    ac2_audio::GeneratorHandle,
) {
    let backend = FakeBackend::new(FakeConfig {
        sample_rate: fs,
        block_frames: BLOCK,
        inputs: 1,
        outputs: OUTPUTS,
        ..FakeConfig::default()
    })
    .expect("config");
    let (mut g, port) = generator(OUTPUTS).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    let until = Instant::now() + Duration::from_secs(3600);
    for i in 0..OUTPUTS {
        let s = Slot::new(i);
        g.set_routes(s, &[Route::unity(i)]).expect("routes");
        if firing {
            let sine = Sine::new(100.0 + 10.0 * f64::from(i), fs, 0.01);
            let level = sine.level();
            let n = g.set_source(s, Box::new(sine), level).expect("queue");
            g.fire(s, n, Some(until)).expect("fire");
        }
    }
    let mut req = DuplexRequest::new(
        vec![0],
        OUTPUTS,
        MaxLevel::from_peak_db(-6.0).expect("level"),
    );
    req.output = OutputSource::Generator(port);
    req.sample_rate = Some(fs);
    let (stream, driver) = backend.open_manual(req).expect("open");
    (driver, stream, g)
}

/// Best wall time per block over `runs` runs of `blocks` blocks, after a warm-up that also
/// takes every slot through its fade-in.
fn per_block(d: &mut FakeDriver, s: &mut ac2_audio::DuplexStream, blocks: u64, runs: usize) -> f64 {
    let drain = |s: &mut ac2_audio::DuplexStream| {
        let mut buf = Vec::new();
        while s.capture().pop_into(&mut buf).is_some() {}
    };
    d.run_blocks(20);
    drain(s);
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        d.run_blocks(blocks);
        best = best.min(t.elapsed().as_secs_f64() / blocks as f64);
        drain(s);
    }
    best
}

#[test]
fn sixty_four_outputs_each_firing_its_own_generator() {
    let (blocks, runs) = plan();
    for fs in [48_000u32, 96_000] {
        let (mut d, mut s, _g) = rig(fs, false);
        let idle = per_block(&mut d, &mut s, blocks, runs);
        let (mut d, mut s, g) = rig(fs, true);
        let firing = per_block(&mut d, &mut s, blocks, runs);
        assert!((0..OUTPUTS).all(|i| g.state(Slot::new(i)) == OutputState::Active));
        assert_eq!(s.output_stats().limited_samples, 0);
        let period = f64::from(BLOCK) / f64::from(fs);
        let mixer = (firing - idle).max(0.0);
        println!(
            "mixer fs {fs}, {OUTPUTS} outputs firing, blocks of {BLOCK}: {:.1} µs per callback \
             ({:.2} % of the {:.2} ms period; idle stream {:.1} µs, firing {:.1} µs)",
            mixer * 1e6,
            100.0 * mixer / period,
            period * 1e3,
            idle * 1e6,
            firing * 1e6,
        );
    }
}
