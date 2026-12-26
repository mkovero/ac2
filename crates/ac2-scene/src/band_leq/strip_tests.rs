//! The history strip under the bars: which band it shows, what it draws and says of it.

use ac2_proto::frame::LeqFlags;
use ac2_proto::model::{SplBandHistory, Weighting};
use ac2_proto::units::{Hz, MeasId, Seconds, WallNs};

use super::tests::{band_leq_text, cfg, frame, texts, view};
use super::*;
use crate::leq::{LeqHistory, LeqStripView, StripSpan, band_history_span};

const END: u64 = 1_790_000_000;
const NS: u64 = 1_000_000_000;

fn id(band: f64, minutes: f64, weighting: Weighting) -> BandWindowId {
    BandWindowId {
        band: Hz(band),
        duration: Seconds(minutes * 60.0),
        weighting,
    }
}

/// 63 Hz LZeq 60 min over the last `n` points of `step` s up to `END`: 81 dB, the limit
/// 85 dB until 100 points before the end, then 80 dB and over; the sixth last not judged.
fn log(n: u64, step: u32) -> SplBandHistory {
    let back = |k: u64| n - 1 - k;
    SplBandHistory {
        meas: MeasId(4),
        windows: vec![id(63.0, 60.0, Weighting::Z)],
        scale: LevelScale::DbSpl,
        step_s: step,
        first_second: Some(0),
        last_second: Some(n * u64::from(step) - 1),
        log_start: None,
        log_until: None,
        second: (0..n).map(|k| (k + 1) * u64::from(step) - 1).collect(),
        at: (0..n)
            .map(|k| WallNs((END - back(k) * u64::from(step)) * NS))
            .collect(),
        leq: vec![vec![81.0; n as usize]],
        limit: vec![
            (0..n)
                .map(|k| match back(k) {
                    5 => f32::NAN,
                    100.. => 85.0,
                    _ => 80.0,
                })
                .collect(),
        ],
        over: vec![(0..n).map(|k| back(k) < 100 && back(k) != 5).collect()],
    }
}

fn history(n: u64) -> LeqHistory {
    let mut h = LeqHistory::default();
    h.backfill_band(&log(n, 1), 0);
    h
}

fn drawn(
    pick: Option<BandWindowId>,
    h: &LeqHistory,
    look: LeqStripView<'_>,
    size: Viewport,
) -> BandLeqScene {
    let (c, f) = (cfg(), frame());
    let mut v = view(&c, &f);
    v.strip = shown_band(&v.text, pick, None).map(|shown| BandStripView {
        shown,
        history: h,
        live_s: band_history_span(&c),
        look,
    });
    band_leq_scene(&v, &Status::default(), &Theme::dark(), size)
}

const SIZE: Viewport = Viewport {
    width: 1200.0,
    height: 900.0,
};

/// The band of the headline until one is picked; a pick the meter no longer has falls back
/// to it; with nothing judged the first bar, not called the worst.
#[test]
fn the_strip_shows_the_worst_band_until_one_is_picked() {
    let (c, f) = (cfg(), frame());
    let t = band_leq_text(&c, &f, PlotChrome::Full);
    let s = shown_band(&t, None, None).expect("bars");
    assert_eq!(
        (s.name.as_str(), s.note),
        ("63 Hz band LZeq 60 min", Some("worst band"))
    );
    assert_eq!(s.id, id(63.0, 60.0, Weighting::Z));
    let a80 = id(80.0, 15.0, Weighting::A);
    let s = shown_band(&t, Some(a80), None).expect("bars");
    assert_eq!((s.name.as_str(), s.note), ("80 Hz band LAeq 15 min", None));
    assert_eq!(s.id, a80);
    let gone = shown_band(&t, Some(id(80.0, 16.0, Weighting::A)), None).expect("bars");
    assert_eq!(gone.id, id(63.0, 60.0, Weighting::Z));

    // Held while looking back: called the worst only while it is.
    let s = shown_band(&t, None, Some(a80)).expect("bars");
    assert_eq!((s.id, s.note), (a80, None));
    let s = shown_band(&t, None, Some(id(63.0, 60.0, Weighting::Z))).expect("bars");
    assert_eq!(s.note, Some("worst band"));

    let mut quiet = f.clone();
    quiet.flags = vec![LeqFlags::NONE; quiet.flags.len()];
    let t = band_leq_text(&c, &quiet, PlotChrome::Full);
    let s = shown_band(&t, None, None).expect("bars");
    assert_eq!((s.name.as_str(), s.note), ("20 Hz band LZeq 60 min", None));
}

/// The strip under the bars: named with its window and weighting, its limit stepping where
/// the night began and broken where nothing was judged, red where it was over.
#[test]
fn the_strip_draws_the_band_against_the_limit_of_its_time() {
    let h = history(7200);
    let s = drawn(None, &h, LeqStripView::default(), SIZE);
    let strip = s.history.as_ref().expect("a strip");
    let legend = "63 Hz band LZeq 60 min · worst band";
    assert!(texts(&s).iter().any(|t| t == legend), "{:?}", texts(&s));
    let l = &strip.lines[0];
    assert_eq!(l.limit_y, None);
    let y = |db: f64| strip.y.mapping.to_px(db);
    let runs: Vec<&[[f32; 2]]> = l.limits.split(|p| p[0].is_nan()).collect();
    assert_eq!(runs.len(), 2, "{:?}", l.limits);
    let ys: Vec<f32> = runs[0].iter().map(|p| p[1]).collect();
    assert_eq!(ys, [y(85.0), y(85.0), y(80.0), y(80.0)]);
    assert!(runs[1].iter().all(|p| p[1] == y(80.0)));
    // The step is straight down, 100 s before the end.
    assert_eq!(runs[0][1][0], runs[0][2][0]);
    let px_s = strip.plot.w / (strip.to - strip.from) as f32;
    assert!((strip.plot.right() - runs[0][1][0] - 100.0 * px_s).abs() < 2.0 * px_s);
    assert_eq!(l.over.len(), 2);
    // Every column stands clear of the strip, and is what a click picks.
    assert_eq!(s.picks.len(), 22);
    for (r, _) in &s.picks {
        assert!(r.bottom() < strip.plot.y);
    }
    let (r, picked) = s.picks[5];
    assert_eq!((r, picked), (s.columns[0][5], id(63.0, 60.0, Weighting::Z)));

    // A pane too short for a strip keeps the bars alone.
    let low = Viewport {
        height: 340.0,
        ..SIZE
    };
    let s = drawn(None, &h, LeqStripView::default(), low);
    assert!(s.history.is_none() && s.picks.is_empty());
}

/// Looking back: the caption, and the cursor's reading with the limit of its time.
#[test]
fn looking_back_the_cursor_reads_the_limit_then() {
    let span = LeqHistory::from_band_span(&log(400, 10), 0);
    let h = LeqHistory::default();
    let end = END as f64;
    let look = |cursor| LeqStripView {
        span: StripSpan {
            span: Some((end - 3600.0, end)),
            utc_offset_s: 0,
        },
        points: Some(&span),
        cursor: Some(cursor),
        live_key: Some("Home".into()),
        ..LeqStripView::default()
    };
    let read = |cursor| {
        let s = drawn(None, &h, look(cursor), SIZE);
        assert_eq!(s.plates().len(), 1);
        let r = s.strip_readout.expect("a reading");
        (r.time, r.rows[0].text.clone(), r.rows[0].over)
    };
    let (time, text, over) = read(end - 1505.0);
    assert!(time.ends_with("· highest"), "{time}");
    assert_eq!(
        text,
        "63 Hz band LZeq 60 min  81.0 dB SPL · limit 85.0 dB SPL"
    );
    assert!(!over);
    let (_, text, over) = read(end - 505.0);
    assert!(text.ends_with("limit 80.0 dB SPL · over"), "{text}");
    assert!(over);
    // Not judged then: the level alone.
    let (_, text, _) = read(end - 55.0);
    assert!(text.ends_with("81.0 dB SPL"), "{text}");
    let s = drawn(None, &h, look(end), SIZE);
    let caption = s.strip_caption.expect("a caption");
    assert!(caption.starts_with("history · ") && caption.ends_with("Home: live"));
}

/// Live frames go on the fetched history: the second both hold is one point.
#[test]
fn frames_continue_the_fetched_history() {
    let mut h = history(60);
    let f = frame();
    h.push_band(&f, 5, END as f64 + 0.02);
    assert_eq!(h.newest(), Some(END as f64 + 0.02));
    h.push_band(&f, 5, END as f64 + 1.02);
    let s = drawn(None, &h, LeqStripView::default(), SIZE);
    let strip = s.history.expect("a strip");
    assert_eq!(strip.lines.len(), 1);
    assert!(strip.lines[0].points.iter().all(|p| p[0].is_finite()));
    // Fetched again meanwhile, what came live stays on top.
    h.backfill_band(&log(60, 1), 0);
    assert_eq!(h.newest(), Some(END as f64 + 1.02));
    assert_eq!(h.oldest(), Some(END as f64 - 59.0));
}
