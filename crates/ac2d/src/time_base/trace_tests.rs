//! The time base read through scripted clocks into the trace of this rig's block stamps:
//! the reads ten a second, their placement on the stamp clock and the trace's blocks, first
//! and later, together.

use std::sync::{Arc, Mutex};

use ac2_audio::{BlockFlags, StampClock};

use super::*;
use crate::fanout::Block;
use crate::stamp_trace::{StampTrace, TripNote};

const RATE: u32 = 48_000;
const PERIOD: u32 = 256;
/// Raw time at the script's zero, ns, and D there.
const RAW0: f64 = 1e12;
const D0: f64 = 3e9;

/// The time base ramps +100 µs over 1.5 s from 150 s.
fn ramp(t: f64) -> f64 {
    100_000.0 * ((t - 150.0) / 1.5).clamp(0.0, 1.0)
}

fn d_of(t: f64) -> f64 {
    D0 + 8_400.0 * t + ramp(t)
}

/// The script's world: the time now, s, and whether the stamps move against D.
#[derive(Debug)]
struct World {
    t: Mutex<f64>,
    flipped: bool,
}

impl World {
    fn now(&self) -> f64 {
        *self.t.lock().expect("held")
    }

    /// The stamp clock at time `t`: the steered clock, or one whose moves go the other way.
    fn stamp(&self, t: f64) -> f64 {
        let d = if self.flipped {
            d_of(t) - 2.0 * ramp(t)
        } else {
            d_of(t)
        };
        RAW0 + t * 1e9 + d
    }
}

#[derive(Debug)]
struct Scripted(Arc<World>);

impl Clocks for Scripted {
    fn free_now(&self) -> u64 {
        (RAW0 + self.0.now() * 1e9) as u64
    }
    fn d(&self) -> (u64, Option<i64>) {
        let t = self.0.now();
        (self.free_now(), Some(d_of(t) as i64))
    }
    fn stamp_less(&self, _: &dyn StampClock) -> (Option<i64>, Option<i64>) {
        let t = self.0.now();
        let s = self.0.stamp(t);
        let raw = RAW0 + t * 1e9;
        (Some((s - raw - d_of(t)) as i64), Some((s - raw) as i64))
    }
}

/// The stamp clock is read through [`Scripted`]; this one only says there is one.
#[derive(Debug)]
struct Present;

impl StampClock for Present {
    fn pair(&self) -> Option<ac2_audio::ClockPair> {
        None
    }
    fn now_ns(&self) -> Option<u64> {
        None
    }
    fn system_pair(&self) -> ac2_audio::SystemRead {
        ac2_audio::SystemRead::Gone
    }
    fn refuses_late_reads(&self) -> bool {
        false
    }
}

/// 166 s of blocks stamped on the world's stamp clock, the time base ticked at each wake as
/// the fan-out does; the step's first and later trace blocks.
fn run(flipped: bool) -> (String, String) {
    let world = Arc::new(World {
        t: Mutex::new(0.0),
        flipped,
    });
    let mut tb = TimeBase::with_clocks(
        Some(Arc::new(Present)),
        Some(Box::new(Scripted(world.clone()))),
    );
    let mut trace = StampTrace::new(f64::from(RATE), PERIOD, true, false);
    let (mut first, mut later) = (None, None);
    let index = |t: f64| (t * f64::from(RATE)) as u64;
    for k in 0..(166 * RATE / PERIOD) as u64 {
        let start = k * u64::from(PERIOD);
        let t = start as f64 / f64::from(RATE);
        let mut b = Block::new(
            start,
            PERIOD,
            1,
            BlockFlags::NONE,
            0,
            vec![0.0; PERIOD as usize],
        );
        b.host_ns = world.stamp(t) as u64;
        b.capture_stamp = true;
        b.callback_ns = b.host_ns + 5_373_000;
        // The wake a period and a little after the capture.
        *world.t.lock().expect("held") = t + 0.0057;
        later = later.or(trace.block_text(&b));
        if tb.tick(String::new)
            && let Some(m) = trace.time_base(|d| tb.trace(d))
        {
            tb.stamp_miss(m);
        }
        if first.is_none() && t >= 153.5 {
            let told = trace.trip_text(TripNote {
                who: "far (2)".to_owned(),
                first: index(150.0),
                fit_end: index(148.0),
            });
            first = told.into_iter().last().map(|t| t.text);
        }
    }
    (first.expect("traced"), later.expect("later"))
}

/// Every `stamp less D` value of a trace block's rows, µs.
fn shadow(text: &str) -> Vec<f64> {
    text.lines()
        .filter(|l| l.trim_start().starts_with(['+', '-']))
        .filter_map(|l| l.split("stamp less D ").nth(1))
        .map(|v| v.trim().parse().expect("a number"))
        .collect()
}

/// A ramp of the time base through scripted clocks: the stamp rows carry it, `stamp less
/// D` stays flat in the first block and continues flat in the later one, against the lines
/// frozen with the first. Stamps moving against D leave twice the ramp in it.
#[test]
fn stamps_less_d_read_through_the_clocks_are_flat_through_a_ramp() {
    let (first, later) = run(false);
    assert!(
        first.contains("block stamps run with the steered clock"),
        "{first}"
    );
    let row = |text: &str, at: &str| {
        text.lines()
            .find(|l| l.trim_start().starts_with(at))
            .unwrap_or_else(|| panic!("no row {at}: {text}"))
            .to_owned()
    };
    assert!(
        row(&first, "+2.0 s").contains("stamp -100 / -100 / -100"),
        "{first}"
    );
    let (a, b) = (shadow(&first), shadow(&later));
    assert!(a.len() > 50 && b.len() >= 8, "{first}\n{later}");
    for v in a.iter().chain(&b) {
        assert!(v.abs() <= 1.0, "{v}: {first}\n{later}");
    }
    let (first, _) = run(true);
    assert!(shadow(&first).iter().any(|v| v.abs() >= 190.0), "{first}");
}
