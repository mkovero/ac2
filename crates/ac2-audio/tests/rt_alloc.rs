//! The callback path must not allocate or free. A counting global allocator watches the
//! test thread while it runs simulated callbacks, which exercise the same transport, clock,
//! event latch, renderer (fades, source swaps, limiting) and history code as the real
//! backends.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeFault, FakePath, InputContent};
use ac2_audio::generator::{Sine, WhiteNoise};
use ac2_audio::{
    DuplexRequest, FakeBackend, FakeConfig, Gain, HistoryRequest, MaxLevel, OutputSource, Route,
    Slot, SourceLevel, generator,
};

struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static EVENTS: Cell<u64> = const { Cell::new(0) };
}

fn note() {
    // `try_with`: the allocator also runs while thread-locals are being torn down.
    let _ = ARMED.try_with(|armed| {
        if armed.get() {
            let _ = EVENTS.try_with(|e| e.set(e.get() + 1));
        }
    });
}

// SAFETY: forwards every call unchanged to the system allocator; only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: same contract as our caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        note();
        // SAFETY: same contract as our caller's.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note();
        // SAFETY: same contract as our caller's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Allocations and frees made by `f` on this thread.
fn count(f: impl FnOnce()) -> u64 {
    EVENTS.with(|e| e.set(0));
    ARMED.with(|a| a.set(true));
    f();
    ARMED.with(|a| a.set(false));
    EVENTS.with(Cell::get)
}

#[test]
fn simulated_callbacks_do_not_allocate() {
    // The guard itself must see allocations, or the zeros below prove nothing.
    assert!(count(|| drop(std::hint::black_box(vec![1u8; 16]))) >= 2);

    let backend = FakeBackend::new(FakeConfig {
        input_noise_rms: 0.001,
        drift_ppm: 50.0,
        paths: vec![
            FakePath::loopback(0, 1, 400),
            FakePath::acoustic(0, 0, 900, vec![0.5, 0.3, -0.1], 0.01),
        ],
        faults: vec![
            FakeFault::XrunFlag { at_block: 5 },
            FakeFault::Xrun {
                at_block: 9,
                lost_frames: 300,
            },
            FakeFault::ConfigChange { at_block: 12 },
            FakeFault::DropOutputFrames {
                at_output_sample: 4000,
                frames: 17,
            },
            FakeFault::RepeatOutputFrames {
                at_output_sample: 8000,
                frames: 64,
            },
        ],
        ..FakeConfig::default()
    })
    .expect("config");
    let (mut g, port) = generator(2).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    g.set_routes(Slot::FIRST, &Route::unity_all(&[0, 1]))
        .expect("routes");
    // Declared at a crest of 1 so the handle admits it: the limiter must run here.
    let first = g
        .set_source(
            Slot::FIRST,
            Box::new(WhiteNoise::new(0.5, 1)),
            SourceLevel::fixed(0.5, 1.0),
        )
        .expect("queue");
    g.fire(Slot::FIRST, first, None).expect("fire");
    let mut req = DuplexRequest::new(
        vec![0, 1, 2],
        2,
        MaxLevel::from_peak_db(-12.0).expect("level"),
    );
    req.output = OutputSource::Generator(port);
    req.history = Some(HistoryRequest::channel(0));
    req.output_columns = vec![1, 0];
    req.ring_seconds = 0.1; // Small, so the overflow path runs too.
    let (stream, mut driver) = backend.open_manual(req).expect("open");

    assert_eq!(
        count(|| driver.run_blocks(30)),
        0,
        "steady state, faults, limiting"
    );

    // A source swap: the box is allocated here, on the control side...
    let sine = Sine::new(997.0, 48_000, 0.1);
    let declared = sine.level();
    let next = g
        .set_source(Slot::FIRST, Box::new(sine), declared)
        .expect("queue");
    g.fire(Slot::FIRST, next, None).expect("fire");
    g.set_gain(Slot::FIRST, Gain::from_db(-3.0).expect("gain"));
    // ...and the fade, swap and hand-back on the callback side must not allocate or free.
    assert_eq!(count(|| driver.run_blocks(30)), 0, "swap and gain ramp");
    assert_eq!(g.collect_retired(), 1);

    stream.begin_stop();
    assert_eq!(count(|| driver.run_blocks(10)), 0, "fade-out");
    assert!(
        stream.transport_stats().blocks_dropped > 0,
        "overflow path exercised"
    );
    assert!(
        stream.output_stats().limited_samples > 0,
        "limiter exercised"
    );
}

#[test]
fn the_shared_signal_and_clock_steps_do_not_allocate() {
    let backend = FakeBackend::new(FakeConfig {
        input_content: InputContent::TrueTimeNoise { delay_ns: 250_000 },
        audio_clock_ppm: 7.0,
        faults: vec![
            FakeFault::Xrun {
                at_block: 4,
                lost_frames: 300,
            },
            FakeFault::ClockStep {
                at_block: 8,
                ppb: 5_600,
            },
            FakeFault::NoCaptureStamps {
                at_block: 10,
                blocks: 3,
            },
        ],
        ..FakeConfig::default()
    })
    .expect("config");
    let req = DuplexRequest::new(vec![0, 1], 2, MaxLevel::from_peak_db(-12.0).expect("level"));
    let (_stream, mut driver) = backend.open_manual(req).expect("open");
    assert_eq!(
        count(|| driver.run_blocks(20)),
        0,
        "noise, steps, no stamps"
    );
}

#[test]
fn tones_on_many_inputs_do_not_allocate() {
    let backend = FakeBackend::new(FakeConfig {
        sample_rate: 96_000,
        inputs: 128,
        input_content: InputContent::Tones,
        audio_clock_ppm: 50.0,
        ..FakeConfig::default()
    })
    .expect("config");
    let req = DuplexRequest::new(
        (0..128).collect(),
        2,
        MaxLevel::from_peak_db(-12.0).expect("level"),
    );
    let (_stream, mut driver) = backend.open_manual(req).expect("open");
    driver.run_blocks(2);
    assert_eq!(count(|| driver.run_blocks(20)), 0, "tones");
}

#[test]
fn sixty_four_slots_on_sixty_four_outputs_do_not_allocate() {
    const OUTPUTS: u16 = 64;
    let backend = FakeBackend::new(FakeConfig {
        outputs: OUTPUTS,
        ..FakeConfig::default()
    })
    .expect("config");
    let (mut g, port) = generator(OUTPUTS).expect("outputs");
    g.set_ceiling_rms(1.0).expect("ceiling");
    for i in 0..OUTPUTS {
        let s = Slot::new(i);
        g.set_routes(s, &Route::unity_all(&[i])).expect("routes");
        let sine = Sine::new(100.0 + f64::from(i), 48_000, 0.01);
        let declared = sine.level();
        let n = g.set_source(s, Box::new(sine), declared).expect("queue");
        g.fire(s, n, Some(Instant::now() + Duration::from_secs(60)))
            .expect("fire");
    }
    let mut req = DuplexRequest::new(
        vec![0, 1],
        OUTPUTS,
        MaxLevel::from_peak_db(-12.0).expect("level"),
    );
    req.output = OutputSource::Generator(port);
    req.history = Some(HistoryRequest::channel(0));
    let (stream, mut driver) = backend.open_manual(req).expect("open");
    assert_eq!(count(|| driver.run_blocks(30)), 0, "every slot playing");

    // Source swaps, re-routes onto freed outputs and stops, all slots at once.
    let mut gens = Vec::new();
    for i in 0..OUTPUTS {
        let s = Slot::new(i);
        let n = g
            .set_source(
                s,
                Box::new(WhiteNoise::new(0.01, u64::from(i))),
                SourceLevel::fixed(0.01, 6.0),
            )
            .expect("queue");
        g.fire(s, n, Some(Instant::now() + Duration::from_secs(60)))
            .expect("fire");
        gens.push(n);
    }
    for i in (0..OUTPUTS).step_by(2) {
        g.set_routes(Slot::new(i), &[]).expect("release");
        g.set_routes(Slot::new(i + 1), &Route::unity_all(&[i, i + 1]))
            .expect("take");
    }
    assert_eq!(count(|| driver.run_blocks(30)), 0, "swaps and re-routes");
    assert_eq!(g.collect_retired(), usize::from(OUTPUTS));
    // Gates trip on every other slot, the rest stop one by one; stale fires are dropped.
    for i in 0..OUTPUTS {
        let s = Slot::new(i);
        if i % 2 == 0 {
            g.refresh(s, Instant::now());
        } else {
            g.stop(s);
            let _ = g.fire(s, gens[usize::from(i)], None);
        }
    }
    assert_eq!(count(|| driver.run_blocks(30)), 0, "trips, stops and drops");
    assert!(
        (0..OUTPUTS)
            .step_by(2)
            .all(|i| g.take_tripped(Slot::new(i)))
    );
    assert_eq!(
        g.collect_retired(),
        usize::from(OUTPUTS),
        "every source back"
    );
    g.stop_all();
    assert_eq!(count(|| driver.run_blocks(10)), 0, "fade-out");
    assert_eq!(stream.output_stats().limited_samples, 0);
    assert!((0..OUTPUTS).all(|i| g.state(Slot::new(i)) == ac2_audio::OutputState::Silent));
}
