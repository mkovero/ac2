//! THD+N runs on the spectrum job's thread for every frame: after construction (and the
//! tone set), fitting, subtracting, the residual's FFT and the averages allocate nothing.
//! A counting global allocator watches the test thread, so this test has its process to
//! itself.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use ac2_core::spectrum::{Averaging, SpectrumAnalyzer, SpectrumConfig};
use ac2_core::thdn::{ThdnAnalyzer, ThdnConfig};
use ac2_core::window::Window;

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
fn thdn_frames_without_allocating() {
    assert!(count(|| drop(std::hint::black_box(vec![1u8; 16]))) >= 2);
    let (fs, n, hop) = (96_000.0, 65_536, 8192);
    for averaging in [
        Averaging::Fifo { frames: 16 },
        Averaging::Exponential {
            time_constant_s: 1.0,
        },
    ] {
        let mut spectrum = SpectrumAnalyzer::new(SpectrumConfig {
            fs,
            n,
            hop,
            window: Window::Hann,
            averaging,
            peak_hold: None,
        })
        .expect("spectrum");
        let mut thdn = ThdnAnalyzer::new(ThdnConfig {
            fs,
            n,
            hop,
            every: 4,
            averaging,
        })
        .expect("thdn");
        thdn.set_tone(Some(1000.0), 0);
        // Off a bin and drifting a little, with a harmonic: cold and warm starts, gates.
        let x: Vec<f64> = (0..(4.0 * fs) as usize)
            .map(|i| {
                let t = i as f64 / fs;
                let c = 1000.0 * t + 5e-4 * t * t;
                0.5 * (std::f64::consts::TAU * (c - c.round())).cos()
                    + 1e-4 * (std::f64::consts::TAU * 2.0 * (c - c.round())).cos()
            })
            .collect();
        let allocs = count(|| {
            for chunk in x.chunks(1024) {
                spectrum.push_with(chunk, |h| thdn.frame(h));
            }
        });
        assert!(
            thdn.reading().is_some_and(|r| r.is_ok()),
            "{:?}",
            thdn.reading()
        );
        assert_eq!(allocs, 0, "THD+N allocated or freed {allocs} times");
    }
}
