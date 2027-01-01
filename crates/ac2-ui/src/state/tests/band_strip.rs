//! Reducer tests of the history strip under the band meter's bars: whose history is asked
//! for and when, which band it shows, and looking back over it.

use super::*;
use crate::state::leq::strip::StripMsg;
use ac2_proto::FrameData;
use ac2_proto::frame::{BandLeqFrame, BandLeqMeta, BandWindowState, LeqFlags};
use ac2_proto::model::{
    BandCorrection, BandLeqConfig, BandLimitPlace, BandWindow, BandWindowId, CalStatus,
    HistorySpan, SplBandHistory, Weighting,
};
use ac2_proto::units::{Db, DbSpl, Hz};

pub(super) const METER: MeasId = MeasId(4);

fn window(band: f64) -> BandWindow {
    let mut w = BandWindow::minutes(Hz(band), 15, Weighting::Z);
    w.limit = Some(DbSpl(85.0));
    w
}

/// `with_spl`, its meter with a band meter of `windows`.
fn with_bands(windows: Vec<BandWindow>) -> State {
    let mut s = with_spl();
    let spl = s.measurements.iter_mut().find(|m| m.id == METER);
    if let Some(MeasKind::Spl { config }) = spl.map(|m| &mut m.config.kind) {
        config.bands = Some(Box::new(BandLeqConfig {
            windows,
            predicted: None,
            correction: BandCorrection::default(),
            transfer: None,
        }));
    }
    s
}

/// A frame of 50 and 63 Hz at second `at_s`, the worst the one of index `worst`.
pub(super) fn bands(seq: u64, at_s: u64, worst: usize) -> ConnEvent {
    let state = |k: usize, w: &BandWindow| BandWindowState {
        band: w.band,
        duration: w.duration,
        weighting: w.weighting,
        elapsed: w.duration,
        measured: w.duration,
        period: None,
        period_after_horizon: None,
        severity: Some(u8::from(k != worst)),
    };
    let windows = [window(50.0), window(63.0)];
    let judged = LeqFlags::LIMIT.with(LeqFlags::JUDGED);
    let data = FrameData::BandLeq(Box::new(BandLeqFrame {
        meas: METER,
        meta: BandLeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            horizon: Seconds(60.0),
            correction: Db(0.0),
            limits_from: BandLimitPlace::AtMic,
            windows: windows
                .iter()
                .enumerate()
                .map(|(k, w)| state(k, w))
                .collect(),
            predicted: None,
        },
        leq: vec![70.0, 80.0],
        limit: vec![85.0; 2],
        allowed: vec![f32::NAN; 2],
        recover: vec![f32::NAN; 2],
        flags: vec![judged; 2],
    }));
    one_frame(seq, at_s, data)
}

/// What was asked of the band log: window, span and number.
pub(super) fn asked(r: &[Request]) -> Vec<(BandWindowId, HistorySpan, u64)> {
    r.iter()
        .filter_map(|r| match r {
            Request::BandHistory {
                meas,
                window,
                span,
                ask,
            } => {
                assert_eq!(*meas, METER);
                Some((*window, *span, *ask))
            }
            _ => None,
        })
        .collect()
}

/// A reply of `n` points `step` s apart ending at wall second `end`, of a log from wall
/// second 10 000 to 50 000.
fn reply(id: BandWindowId, end: u64, step: u32, n: u64) -> Box<SplBandHistory> {
    let at = |k: u64| end - (n - 1 - k) * u64::from(step);
    let len = n as usize;
    Box::new(SplBandHistory {
        meas: METER,
        windows: vec![id],
        scale: LevelScale::DbSpl,
        step_s: step,
        first_second: Some(0),
        last_second: Some(39_999),
        log_start: Some(WallNs(10_000 * 1_000_000_000)),
        log_until: Some(WallNs(50_000 * 1_000_000_000)),
        second: (0..n).map(|k| at(k) - 10_001).collect(),
        at: (0..n).map(|k| WallNs(at(k) * 1_000_000_000)).collect(),
        leq: vec![vec![75.0; len]],
        limit: vec![vec![85.0; len]],
        over: vec![vec![false; len]],
    })
}

pub(super) fn answer(
    t: &mut T,
    (window, _, ask): (BandWindowId, HistorySpan, u64),
    n: u64,
) -> Vec<Request> {
    t.conn(ConnEvent::BandHistory {
        meas: METER,
        window,
        ask,
        result: Ok(reply(window, 50_000, 1, n)),
    })
}

/// The meter's band view focused, 63 Hz the worst, the strip off.
pub(super) fn band_view() -> (T, PaneId) {
    let mut t = T::new();
    t.conn(mirror(with_bands(vec![window(50.0), window(63.0)])));
    t.key("Alt+4");
    t.st.apply(Msg::Command(CommandId::SplShowBands), &t.keys);
    let r = t.conn(bands(1, 50_000, 1));
    assert!(asked(&r).is_empty(), "no strip, nothing asked for");
    let pane = t.st.layout.focus;
    (t, pane)
}

fn shown(t: &T, pane: PaneId) -> BandWindowId {
    let (of, live_s) = t.st.strip_source(pane).expect("a strip");
    assert_eq!((of.meas, live_s), (METER, 1800.0));
    of.band.expect("a band")
}

fn points(t: &T, id: BandWindowId) -> (f64, f64) {
    let h = &t.st.rig.leq.band(METER, id).expect("kept").points;
    (h.oldest().expect("points"), h.newest().expect("points"))
}

/// The strip's own command leaves the band view on screen; it asks for the worst band's
/// history once, goes on with the frames, and asks for another band when that is the worst.
#[test]
fn the_strip_follows_the_worst_band_and_asks_for_each_once() {
    let (mut t, pane) = band_view();
    let hz = |b| window(b).id();
    let r = t.st.apply(Msg::Command(CommandId::SplLeqHistory), &t.keys);
    assert_eq!(t.st.pane_modes(pane).spl, SplMode::Bands);
    let a = asked(&r);
    assert_eq!(a.len(), 1);
    assert_eq!((a[0].0, shown(&t, pane)), (hz(63.0), hz(63.0)));
    assert_eq!(a[0].1, HistorySpan::Newest { seconds: 14_400 });
    // A frame before the answer: kept over what is rebuilt.
    assert!(asked(&t.conn(bands(2, 50_001, 1))).is_empty());
    assert!(asked(&answer(&mut t, a[0], 600)).is_empty());
    assert_eq!(points(&t, hz(63.0)), (49_401.0, 50_001.0));
    t.conn(bands(3, 50_002, 1));
    assert_eq!(points(&t, hz(63.0)).1, 50_002.0);

    let r = t.conn(bands(4, 50_003, 0));
    let b = asked(&r);
    assert_eq!((b.len(), b[0].0), (1, hz(50.0)));
    answer(&mut t, b[0], 600);
    // Back to 63 Hz: held all the while.
    assert!(asked(&t.conn(bands(5, 50_004, 1))).is_empty());
    assert_eq!(points(&t, hz(63.0)).1, 50_004.0);
    // A late answer to a number no longer asked changes nothing.
    answer(&mut t, (hz(63.0), a[0].1, 999), 14_400);
    assert_eq!(points(&t, hz(63.0)).0, 49_401.0);
    // The columns' style is the Leq windows': its command shows them.
    t.st.apply(Msg::Command(CommandId::SplLeqStyle), &t.keys);
    assert_eq!(t.st.pane_modes(pane).spl, SplMode::MeterLeq);
}

/// A click on a bar shows that band until it is clicked again.
#[test]
fn a_click_picks_the_band_and_again_the_worst() {
    let (mut t, pane) = band_view();
    t.st.modes_mut().leq.history = true;
    let (b50, b63) = (window(50.0).id(), window(63.0).id());
    let r =
        t.st.apply(Msg::LeqStrip(pane, StripMsg::Band(b50)), &t.keys);
    assert_eq!(asked(&r)[0].0, b50);
    t.conn(bands(2, 50_001, 1));
    assert_eq!(shown(&t, pane), b50);
    t.st.apply(Msg::LeqStrip(pane, StripMsg::Band(b50)), &t.keys);
    assert_eq!(shown(&t, pane), b63);
}

/// Looking back asks for the span of the band shown, which stays that band while another
/// becomes the worst; a span refused is said once and not asked for again by itself; Home
/// returns to live and the worst band.
#[test]
fn looking_back_stays_on_one_band() {
    let (mut t, pane) = band_view();
    let (b50, b63) = (window(50.0).id(), window(63.0).id());
    let r = t.st.apply(Msg::Command(CommandId::SplLeqHistory), &t.keys);
    answer(&mut t, asked(&r)[0], 600);
    assert_eq!(t.st.leq_strip_target(), Some(pane));
    let r = t.st.apply(Msg::Command(CommandId::ZoomOut), &t.keys);
    let a = asked(&r);
    assert_eq!((a.len(), a[0].0), (1, b63));
    let HistorySpan::Range { from, to, step_s } = a[0].1 else {
        panic!("{:?}", a[0].1);
    };
    assert!(from < 38_200 && to >= 39_999, "{from}..{to}");
    let of = t.st.strip_source(pane).expect("a strip").0;
    assert!(t.st.strip_view(pane, of, None).loading);
    t.conn(ConnEvent::BandHistory {
        meas: METER,
        window: b63,
        ask: a[0].2,
        result: Ok(reply(b63, 50_000, step_s, 5000)),
    });
    let v = t.st.strip_view(pane, of, None);
    assert!(!v.loading && v.points.is_some());

    // 50 Hz the worst now: its history is not even asked for.
    assert!(asked(&t.conn(bands(2, 50_001, 0))).is_empty());
    assert_eq!(shown(&t, pane), b63);

    // Picked while looking back: the same time of the other band, refused.
    let r =
        t.st.apply(Msg::LeqStrip(pane, StripMsg::Band(b50)), &t.keys);
    let a = asked(&r);
    assert_eq!((a.len(), a[0].0), (1, b50));
    let r = answer(&mut t, a[0], 600);
    let a = asked(&r);
    assert!(matches!(a[..], [(id, HistorySpan::Range { .. }, _)] if id == b50));
    let toasts = t.st.toasts.list.len();
    let r = t.conn(ConnEvent::BandHistory {
        meas: METER,
        window: b50,
        ask: a[0].2,
        result: Err("refused".into()),
    });
    assert!(asked(&r).is_empty());
    assert_eq!(t.st.toasts.list.len(), toasts + 1);
    assert!(asked(&t.conn(bands(3, 50_002, 0))).is_empty());

    t.st.apply(Msg::LeqStrip(pane, StripMsg::Band(b50)), &t.keys);
    t.st.apply(Msg::Command(CommandId::ResetView), &t.keys);
    assert!(!t.st.leq_panes.strips.contains_key(&pane));
    t.conn(bands(4, 50_003, 1));
    assert_eq!(shown(&t, pane), b63);
}

/// A change of the band meter drops what was rebuilt of it and asks again, and leaves the
/// Leq windows' history alone.
#[test]
fn a_changed_band_meter_is_asked_about_again() {
    let (mut t, pane) = band_view();
    let r = t.st.apply(Msg::Command(CommandId::SplLeqHistory), &t.keys);
    answer(&mut t, asked(&r)[0], 600);
    t.st.apply(Msg::Command(CommandId::ZoomOut), &t.keys);
    let mut louder = window(63.0);
    louder.limit = Some(DbSpl(90.0));
    let r = t.conn(mirror(with_bands(vec![window(50.0), louder.clone()])));
    assert_eq!(super::leq::backfill_asked(&r), None);
    assert!(!t.st.leq_panes.strips.contains_key(&pane));
    let a = asked(&r);
    assert_eq!((a.len(), a[0].0), (1, louder.id()));
    let h = &t.st.rig.leq.band(METER, louder.id()).expect("kept").points;
    assert!(h.is_empty());
}
