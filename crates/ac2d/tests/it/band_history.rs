//! `spl.band_history_get` through a running daemon: the refusals and bounds on a loaded
//! session's band log, and the points against the `band_leq` frames of a live meter.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_client::{Client, OnDrop};
use ac2_proto::frame::FrameData;
use ac2_proto::model::{
    BandLeqConfig, BandPeriod, BandWindow, BandWindowId, HistorySpan, LeqJudgement, LevelScale,
    LogClock, LogGap, SessionRef, SplBandHistory, SplHistory, Weighting,
};
use ac2_proto::units::{Db, DbSpl, Hz, MeasId, Seconds, WallNs};
use ac2_proto::{Command, ErrorCode, SplBandHistoryGetArgs, Stream, Subscription};
use ac2_traces::band_log::BandLogRow;
use ac2_traces::session::{SavedMeasurement, SavedSplLog, Session};
use ac2d::Daemon;

use crate::band_leq::{calibrate, clock_at, meter, start, tone};
use crate::common::*;

const M: MeasId = MeasId(1);
const NS: u64 = 1_000_000_000;

fn window(band: f64, seconds: f64, limit: Option<f64>, day_offset: Option<f64>) -> BandWindow {
    BandWindow {
        duration: Seconds(seconds),
        limit: limit.map(DbSpl),
        day_offset: day_offset.map(Db),
        ..BandWindow::minutes(Hz(band), 1, Weighting::Z)
    }
}

fn banded(windows: Vec<BandWindow>) -> BandLeqConfig {
    BandLeqConfig {
        windows,
        predicted: None,
        correction: Default::default(),
        transfer: None,
    }
}

async fn ask(
    c: &Client,
    windows: Vec<BandWindowId>,
    span: HistorySpan,
) -> Result<SplBandHistory, ac2_client::ClientError> {
    let args = SplBandHistoryGetArgs {
        meas: M,
        windows,
        span,
    };
    let r = c.call(Command::SplBandHistoryGet(args)).await?;
    Ok(r.spl_band_history())
}

/// A session whose band log holds `n` seconds at 80 dB SPL in every band, from 20:00 on.
fn session(n: u64, bands: BandLeqConfig) -> Session {
    let t0 = 1_790_020_800 * NS;
    Session {
        saved_at: WallNs(t0),
        measurements: vec![SavedMeasurement {
            id: M,
            config: meter(Some(bands)),
            running: false,
            delay: None,
            colour: None,
            layout: None,
            offset: Db(0.0),
            polarity: ac2_proto::model::Polarity::Normal,
            coherence_mask: None,
            phase_reference: None,
            visible: true,
            eq: Vec::new(),
            next_run: 1,
        }],
        spl_logs: vec![SavedSplLog {
            info: ac2_proto::spl_log::SplLogInfo {
                meas: M,
                name: "FOH SPL".into(),
                input: 1,
                mic: None,
                zone: "UTC".into(),
                started: WallNs(t0),
            },
            rows: Vec::new(),
            bands: (0..n)
                .map(|k| BandLogRow {
                    second: k,
                    run: 0,
                    start: WallNs(t0 + k * NS),
                    clock: LogClock::CORRECTED,
                    gap: (k == 0).then_some(LogGap::Known),
                    measured: Seconds(1.0),
                    utc_offset_s: 0,
                    levels: [-40.0; 28],
                    correction: Db(0.0),
                    period: Some(if k < 7200 {
                        BandPeriod::Day
                    } else {
                        BandPeriod::Night
                    }),
                    sensitivity: Some(Db(120.0)),
                })
                .collect(),
            mark: None,
        }],
        traces: Vec::new(),
        walks: Vec::new(),
        plans: Vec::new(),
        remote_inputs: Vec::new(),
    }
}

/// A band log of five hours read back with a session: a window's points over any part of
/// it, its limit stepping at 22:00; what is not a window of the meter, too many of them or
/// too many points is refused, never cut short.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loaded_band_log_gives_its_windows_and_refuses_what_it_cannot() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let h = Daemon::start(steady_config(realtime_rig(), local_ipc())).unwrap();
    let c = mirror(&h, "ac2d-band-history-test").await;
    let n = 5 * 3600;
    let mut windows = vec![
        window(63.0, 60.0, Some(78.0), Some(5.0)),
        window(125.0, 3600.0, None, None),
    ];
    windows.extend((0..15).map(|k| window(31.5, 10.0 + f64::from(k), None, None)));
    let ids: Vec<BandWindowId> = windows.iter().map(BandWindow::id).collect();
    let path = dir.path().join("long");
    ac2_traces::session::save(&path, &session(n, banded(windows))).unwrap();
    c.call(Command::FileLoad {
        session: SessionRef::Path {
            path: path.to_string_lossy().into_owned(),
        },
        discard: true,
    })
    .await
    .unwrap();

    let two = ids[..2].to_vec();
    let max = HistorySpan::Newest {
        seconds: SplHistory::MAX_POINTS,
    };
    let r = ask(&c, two.clone(), max).await.unwrap();
    assert_eq!(
        (r.windows.clone(), r.scale),
        (two.clone(), LevelScale::DbSpl)
    );
    assert_eq!(r.second.len(), SplHistory::MAX_POINTS as usize);
    assert_eq!((r.first_second, r.last_second), (Some(0), Some(n - 1)));
    assert_eq!(r.log_until.unwrap().0 - r.log_start.unwrap().0, n * NS);
    assert!(r.leq.iter().flatten().all(|l| (l - 80.0).abs() < 1e-3));
    // 83 dB by day, 78 dB from the first night second on.
    let night = r.second.partition_point(|s| *s < 7200);
    assert!(r.limit[0][..night].iter().all(|l| *l == 83.0));
    assert!(r.limit[0][night..].iter().all(|l| *l == 78.0));
    assert!(r.over[0][..night].iter().all(|o| !o) && r.over[0][night..].iter().all(|o| *o));
    assert!(r.limit[1].iter().all(|l| l.is_nan()) && r.over[1].iter().all(|o| !o));

    // The whole log at a minute a point.
    let whole = |step_s| HistorySpan::Range {
        from: 0,
        to: n - 1,
        step_s,
    };
    let r = ask(&c, two.clone(), whole(60)).await.unwrap();
    assert_eq!((r.second.len(), r.step_s), (300, 60));
    assert_eq!((r.limit[0][119], r.limit[0][120]), (83.0, 78.0));

    let mut unknown = ids[0];
    unknown.duration = Seconds(61.0);
    let over = HistorySpan::Newest {
        seconds: SplHistory::MAX_POINTS + 1,
    };
    let backwards = HistorySpan::Range {
        from: 10,
        to: 9,
        step_s: 1,
    };
    for (what, windows, span) in [
        ("none", Vec::new(), max),
        ("17 windows", ids.clone(), max),
        ("one twice", vec![ids[0], ids[0]], max),
        ("not the meter's", vec![unknown], max),
        ("too many seconds", two.clone(), over),
        ("too many points", two.clone(), whole(1)),
        ("no step", two.clone(), whole(0)),
        ("backwards", two.clone(), backwards),
    ] {
        let e = ask(&c, windows, span).await.expect_err(what);
        assert_eq!(e.code(), Some(ErrorCode::Invalid), "{what}: {e}");
    }
    assert!(ask(&c, ids[..16].to_vec(), max).await.is_ok());
    tokio::task::spawn_blocking(move || h.shutdown())
        .await
        .unwrap();
}

/// A live meter's frames, second by second, and the same seconds asked for after.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_the_history_reads_what_the_frames_said() {
    let (h, c, _dir) = start(clock_at(12 * 3600)).await;
    let windows = vec![
        window(63.0, 3.0, Some(60.0), Some(5.0)),
        window(63.0, 20.0, None, None),
    ];
    let ids: Vec<BandWindowId> = windows.iter().map(BandWindow::id).collect();
    c.call(Command::MeasCreate {
        config: meter(Some(banded(windows))),
    })
    .await
    .unwrap();
    c.call(Command::MeasStart { meas: M }).await.unwrap();
    c.subscribe(Subscription::Meas(M)).unwrap();
    let lease = c.acquire_lease(OnDrop::Release).await.unwrap();
    calibrate(&c, &lease).await;
    let mut frames = Vec::new();
    let mut last = 0;
    // The tone up and down again, so every second reads differently.
    for level in [-50.0, -30.0, -60.0] {
        play(&lease, tone(63.0, level)).await.unwrap();
        for _ in 0..5 {
            let poll = Poll::new(Duration::from_secs(20), 20);
            let f = frame_until(&c, (M, Stream::BandLeq), poll, "a new second", |f| {
                let at = f.frame.stamp.capture_wall_ns.0;
                match &f.frame.data {
                    FrameData::BandLeq(b) if at > last && b.meta.scale == LevelScale::DbSpl => {
                        Some((at, (**b).clone()))
                    }
                    _ => None,
                }
            })
            .await;
            last = f.0;
            frames.push(f);
        }
    }
    let r = ask(&c, ids, HistorySpan::Newest { seconds: 60 })
        .await
        .unwrap();
    // The calibration starts a new log, and the frame sent on it is of no second of it yet.
    let start = r.log_start.unwrap().0;
    let logged: Vec<_> = frames.iter().filter(|f| f.0 > start + NS / 2).collect();
    assert!(logged.len() + 1 >= frames.len());
    for (at, f) in logged {
        let k = (0..r.at.len())
            .min_by_key(|k| r.at[*k].0.abs_diff(*at))
            .unwrap();
        assert!(r.at[k].0.abs_diff(*at) < NS / 2, "no point at {at}");
        for w in 0..2 {
            assert!(
                (r.leq[w][k] - f.leq[w]).abs() < 1e-3,
                "window {w} at {at}: {} and {}",
                r.leq[w][k],
                f.leq[w]
            );
        }
        assert_eq!(r.limit[0][k], f.limit[0]);
        assert_eq!(r.over[0][k], f.flags[0].judgement() == LeqJudgement::Over);
    }
    assert!(r.over[0].contains(&true) && r.over[0].contains(&false));
    drop(lease);
    tokio::task::spawn_blocking(move || h.shutdown())
        .await
        .unwrap();
}
