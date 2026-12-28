//! `Mtw::stale`: which columns still hold audio from before a pause in the averages.

use super::*;
use ac2_core::live_ir::LiveIr;

const FS: f64 = 48_000.0;
/// How long an average may stand still, in samples.
const BOUND: u64 = 4 * 48_000;
const CHUNK: usize = 1024;

/// An engine fed noise in chunks, with the next sample index.
struct Fed {
    m: Mtw,
    at: usize,
    x: Vec<f64>,
}

impl Fed {
    fn new(averaging: Averaging) -> Self {
        let mut m = engine(FS, averaging, 0);
        m.set_stale_after(BOUND);
        Self {
            m,
            at: 0,
            x: Noise(11).vec(CHUNK, 0.2),
        }
    }

    /// Feed `n` chunks; whether any push reported a change of what is stale.
    fn feed(&mut self, n: usize, gate: SampleGate) -> bool {
        (0..n).fold(false, |c, _| {
            let was = self.m.stale();
            let out = self
                .m
                .push(self.at as u64, &self.x, &self.x, gate)
                .expect("push");
            self.at += CHUNK;
            assert_eq!(out.stale_changed, self.m.stale() != was);
            c | out.stale_changed
        })
    }

    fn fill(&mut self) {
        for _ in 0..10_000 {
            if self.m.fill() >= 1.0 {
                return;
            }
            self.feed(1, SampleGate::Accept);
        }
        panic!("never full");
    }

    /// Top of what is stale, `None` when nothing is; what is stale starts at the bottom.
    fn stale_below(&self) -> Option<f64> {
        let s = self.m.stale();
        let first = s.first()?;
        // The lowest columns no bin falls in.
        assert!(first.lo_hz < 30.0, "{first:?}");
        Some(s.last()?.hi_hz)
    }
}

const PAUSE: usize = 2 * BOUND as usize / CHUNK;

fn highs_first_lows_last(averaging: Averaging) {
    let mut f = Fed::new(averaging);
    f.fill();
    assert!(f.m.stale().is_empty());
    let paused = f.at as u64;
    assert!(f.feed(PAUSE, SampleGate::Reject));
    // The whole served band, each run dated before the pause.
    let all = f.stale_below().expect("stale");
    assert!(all > 20_000.0, "{all}");
    for s in f.m.stale() {
        assert!(s.newest <= paused && paused - s.newest < 24_000, "{s:?}");
    }
    let resumed = f.at as u64;
    let mut tops = vec![all];
    let mut needed = Vec::new();
    for _ in 0..10_000 {
        f.feed(1, SampleGate::Accept);
        let top = f.stale_below().unwrap_or(0.0);
        if top != *tops.last().expect("tops") {
            tops.push(top);
            needed.push(f.at as u64 - resumed);
        }
        if top == 0.0 {
            break;
        }
    }
    let x = f.m.layout().crossovers.clone();
    assert_eq!(tops.len(), 4, "{tops:?}");
    // What is left is what a stage below serves, up to the top of its blend.
    let half_column = 1.02;
    for (top, c) in tops[1..3].iter().zip(&x) {
        assert!(
            *top <= c.hi_hz * half_column && *top > c.lo_hz,
            "{top} {c:?}"
        );
    }
    assert_eq!(tops[3], 0.0);
    // Each stage is clear exactly when its own average is full of new blocks.
    for ((b, s), needed) in f.m.layout().stages.iter().enumerate().zip(&needed) {
        let full = f.m.stage_averaging()[b].full_blocks().ceil() as usize;
        let least = s.pairs_for_blocks(full);
        let slack = (s.hop * s.factor + CHUNK) as u64;
        assert!(
            *needed >= least && *needed <= least + 2 * slack,
            "stage {b}: {needed} for {least}"
        );
    }
}

#[test]
fn a_fifo_is_stale_until_its_blocks_are_all_new() {
    highs_first_lows_last(Averaging::Fifo { blocks: 8 });
}

#[test]
fn an_exponential_average_is_stale_until_it_is_full_of_new_blocks() {
    highs_first_lows_last(Averaging::Exponential {
        time_constant_s: 0.3,
    });
}

/// A gap between words: the averages stand still for less than the bound.
#[test]
fn a_pause_within_the_bound_marks_nothing() {
    let mut f = Fed::new(Averaging::Fifo { blocks: 8 });
    f.fill();
    for _ in 0..5 {
        // The deepest stage takes its first new block a whole window after the pause.
        let deepest = &f.m.layout().stages[2];
        let window = deepest.pairs_for_blocks(2) as usize;
        let pause = (BOUND as usize - window) / CHUNK - 2;
        assert!(!f.feed(pause, SampleGate::Reject));
        assert!(!f.feed(80, SampleGate::Accept));
    }
    assert!(f.m.stale().is_empty());
}

/// Blocks between two pauses are old by the end of the second: the count starts over.
#[test]
fn a_second_pause_starts_the_count_over() {
    let mut f = Fed::new(Averaging::Fifo { blocks: 8 });
    f.fill();
    f.feed(PAUSE, SampleGate::Reject);
    // The deepest stage gets a few new blocks and is not clear yet.
    f.feed(60, SampleGate::Accept);
    let between = f.m.stale();
    assert!(!between.is_empty());
    f.feed(PAUSE, SampleGate::Reject);
    let after = f.m.stale();
    assert!(after[0].newest > between[0].newest);
    assert!(f.stale_below().is_some_and(|t| t > 20_000.0));
}

#[test]
fn averages_that_start_over_hold_nothing_old() {
    for start_over in [
        (|m: &mut Mtw| m.reset_averages()) as fn(&mut Mtw),
        |m| m.restart(),
        |m| {
            m.set_averaging(Averaging::Fifo { blocks: 4 })
                .expect("averaging");
        },
        |m| {
            m.set_delay(48_000.0);
        },
    ] {
        let mut f = Fed::new(Averaging::Fifo { blocks: 8 });
        f.fill();
        f.feed(PAUSE, SampleGate::Reject);
        assert!(!f.m.stale().is_empty());
        start_over(&mut f.m);
        assert!(f.m.stale().is_empty());
    }
    // A delay step within reach only rotates the averages: they are as old as before.
    let mut f = Fed::new(Averaging::Fifo { blocks: 8 });
    f.fill();
    f.feed(PAUSE, SampleGate::Reject);
    let was = f.m.stale();
    f.m.set_delay(3.5);
    assert_eq!(f.m.stale(), was);
}

/// Nothing averaged yet is not old.
#[test]
fn silence_from_the_start_marks_nothing() {
    let mut f = Fed::new(Averaging::Fifo { blocks: 8 });
    assert!(!f.feed(PAUSE, SampleGate::Reject));
    assert!(f.m.stale().is_empty());
}

/// The impulse response has one average, so one state.
#[test]
fn the_live_response_is_stale_as_a_whole() {
    let stage = Layout::new(FS, Ladder::Standard).expect("layout").stages[0].clone();
    let mut ir = LiveIr::new(FS, Averaging::Fifo { blocks: 8 }, &stage, 0.0).expect("ir");
    ir.set_stale_after(BOUND);
    let x = Noise(12).vec(CHUNK, 0.2);
    let mut at = 0u64;
    let mut feed = |ir: &mut LiveIr, n: usize, gate| {
        for _ in 0..n {
            ir.push(at, &x, &x, gate).expect("push");
            at += CHUNK as u64;
        }
        at
    };
    let paused = feed(&mut ir, 60, SampleGate::Accept);
    assert_eq!(ir.stale_newest(), None);
    feed(&mut ir, PAUSE, SampleGate::Reject);
    let newest = ir.stale_newest().expect("stale");
    assert!(newest <= paused && paused - newest < 8192);
    // 16384 samples and three hops of 4096: 28 chunks.
    feed(&mut ir, 25, SampleGate::Accept);
    assert_eq!(ir.stale_newest(), Some(newest));
    feed(&mut ir, 8, SampleGate::Accept);
    assert_eq!(ir.stale_newest(), None);
}
