//! Where the rows put a sound: at the time it was made, whatever window shows it.

use super::points::{chrome, scene_of};
use super::*;
use crate::view::PlotChrome;
use ac2_proto::frame::ColumnTime;

/// A long window: its middle this far back, a frame every [`HOP_S`].
const AGE_S: f64 = 0.683;
const HOP_S: f64 = 0.176;
/// Above this the windows are as short as their hop.
const SPLIT_HZ: f64 = 1000.0;

/// Ten seconds of frames whose levels drop at audio time `step_s` (after the first frame),
/// low frequencies through a long window; each frame handed to `each`.
fn stepped(step_s: f64, mut each: impl FnMut(&SpectrographHistory)) -> SpectrographHistory {
    let mut h = SpectrographHistory::new(10);
    let mut f = Feed::new(&log_bins());
    let age = |hz: f64| if hz < SPLIT_HZ { AGE_S } else { HOP_S / 2.0 };
    let times: Vec<ColumnTime> = f
        .edges
        .iter()
        .map(|e| ColumnTime {
            age: age(e.0),
            hop: HOP_S,
        })
        .collect();
    for k in 0..(11.0 / HOP_S) as u64 {
        let end = k as f64 * HOP_S;
        let level: Vec<f32> = times
            .iter()
            .map(|t| if end - t.age < step_s { -20.0 } else { -60.0 })
            .collect();
        f.seq += 1;
        h.push(&SpectrographFrame {
            seq: f.seq,
            at_ns: T0 + (end * 1e9) as u64,
            times: &times,
            grid: f.grid,
            edges: &f.edges,
            scale: LevelScale::Dbfs,
            quantity: crate::spectrum::Quantity::Tone,
            level: &level,
            validity: None,
        });
        each(&h);
    }
    h
}

fn column(s: &Skyline, hz: f64) -> usize {
    let (lo, hi) = s.span_hz().expect("a span");
    ((hz / lo).ln() / (hi / lo).ln() * s.cols() as f64) as usize
}

/// A step stands on one row over frequency, at its time; the rows in front of the first
/// middle are empty.
#[test]
fn a_step_stands_on_one_row() {
    let step = 7.0;
    let h = stepped(step, |_| {});
    let s = rebuilt(&h, full_range(), SkylineTier::Full);
    let end = s.newest_end_s().expect("frames");
    let row_s = 1.0 / f64::from(crate::spectrograph::SLOTS_PER_S);
    for hz in [100.0, 5000.0] {
        let col = column(&s, hz);
        let quiet = (0..s.rows())
            .filter(|j| s.row_back(*j).is_some_and(|r| r[col] == -60.0))
            .max()
            .expect("the quiet part");
        let at = end - row_age(&s, quiet) - T0 as f64 / 1e9;
        assert!((at - step).abs() <= HOP_S / 2.0 + 2.0 * row_s, "{hz}: {at}");
    }
    let empty = |hz| row_age(&s, s.newest_level(column(&s, hz)).expect("a level").0);
    let (low, high) = (empty(100.0), empty(5000.0));
    assert!((low - (AGE_S - HOP_S / 2.0)).abs() <= 2.0 * row_s, "{low}");
    assert!(high <= 2.0 * row_s, "{high}");
}

/// A frame writes behind the newest row; folded in as it comes, the rows are the same.
#[test]
fn folding_rows_in_behind_equals_rebuilding() {
    for tier in [SkylineTier::Full, SkylineTier::Bare] {
        let mut s = Skyline::default();
        stepped(7.0, |h| {
            s.update(h, full_range(), tier, SpikeCount::Normal);
            assert!(same(&s, &rebuilt(h, full_range(), tier)));
        });
    }
}

/// The cursor says how long before the front edge its row is, and put on frequency alone
/// it reads the newest level there, not the empty strip.
#[test]
fn the_cursor_reads_its_row() {
    let h = stepped(7.0, |_| {});
    let s = rebuilt(&h, full_range(), SkylineTier::Full);
    let b = (h, s);
    let t0 = T0 as f64 / 1e9;
    let mut view = chrome(PlotChrome::Full);
    view.cursor_hz = Some(100.0);
    let lines = |view: &ViewState| {
        let s = scene_of(&b, None, view, 1.0);
        s.cursor.expect("a cursor").lines.join("\n")
    };
    assert!(lines(&view).contains("−60.0"), "{}", lines(&view));
    for (at, want) in [(6.5, "−20.0"), (7.5, "−60.0")] {
        view.spectrum.spectrograph.cursor_at_s = Some(t0 + at);
        assert!(lines(&view).contains(want), "{}", lines(&view));
        let age = b.0.axis_s(0.0).expect("frames") - (t0 + at);
        let said = format!("{} ago", crate::format::age(age));
        let text = lines(&view);
        assert!(text.contains(&said), "{text}: {said}");
    }
}
