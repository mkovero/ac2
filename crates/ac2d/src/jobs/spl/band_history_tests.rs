//! `spl.band_history_get`'s points against the `band_leq` frames of the meter whose log they
//! are replayed from.

use std::sync::{Arc, Mutex};

use ac2_core::band_leq::{BANDS, BandSecond};
use ac2_proto::frame::BandLeqFrame;
use ac2_proto::model::{
    BandCorrection, BandLeqConfig, BandWindow, BandWindowId, CalStatus, HistorySpan, LeqJudgement,
    LevelScale, LogGap, RtcState, SplBandHistory, SplHistory, SystemClock, Weighting,
};
use ac2_proto::units::{Db, DbSpl, Hz, MeasId, Seconds};
use ac2_traces::band_log::BandLogRow;

use super::bands::{BandMeter, Stamp};
use crate::band_history::{chosen, history};
use crate::config::LocalClock;
use crate::hostclock::{HostClock, SharedHostClock};
use crate::leq_log::{self, LeqLog, SharedLog};

const NS: u64 = 1_000_000_000;
const SENS: f64 = 120.0;
/// The first index logged: past the longest window.
const FIRST: u64 = 10_000;
/// 2026-09-21 21:50:00 UTC, ten minutes before the night.
const WALL: u64 = 1_790_027_400;

fn window(
    band: f64,
    seconds: f64,
    w: Weighting,
    night: Option<f64>,
    day: Option<f64>,
) -> BandWindow {
    BandWindow {
        duration: Seconds(seconds),
        limit: night.map(DbSpl),
        day_offset: day.map(Db),
        ..BandWindow::minutes(Hz(band), 1, w)
    }
}

fn cfg() -> BandLeqConfig {
    BandLeqConfig {
        windows: vec![
            window(63.0, 60.0, Weighting::Z, Some(76.0), Some(6.0)),
            window(63.0, 300.0, Weighting::A, Some(52.0), None),
            window(1000.0, 10.0, Weighting::A, None, None),
            window(125.0, 900.0, Weighting::C, Some(74.0), Some(5.0)),
        ],
        predicted: None,
        correction: BandCorrection::default(),
        transfer: None,
    }
}

fn ids(c: &BandLeqConfig) -> Vec<BandWindowId> {
    c.windows.iter().map(BandWindow::id).collect()
}

fn clock() -> SharedHostClock {
    Arc::new(HostClock::stated(
        SystemClock::Synced { maxerror_us: 100 },
        RtcState::NotRead,
        LocalClock::FixedOffset { east_s: 0 },
    ))
}

fn second(k: u64, measured: f64) -> BandSecond {
    let loud = if (200..320).contains(&k) || k > 1500 {
        12.0
    } else {
        0.0
    };
    let levels: [f64; BANDS] =
        std::array::from_fn(|b| -52.0 + ((k * 7 + b as u64 * 3) % 11) as f64 + loud);
    BandSecond::from_levels(&levels, measured)
}

/// The meter run over about 40 minutes into the night: lost seconds, a stop of 90 s, one
/// longer than every window, a minute with an untrusted clock; its log and its frame at
/// each logged second.
fn run(sensitivity: Option<f64>) -> (SharedLog, Vec<(u64, BandLeqFrame)>) {
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    let host = clock();
    let meter = |host: &SharedHostClock| {
        BandMeter::new(cfg(), 48_000.0, 60, &log, host.clone()).expect("meter")
    };
    let mut m = meter(&host);
    let mut live = Vec::new();
    let (mut at, mut run) = (FIRST, 0);
    let wall = |i: u64| (WALL + i - FIRST) * NS;
    for k in 0..2000u64 {
        let stop = match k {
            500 => 90,
            1400 => 1000,
            _ => 0,
        };
        if stop > 0 {
            at += stop;
            run += 1;
            m = meter(&host);
            m.rebuild(&log, at, wall(at));
        }
        if k == 1700 || k == 1760 {
            host.set_system(if k == 1700 {
                SystemClock::Unsynced { maxerror_us: 0 }
            } else {
                SystemClock::Synced { maxerror_us: 100 }
            });
        }
        // Every 97th second is lost: counted, not logged, no frame.
        let measured = match k {
            _ if k % 97 == 50 => 0.0,
            _ if k % 41 == 0 => 0.5,
            _ => 1.0,
        };
        let stamp = Stamp {
            second: at,
            run,
            logged: true,
            curve: 0,
        };
        let span = (wall(at), wall(at + 1));
        m.second(
            &second(k, measured),
            span,
            stamp,
            &log,
            sensitivity,
            &mut Vec::new(),
        );
        if measured > 0.0 {
            live.push((
                at,
                m.frame(MeasId(4), sensitivity, CalStatus::Uncalibrated, false),
            ));
        }
        at += 1;
    }
    (log, live)
}

fn ask(rows: &[BandLogRow], from_log_start: bool, span: HistorySpan) -> SplBandHistory {
    let c = cfg();
    let w = chosen(&c, &ids(&c)).expect("windows of the meter");
    history(MeasId(4), &ids(&c), &w, rows, from_log_start, span)
}

const NEWEST: HistorySpan = HistorySpan::Newest {
    seconds: SplHistory::MAX_POINTS,
};

/// Point `k` of `h` against the frame of its second.
fn assert_said(h: &SplBandHistory, k: usize, f: &BandLeqFrame) {
    for w in 0..h.windows.len() {
        let (got, said) = (h.leq[w][k], f.leq[w]);
        // The log keeps the band levels as f32.
        assert!(
            (got - said).abs() < 1e-3,
            "window {w} at {}: {got}, the frame {said}",
            h.second[k]
        );
        let j = f.flags[w].judgement();
        let judged = matches!(
            j,
            LeqJudgement::Ok | LeqJudgement::Near | LeqJudgement::Over
        );
        let limit = h.limit[w][k];
        assert_eq!(
            !limit.is_nan(),
            judged,
            "window {w} at {}: {j:?}",
            h.second[k]
        );
        assert!(!judged || limit == f.limit[w], "window {w}: {limit}");
        assert_eq!(h.over[w][k], j == LeqJudgement::Over, "{}", h.second[k]);
    }
}

#[test]
fn every_second_reads_what_its_frame_said() {
    let (log, live) = run(Some(SENS));
    let (rows, first) = leq_log::lock(&log).band_tail(usize::MAX);
    let h = ask(&rows, first, NEWEST);
    assert_eq!(h.scale, LevelScale::DbSpl);
    let seconds: Vec<u64> = live.iter().map(|l| l.0).collect();
    assert_eq!(h.second, seconds);
    for (k, (_, f)) in live.iter().enumerate() {
        assert_said(&h, k, f);
    }
    // It holds what it is a test of: over and not, day, night and unjudged seconds.
    assert!(h.over[0].contains(&true) && h.over[0].contains(&false));
    for l in [76.0, 82.0] {
        assert!(h.limit[0].contains(&l), "{l}");
    }
    assert!(h.limit[0].iter().any(|l| l.is_nan()));
    assert!(h.limit[2].iter().all(|l| l.is_nan()));
}

/// Part of a log: the seconds asked for alone, computed over the rows before them; a point
/// a bucket with the highest level, its limit, and over in any second of it.
#[test]
fn a_range_reads_the_same_seconds_and_buckets_take_the_worst() {
    let (log, live) = run(Some(SENS));
    let (from, to) = (FIRST + 950, FIRST + 1300);
    let (rows, first) = leq_log::lock(&log).band_rows_at(from - 900, to);
    assert!(!first);
    let range = |step_s| HistorySpan::Range { from, to, step_s };
    let h = ask(&rows, first, range(1));
    assert_eq!(h.second.first(), Some(&from));
    assert_eq!(h.second.last(), Some(&to));
    for (k, s) in h.second.iter().enumerate() {
        let f = &live.iter().find(|l| l.0 == *s).expect("a frame").1;
        assert_said(&h, k, f);
    }
    let b = ask(&rows, first, range(30));
    assert!(b.second.len() == 12 && b.step_s == 30, "{:?}", b.second);
    for (k, end) in b.second.iter().enumerate() {
        let of: Vec<usize> = (0..h.second.len())
            .filter(|i| h.second[*i] / 30 == end / 30)
            .collect();
        assert_eq!(h.second[*of.last().expect("points")], *end);
        for w in 0..h.windows.len() {
            let top = of
                .iter()
                .copied()
                .reduce(|a, b| if h.leq[w][b] > h.leq[w][a] { b } else { a })
                .expect("points");
            assert_eq!(b.leq[w][k], h.leq[w][top]);
            assert_eq!(b.limit[w][k].to_bits(), h.limit[w][top].to_bits());
            assert_eq!(b.over[w][k], of.iter().any(|i| h.over[w][*i]));
        }
    }
}

/// Begun part way through the log, the points begin once the longest window asked for holds
/// only seconds given; the newest seconds alone are cut to their number.
#[test]
fn seconds_that_cannot_be_told_are_left_out() {
    let (log, _) = run(Some(SENS));
    let (rows, first) = leq_log::lock(&log).band_rows_at(FIRST + 100, FIRST + 1300);
    let h = ask(&rows, first, NEWEST);
    assert_eq!(h.second[0], FIRST + 100 + 899);
    let few = ask(&rows, first, HistorySpan::Newest { seconds: 10 });
    assert_eq!(few.second[..], h.second[h.second.len() - 10..]);
}

/// An uncalibrated meter's levels are dBFS and not judged; a change of unit starts the
/// points over, as an unknown gap starts the windows over.
#[test]
fn units_and_unknown_gaps_start_over() {
    let (log, live) = run(None);
    let (mut rows, first) = leq_log::lock(&log).band_tail(usize::MAX);
    let h = ask(&rows, first, NEWEST);
    assert_eq!(h.scale, LevelScale::Dbfs);
    for (k, (_, f)) in live.iter().enumerate() {
        assert_said(&h, k, f);
    }
    for r in &mut rows[300..] {
        r.sensitivity = Some(Db(SENS));
    }
    let h = ask(&rows, first, NEWEST);
    assert_eq!(
        (h.scale, h.second[0]),
        (LevelScale::DbSpl, rows[300].second)
    );

    let (log, _) = run(Some(SENS));
    let (mut rows, first) = leq_log::lock(&log).band_tail(usize::MAX);
    let k = rows.partition_point(|r| r.run == 0);
    rows[k].gap = Some(LogGap::Unknown);
    let whole = ask(&rows, first, NEWEST);
    let after = ask(&rows[k..], true, NEWEST);
    for w in 0..whole.windows.len() {
        assert_eq!(whole.leq[w][k..], after.leq[w][..]);
        assert_eq!(whole.over[w][k..], after.over[w][..]);
    }
}

#[test]
fn windows_the_meter_does_not_have_are_refused() {
    let mut c = cfg();
    let all = ids(&c);
    let err = |w: &[BandWindowId]| chosen(&cfg(), w).expect_err("refused");
    assert!(err(&[]).contains("1 to 16"), "{}", err(&[]));
    assert!(err(&[all[0], all[0]]).contains("twice"));
    let other = BandWindowId {
        weighting: Weighting::C,
        ..all[0]
    };
    assert!(err(&[other]).contains("no band window 63 Hz over 60 s"));
    // The most a meter has is more than one request may ask for.
    c.windows = ac2_proto::model::BAND_NOMINAL_HZ[..17]
        .iter()
        .map(|b| BandWindow::minutes(Hz(*b), 1, Weighting::Z))
        .collect();
    assert!(chosen(&c, &ids(&c)).is_err());
    assert_eq!(chosen(&c, &ids(&c)[..16]).map(|w| w.len()), Ok(16));
}
