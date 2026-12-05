//! The capture line is fed once per block on the daemon's fan-out thread: after
//! construction, nothing it does may allocate or free, through its opening, tracking, a
//! latency step, a reset and a count jump. A counting global allocator watches the test
//! thread, so this test has its process to itself.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use ac2_core::capture_line::{CaptureLine, CaptureLineConfig, CaptureLineState};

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

fn count(f: impl FnOnce()) -> u64 {
    EVENTS.with(|e| e.set(0));
    ARMED.with(|a| a.set(true));
    f();
    ARMED.with(|a| a.set(false));
    EVENTS.with(Cell::get)
}

#[test]
fn the_capture_line_runs_without_allocating() {
    assert!(count(|| drop(std::hint::black_box(vec![1u8; 16]))) >= 2);
    let rate = 48_000.0;
    let period = 256u64;
    let mut line = CaptureLine::new(&CaptureLineConfig::new(rate)).expect("a line");
    let mut tracked = false;
    let n = count(|| {
        // Four simulated minutes: a device 10 ppm fast, wakes up to 84 µs late, a 100 µs
        // latency step at 100 s, a reset at 150 s and a count jump at 200 s.
        let mut frame = 0u64;
        for k in 0..45_000u64 {
            let t = (k * period) as f64 / rate;
            if k == 28_125 {
                line.reset();
            }
            if k == 37_500 {
                frame += 10 * 48_000;
            }
            let step = if t >= 100.0 { 100_000.0 } else { 0.0 };
            let jitter = (k * 7 % 13) as f64 * 84_000.0 / 13.0;
            let wake = (frame + period) as f64 * 1e9 / rate * (1.0 + 10e-6) + 2e6 + jitter + step;
            line.observe(frame, 1_000_000_000_000 + wake as i64);
            let _ = std::hint::black_box(line.capture_ns(frame));
            let _ = std::hint::black_box(line.uncertainty_at(frame));
            if let CaptureLineState::Tracking(_) = std::hint::black_box(line.state()) {
                tracked = true;
            }
            frame += period;
        }
    });
    assert!(tracked, "the line never tracked");
    assert_eq!(n, 0, "the capture line allocated or freed {n} times");
}
