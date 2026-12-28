//! Where the history puts a sound: at the time it was made, whatever window shows it.

use ac2_proto::frame::ColumnTime;

use super::*;

/// A spectrum's windows as the test plays them: every `hop` s a frame ends, each column's
/// level from the Hann window of its own length that ends there.
struct Windows {
    feed: Feed,
    /// Per column: its window, s.
    window: Vec<f64>,
    hop: f64,
}

impl Windows {
    /// One window for every column, or with `multi` one per octave, halving upwards.
    fn new(longest: f64, hop: f64, multi: bool) -> Self {
        let feed = Feed::new(&log_bins());
        let window = feed
            .edges
            .iter()
            .map(|e| match (e.1 / 100.0).log2().floor() {
                o if multi => longest / 2f64.powf(o.clamp(0.0, 5.0)),
                _ => longest,
            })
            .collect();
        Self { feed, window, hop }
    }

    fn times(&self) -> Vec<ColumnTime> {
        self.window
            .iter()
            .map(|w| ColumnTime {
                age: w / 2.0,
                hop: self.hop,
            })
            .collect()
    }

    /// Frames from `from` to `to` s, their levels `level(window, end)`.
    fn play(
        &mut self,
        h: &mut SpectrographHistory,
        (from, to): (f64, f64),
        level: impl Fn(f64, f64) -> f64,
    ) {
        let times = self.times();
        let frames = ((to - from) / self.hop) as usize;
        for k in 1..=frames {
            let end = from + k as f64 * self.hop;
            let levels: Vec<f32> = self.window.iter().map(|w| level(*w, end) as f32).collect();
            self.feed.seq += 1;
            h.push(&SpectrographFrame {
                seq: self.feed.seq,
                at_ns: (end * 1e9) as u64,
                times: &times,
                grid: self.feed.grid,
                edges: &self.feed.edges,
                scale: LevelScale::Dbfs,
                quantity: crate::spectrum::Quantity::Tone,
                level: &levels,
                validity: None,
            });
        }
    }
}

/// The share of a Hann window of `w` s ending at `end` that lies after `t`.
fn after(w: f64, end: f64, t: f64) -> f64 {
    let x = ((end - t) / w).clamp(0.0, 1.0);
    x - (std::f64::consts::TAU * x).sin() / std::f64::consts::TAU
}

/// What a Hann window of `w` s ending at `end` weighs a click at `t` with.
fn weight(w: f64, end: f64, t: f64) -> f64 {
    let x = (end - t) / w;
    if (0.0..=1.0).contains(&x) {
        (std::f64::consts::PI * x).sin().powi(2)
    } else {
        0.0
    }
}

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-6).log10()
}

/// The levels at `hz` by audio time, oldest first, of the slots that have one.
fn column(h: &SpectrographHistory, hz: f64) -> Vec<(f64, f64)> {
    (0..h.slots())
        .rev()
        .filter_map(|back| {
            let t = back_s(h, back)?;
            Some((t, f64::from(h.value_at(hz, t)?)))
        })
        .collect()
}

const HZ: [f64; 6] = [60.0, 300.0, 700.0, 1500.0, 3000.0, 9000.0];

/// A level step stands where it was made: there the amplitude is half way, as the window
/// centred on it holds as much of either level.
#[test]
fn a_step_stands_when_it_was_made() {
    for (window, hop) in [(1.365, 0.176), (0.34, 0.043), (0.0013, 0.0053)] {
        let mut h = SpectrographHistory::new(10);
        let step = 1_006.0;
        let mut w = Windows::new(window, hop, false);
        w.play(&mut h, (1_000.0, 1_009.0), |w, end| {
            db(0.1 - 0.09 * after(w, end, step))
        });
        let c = column(&h, 1500.0);
        let at = c.iter().find(|(_, l)| *l < db(0.055)).expect("a level").0;
        assert!(
            (at - step).abs() <= hop / 2.0 + h.slot_s(),
            "{window}: {at}"
        );
        // The strip that no window is centred on yet, and nothing missing below it.
        let strip =
            h.newest_end_s().expect("a level") - (c.last().expect("a level").0 + h.slot_s() / 2.0);
        let want = (window - hop) / 2.0;
        assert!(
            (strip - want).abs() <= hop / 2.0 + h.slot_s(),
            "{strip} for {want}"
        );
        assert!(c.windows(2).all(|p| p[1].0 - p[0].0 < 1.5 * h.slot_s()));
    }
}

/// A click stands level over frequency though every octave has a window of its own length.
#[test]
fn a_click_stands_level_over_frequency() {
    let mut h = SpectrographHistory::new(10);
    let click = 1_005.0;
    let mut w = Windows::new(0.683, 0.0213, true);
    w.play(&mut h, (1_000.0, 1_008.0), |w, end| {
        db(weight(w, end, click))
    });
    for hz in HZ {
        let (mut sum, mut at) = (0.0, 0.0);
        for (t, l) in column(&h, hz) {
            let p = 10f64.powf(l / 10.0);
            sum += p;
            at += p * t;
        }
        assert!((at / sum - click).abs() < h.slot_s(), "{hz}: {}", at / sum);
    }
}

/// Rows appear in the slot their audio is in, up to the newest frame's end at the top:
/// short windows near it, long ones behind it, nothing standing in for them.
#[test]
fn the_newest_slots_wait_for_their_spectra() {
    let mut h = SpectrographHistory::new(10);
    let mut w = Windows::new(0.683, 0.0213, true);
    w.play(&mut h, (1_000.0, 1_004.0), |_, _| -20.0);
    let strips = HZ.map(|hz| {
        (0..h.slots())
            .find(|b| h.value_at(hz, back_s(&h, *b).expect("a level")).is_some())
            .expect("a level")
    });
    assert!(strips.is_sorted_by(|a, b| a >= b), "{strips:?}");
    assert!(
        (9..=11).contains(&strips[0]) && strips[5] <= 1,
        "{strips:?}"
    );
}

/// After a break the time until the first new window's middle is a gap, and what was
/// there before stays.
#[test]
fn a_break_stays_a_gap() {
    let mut h = SpectrographHistory::new(10);
    let mut w = Windows::new(0.683, 0.0853, false);
    w.play(&mut h, (1_000.0, 1_003.0), |_, _| -20.0);
    h.mark_break();
    // The first window is full 0.683 s after the audio is back at 1004 s.
    w.play(&mut h, (1_004.6, 1_008.0), |_, _| -30.0);
    let c = column(&h, 1500.0);
    let last = c.iter().rfind(|(_, l)| *l == -20.0).expect("a level").0;
    let next = c.iter().find(|(_, l)| *l == -30.0).expect("a level").0;
    assert!((last - (1_003.0 - 0.683 / 2.0)).abs() < 0.12, "{last}");
    assert!((next - (1_004.6 - 0.683 / 2.0)).abs() < 0.12, "{next}");
    assert!(c.iter().all(|(t, _)| *t <= last || *t >= next));
}

/// An average that takes on more frames moves its middle back: what is drawn stays, and
/// the rows go on without a hole once it has passed.
#[test]
fn a_growing_average_leaves_no_hole() {
    let mut h = SpectrographHistory::new(10);
    let mut w = Windows::new(0.0853, 0.0213, false);
    w.play(&mut h, (1_000.0, 1_003.0), |_, _| -20.0);
    let before = column(&h, 1500.0);
    // The same frames averaged over half a second.
    w.window.fill(0.5);
    w.play(&mut h, (1_003.0, 1_006.0), |_, _| -30.0);
    let c = column(&h, 1500.0);
    for (a, b) in c.iter().zip(&before) {
        assert!((a.0 - b.0).abs() < 1e-6 && a.1 == b.1, "{a:?} was {b:?}");
    }
    assert!(c.windows(2).all(|p| p[1].0 - p[0].0 < 1.5 * h.slot_s()));
}

/// The link leaves out frames that draw the same: the steady level held up to the first
/// one that differs, whose own stretch is a hop, not the whole silence.
#[test]
fn a_steady_level_is_held_to_the_next_spectrum() {
    let mut h = SpectrographHistory::new(10);
    let mut w = Windows::new(0.0853, 0.0213, false);
    w.play(&mut h, (1_000.0, 1_002.0), |_, _| -20.0);
    w.play(&mut h, (1_006.0, 1_006.03), |_, _| -30.0);
    let c = column(&h, 1500.0);
    let at = c.iter().find(|(_, l)| *l == -30.0).expect("a level").0;
    assert!((at - (1_006.02 - 0.0427)).abs() < 0.04, "{at}");
    assert!(c.windows(2).all(|p| p[1].0 - p[0].0 < 1.5 * h.slot_s()));
}

/// The cursor reads the slot its line is drawn over and says how long before the picture's
/// top edge that is, also while the axis stands past the newest slot.
#[test]
fn the_cursor_reads_what_it_stands_on() {
    let mut h = SpectrographHistory::new(10);
    let step = 1_006.0;
    let mut w = Windows::new(0.34, 0.0427, false);
    w.play(&mut h, (1_000.0, 1_009.0), |_, end| {
        if end - 0.17 < step { -20.0 } else { -40.0 }
    });
    for lead in [-1.0, 0.0, 2.5] {
        let top = h.axis_s(lead).expect("a level");
        for (at, want) in [(step - 0.1, "−20.0"), (step + 0.1, "−40.0")] {
            let mut view = ViewState {
                cursor_hz: Some(1000.0),
                ..ViewState::default()
            };
            view.spectrum.spectrograph.cursor_at_s = Some(at);
            let input = SpectrographInput {
                lead_slots: lead,
                ..super::input(&h)
            };
            let size = Viewport::new(800.0, 400.0);
            let s = spectrograph_scene(
                &[],
                &Status::default(),
                Ok(&input),
                &view,
                &Theme::dark(),
                size,
            );
            let c = s.cursor.as_ref().expect("a cursor");
            assert!((c.before_s - (top - at)).abs() < 1e-9, "{c:?}");
            assert!(c.lines[1].contains(want), "{lead} {at}: {:?}", c.lines);
            // A click where its line is puts it back there.
            let y = s.time_axis.mapping.to_px(c.before_s);
            let back = s.times.expect("a time axis").at_s(y);
            assert!((back - at).abs() < 1e-3, "{back} for {at}");
        }
    }
}

/// Whoever keeps a picture of the history is told how far back a frame wrote.
#[test]
fn a_frame_tells_the_oldest_slot_it_changed() {
    let mut h = SpectrographHistory::new(10);
    let mut w = Windows::new(0.683, 0.0853, false);
    w.play(&mut h, (1_000.0, 1_003.0), |_, _| -20.0);
    let was = h.revision();
    assert_eq!(h.changed_since(was), None);
    let old: Vec<_> = h.ring().to_vec();
    w.play(&mut h, (1_003.0, 1_003.09), |_, _| -30.0);
    let first = h.changed_since(was).expect("a frame");
    let newest = h.newest_slot().expect("a level");
    assert!((10..=14).contains(&(newest - first)), "{first} of {newest}");
    let n = h.slots() as u64;
    for s in newest + 1 - n..first {
        let at = (s % n) as usize;
        assert_eq!(h.ring()[at], old[at], "slot {s}");
    }
}
