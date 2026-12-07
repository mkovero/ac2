//! The runs' suspend check against the stream's capture: a stall of the job or the fan-out
//! leaves the run whole and its time counted once; a capture that stood still while the boot
//! clock ran ends the run.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ac2_proto::model::{LeqConfig, LeqWindow, Weighting};
use ac2_proto::units::{Db, Seconds};

use super::Spl;
use super::gap_tests::{BLOCK, FS, block, spl_with};
use crate::hostclock::boot_ahead;
use crate::jobs::Analysis;
use crate::leq_log::{self, LeqLog};

/// A sample `s` seconds into the stream.
fn at(s: f64) -> u64 {
    (s * f64::from(FS)) as u64
}

/// A meter with one window longer than any run here, so its elapsed counts every second.
fn meter() -> (Spl, leq_log::SharedLog, Arc<AtomicU64>) {
    let log: leq_log::SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    let captured = Arc::new(AtomicU64::new(0));
    let leq = LeqConfig {
        windows: vec![LeqWindow {
            cue: None,
            duration: Seconds(3600.0),
            weighting: Weighting::Z,
            limit: None,
            warn_margin: Db(3.0),
        }],
        horizon: Seconds(2.0),
        peaks: Default::default(),
    };
    let s = spl_with(&log, leq, Arc::clone(&captured));
    (s, log, captured)
}

/// Meters the blocks from `from` to `to`, each popped by the fan-out (the capture at least
/// at its end) before the job takes it.
fn feed(s: &mut Spl, captured: &AtomicU64, from: u64, to: u64) {
    let mut start = from;
    while start < to {
        captured.fetch_max(start + u64::from(BLOCK), Ordering::Release);
        let mut b = block(start, 0.1, false);
        b.wall_ns = 1_000_000_000 + start * 1_000_000_000 / u64::from(FS);
        s.push(&b);
        start += u64::from(BLOCK);
    }
}

/// The window's (elapsed, measured) seconds.
fn window(s: &Spl) -> (u32, f64) {
    let v = s.leq.ring.value(0);
    (v.elapsed, v.measured)
}

/// The runs the logged rows are in.
fn runs(log: &leq_log::SharedLog) -> Vec<u32> {
    let mut r: Vec<u32> = leq_log::lock(log).rows().iter().map(|r| r.run).collect();
    r.dedup();
    r
}

#[test]
fn a_stalled_job_keeps_its_run_and_counts_the_stall_once() {
    let (mut s, log, captured) = meter();
    feed(&mut s, &captured, 0, at(5.0));
    // The job stalls 2.5 s while the capture runs on: its backlog waits in its queue.
    boot_ahead::advance(2500);
    captured.store(at(7.5), Ordering::Release);
    feed(&mut s, &captured, at(5.0), at(10.0));
    assert_eq!(runs(&log).len(), 1, "{:?}", runs(&log));
    let (elapsed, measured) = window(&s);
    assert!((9..=10).contains(&elapsed), "{elapsed}");
    assert!(
        f64::from(elapsed) - measured < 0.01,
        "{elapsed} s, {measured} s"
    );
}

#[test]
fn a_capture_standing_still_while_the_boot_clock_runs_ends_the_run() {
    let (mut s, log, captured) = meter();
    feed(&mut s, &captured, 0, at(5.0));
    // Suspended 2.5 s: no audio captured, the boot clock counting on.
    boot_ahead::advance(2500);
    feed(&mut s, &captured, at(5.0), at(8.0));
    assert_eq!(runs(&log).len(), 2, "{:?}", runs(&log));
    // The windows age by the whole seconds the boot clock measured, none of them metered.
    let (elapsed, measured) = window(&s);
    assert!(
        f64::from(elapsed) - measured > 1.99,
        "{elapsed} s, {measured} s"
    );
}

#[test]
fn a_stalled_fan_out_whose_ring_dropped_keeps_the_run_and_the_drop_unmeasured_once() {
    let (mut s, log, captured) = meter();
    feed(&mut s, &captured, 0, at(5.0));
    // The fan-out stalls 3 s: the capture ring holds 5–7 s and drops 7–8 s. Its first pass
    // after the stall pops what the ring held.
    boot_ahead::advance(3000);
    captured.store(at(7.0), Ordering::Release);
    feed(&mut s, &captured, at(5.0), at(7.0));
    // The next pass pops the block after the drop: the index jumps by the second dropped.
    feed(&mut s, &captured, at(8.0), at(11.0));
    assert_eq!(runs(&log).len(), 1, "{:?}", runs(&log));
    let (elapsed, measured) = window(&s);
    assert!((10..=11).contains(&elapsed), "{elapsed}");
    let unmeasured = f64::from(elapsed) - measured;
    assert!((unmeasured - 1.0).abs() < 0.01, "{elapsed} s, {measured} s");
}
