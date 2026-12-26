//! The band Leq view with its history strip: bars over one band window's hours, rendered and
//! compared with a golden image. The words and values are asserted headless in `ac2-scene`.

use ac2_plot::Viewport;
use ac2_proto::frame::{BandLeqFrame, BandLeqMeta, BandWindowState, LeqFlags};
use ac2_proto::model::{
    BandLeqConfig, BandLimitPlace, BandPeriod, BandWindow, CalStatus, LevelScale, SplBandHistory,
    Weighting,
};
use ac2_proto::units::{Db, DbSpl, Hz, MeasId, Seconds, WallNs};
use ac2_scene::band_leq::{BandLeqView, BandStripView, band_leq_scene, band_leq_text, shown_band};
use ac2_scene::banner::Status;
use ac2_scene::leq::{LeqHistory, LeqStripView, StripSpan, band_history_span};
use ac2_scene::theme::Theme;
use ac2_scene::view::PlotChrome;
use ac2_testkit::image::ImageTolerance;

use crate::common::{golden, gpu, render_on, renderer};

const NS: u64 = 1_000_000_000;

/// Eight low bands over an hour, 63 Hz over its limit. The strip looks back over three hours
/// of it: under the day's limit, then the night's 5 dB lower one, which it goes over; the
/// cursor stands on a minute that is over.
#[test]
fn band_strip_steps_to_the_night_limit() {
    let Some(gpu) = gpu("band_strip_steps_to_the_night_limit") else {
        return;
    };
    let bands = [31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0];
    let leq = [61.0, 62.5, 66.0, 73.2, 64.0, 60.0, 57.5, 55.0f32];
    let limit = [78.0, 76.0, 74.0, 70.0, 70.0, 68.0, 66.0, 64.0f32];
    let n = bands.len();
    let cfg = BandLeqConfig {
        windows: bands
            .iter()
            .zip(limit)
            .map(|(b, l)| {
                let mut w = BandWindow::minutes(Hz(*b), 60, Weighting::Z);
                w.limit = Some(DbSpl(f64::from(l)));
                w.day_offset = Some(Db(5.0));
                w
            })
            .collect(),
        predicted: None,
        correction: Default::default(),
        transfer: None,
    };
    let frame = BandLeqFrame {
        meas: MeasId(4),
        meta: BandLeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            horizon: Seconds(60.0),
            correction: Db(0.0),
            limits_from: BandLimitPlace::AtMic,
            windows: (0..n)
                .map(|i| BandWindowState {
                    band: Hz(bands[i]),
                    duration: Seconds(3600.0),
                    weighting: Weighting::Z,
                    elapsed: Seconds(3600.0),
                    measured: Seconds(3600.0),
                    period: Some(BandPeriod::Night),
                    period_after_horizon: Some(BandPeriod::Night),
                    severity: Some(u8::from(i != 3)),
                })
                .collect(),
            predicted: None,
        },
        leq: leq.to_vec(),
        limit: limit.to_vec(),
        allowed: vec![f32::NAN; n],
        recover: vec![f32::NAN; n],
        flags: (0..n)
            .map(|i| {
                let f = LeqFlags::LIMIT.with(LeqFlags::JUDGED);
                if i == 3 { f.with(LeqFlags::OVER) } else { f }
            })
            .collect(),
    };
    // 180 one-minute points; the night begins at the 90th.
    let end_s: u64 = 1_791_046_920;
    let level = |k: u64| 66.0 + 6.0 * (k as f32 / 22.0).sin() + k as f32 * 0.02;
    let night = |k: u64| k >= 90;
    let log = SplBandHistory {
        meas: MeasId(4),
        windows: vec![cfg.windows[3].id()],
        scale: LevelScale::DbSpl,
        step_s: 60,
        first_second: Some(0),
        last_second: Some(10_799),
        log_start: Some(WallNs((end_s - 10_800) * NS)),
        log_until: Some(WallNs(end_s * NS)),
        second: (0..180u64).map(|k| k * 60 + 59).collect(),
        at: (0..180u64)
            .map(|k| WallNs((end_s - (179 - k) * 60) * NS))
            .collect(),
        leq: vec![(0..180).map(level).collect()],
        limit: vec![
            (0..180)
                .map(|k| if night(k) { 70.0 } else { 75.0 })
                .collect(),
        ],
        over: vec![(0..180).map(|k| night(k) && level(k) > 70.0).collect()],
    };
    let span = LeqHistory::from_band_span(&log, 0);
    let live = LeqHistory::default();
    let text = band_leq_text(&cfg, &frame, PlotChrome::Full);
    let (from, to) = ((end_s - 10_800) as f64, end_s as f64);
    let strip = shown_band(&text, None, None).map(|shown| BandStripView {
        shown,
        history: &live,
        live_s: band_history_span(&cfg),
        look: LeqStripView {
            span: StripSpan {
                span: Some((from, to)),
                utc_offset_s: 0,
            },
            points: Some(&span),
            cursor: Some(from + 170.0 * 60.0),
            live_key: Some("Home".into()),
            ..Default::default()
        },
    });
    let view = BandLeqView {
        meter: "FOH SPL".into(),
        cal: "M30 · cal 3 h ago".into(),
        text,
        not_corrected: None,
        stale: None,
        stage: false,
        chrome: PlotChrome::Full,
        strip,
    };
    let theme = Theme::dark();
    let s = band_leq_scene(
        &view,
        &Status::default(),
        &theme,
        Viewport::new(760.0, 560.0),
    );
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    let text = ImageTolerance {
        channel: 32,
        max_bad_fraction: 0.005,
    };
    golden("band_strip_steps_to_the_night_limit", &img, text);
}
