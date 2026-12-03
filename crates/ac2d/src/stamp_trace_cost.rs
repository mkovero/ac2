//! What a second's miss costs on the fan-out thread, at 96 kHz: run by hand, in release,
//! with `--run-ignored only`; it prints µs a call.

use std::time::Instant;

use ac2_audio::BlockFlags;

use super::*;

const RATE: u32 = 96_000;

#[test]
#[ignore = "a timing, printed: run by hand in release"]
fn a_seconds_miss_costs() {
    for period in [64u32, 128, 256, 512] {
        let mut t = StampTrace::new(f64::from(RATE), period, true, false);
        let r = t.0.as_mut().expect("traced");
        let blocks = 40 * u64::from(RATE / period);
        for k in 0..blocks {
            let start = k * u64::from(period);
            let at = start * 1_000_000_000 / u64::from(RATE) + 5_000_000_000;
            let mut b = Block::new(
                start,
                period,
                1,
                BlockFlags::NONE,
                0,
                vec![0.0; period as usize],
            );
            b.host_ns = at + (k * 7_919 % 13) * 1_000;
            b.capture_stamp = true;
            b.callback_ns = at + 2_000_000;
            r.push(&b);
        }
        r.d.fine = (0..450u64)
            .map(|k| (k * 100_000_000 + 5_000_000_000, 3e9 + 840.0 * k as f64))
            .collect();
        let calls = 2_000;
        let mut kept = 0;
        r.second_miss();
        let t0 = Instant::now();
        for _ in 0..calls {
            kept += usize::from(std::hint::black_box(r.second_miss()).is_some());
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / f64::from(calls);
        assert_eq!(kept, calls as usize);
        eprintln!("96 kHz, {period} frames: {us:.1} µs a call");
    }
}
