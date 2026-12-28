//! Where runs start: after a clean stop, a power cut with and without a mark, a clock
//! stepped back, an unsynchronised clock, a suspend within the process; rows held for
//! their run's anchor; re-stamping once the clock is synchronised.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ac2_proto::model::{BAND_COUNT, LogClock, LogGap, SplLogRow};
use ac2_proto::spl_log::SplLogInfo;
use ac2_proto::units::{Db, MeasId, Seconds, WallNs};
use ac2_traces::band_log::BandLogRow;
use ac2_traces::log_mark::{Anchor, LogMark};
use ac2_traces::session::SavedSplLog;

use super::super::tests::row;
use super::super::{LeqLog, NS};
use super::{Basis, MAX_HELD, RESERVE_S, RETRY_S, RunClock, RunStart, Since, Unknown, Waker};

const BOOT: &str = "boot-a";
/// 2026-11-25T12:00:00Z.
const T0: u64 = 1_795_867_200;

/// Run 0's rows at indices `0..n`, a second apart from `T0`.
fn rows(n: u64, clock: LogClock) -> Vec<SplLogRow> {
    (0..n)
        .map(|k| SplLogRow {
            second: k,
            clock,
            gap: (k == 0).then_some(LogGap::Known),
            ..row((T0 + k) * NS, -30.0)
        })
        .collect()
}

fn mark(second: u64, boot_ms: u64) -> LogMark {
    LogMark::new(
        0,
        Anchor {
            boot_id: BOOT.into(),
            run: 0,
            second,
            boot_ms,
        },
    )
}

fn restored(rows: Vec<SplLogRow>, mark: Option<LogMark>) -> LeqLog {
    LeqLog::restored(SavedSplLog {
        info: SplLogInfo {
            meas: MeasId(1),
            name: "FOH".into(),
            input: 0,
            mic: None,
            curve: ac2_proto::model::LogCurve::None,
            zone: "Europe/Helsinki".into(),
            started: WallNs(T0 * NS),
        },
        rows,
        bands: Vec::new(),
        mark,
    })
}

fn now(boot_id: &str, boot_ms: u64, wall_s: u64, clock: LogClock) -> RunClock<'_> {
    RunClock {
        boot_ms,
        boot_id,
        wall_ns: wall_s * NS,
        clock,
    }
}

/// Last row at index 99, ending at boot-clock 1 000 000 ms: a restart 30 s later on the
/// same boot leaves 30 seconds out.
#[test]
fn the_same_boot_counts_the_seconds_off_the_boot_clock() {
    let mut log = restored(rows(100, LogClock::CORRECTED), Some(mark(99, 1_000_000)));
    let s = log.begin_run(&now(BOOT, 1_030_000, 0, LogClock::NOT_CORRECTED));
    assert_eq!(
        s,
        RunStart {
            run: 1,
            first: 130,
            gap: LogGap::Known,
            since: Since::Row {
                clock: Some(LogClock::CORRECTED),
                gap: Ok((30, Basis::Boot, 0)),
            },
        }
    );
    assert_eq!(
        log.started(),
        WallNs(T0 * NS),
        "the log goes on for clients"
    );
}

/// A power cut: the mark reserved up to 699 and the boot clock restarted, so the gap
/// comes from the trusted wall clocks, and never lands below the reservation.
#[test]
fn a_new_boot_counts_trusted_wall_clocks_and_keeps_above_the_reservation() {
    let m = mark(99 + RESERVE_S, 1_600_000);
    let mut log = restored(rows(100, LogClock::CORRECTED), Some(m.clone()));
    let s = log.begin_run(&now("boot-b", 5_000, T0 + 99 + 3_600, LogClock::NOT_STATED));
    assert_eq!((s.first, s.gap), (99 + 3_600, LogGap::Known));
    let mut log = restored(rows(100, LogClock::CORRECTED), Some(m));
    let s = log.begin_run(&now("boot-b", 5_000, T0 + 99 + 20, LogClock::CORRECTED));
    assert_eq!((s.first, s.gap), (100 + RESERVE_S, LogGap::Known));
}

/// The wall clock came back before the last row (an RTC that lost its time), or is not
/// trusted: the gap is unknown, the index still rises above the reservation, and no
/// window reaches below the new run.
#[test]
fn a_clock_stepped_back_or_unsynced_leaves_the_gap_unknown() {
    for clock in [LogClock::CORRECTED, LogClock::NOT_CORRECTED] {
        let wall = if clock == LogClock::CORRECTED {
            T0 - 86_400
        } else {
            T0 + 500
        };
        let mut log = restored(rows(100, LogClock::CORRECTED), Some(mark(699, 1_600_000)));
        let s = log.begin_run(&now("boot-b", 5_000, wall, clock));
        assert_eq!((s.first, s.gap), (700, LogGap::Unknown), "{clock:?}");
        assert_eq!(log.runs.floor, 700);
        log.push_row(SplLogRow {
            second: s.first,
            run: s.run,
            ..row(wall * NS, -30.0)
        });
        assert_eq!(log.rows().last().expect("a row").gap, Some(LogGap::Unknown));
    }
}

/// No mark, or one below the last row (written before rows it does not cover): rows were
/// maybe served and never written, so the log takes a new start and the gap is unknown.
#[test]
fn a_missing_or_stale_mark_starts_the_log_anew() {
    for m in [None, Some(mark(50, 1_000_000))] {
        let mut log = restored(rows(100, LogClock::CORRECTED), m.clone());
        assert_ne!(log.started(), WallNs(T0 * NS), "{m:?}");
        let s = log.begin_run(&now(BOOT, 1_030_000, T0 + 130, LogClock::CORRECTED));
        assert_eq!((s.first, s.gap), (100, LogGap::Unknown), "{m:?}");
    }
}

/// A suspend the backend did not report ends the run; the next starts after the boot
/// clock's seconds since the last index issued.
#[test]
fn within_a_process_the_next_run_follows_the_boot_clock() {
    let mut log = LeqLog::default();
    let a = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    assert_eq!((a.run, a.first, a.gap), (0, 0, LogGap::Known));
    log.issue(0, 41, 52_000);
    let b = log.begin_run(&now(BOOT, 351_500, T0 + 341, LogClock::CORRECTED));
    assert_eq!((b.run, b.first, b.gap), (1, 341, LogGap::Known));
}

/// With a write thread attached, a run's rows wait until its anchor is written (or could
/// not be): no second is served that a power cut could hand out again.
#[test]
fn rows_wait_for_their_runs_anchor() {
    let woken = Arc::new(AtomicUsize::new(0));
    let w = woken.clone();
    let mut log = LeqLog::default();
    log.attach(Waker(Arc::new(move || {
        w.fetch_add(1, Ordering::Relaxed);
    })));
    let s = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    assert_eq!(woken.load(Ordering::Relaxed), 1);
    log.push_row(SplLogRow {
        second: 0,
        run: s.run,
        ..row(T0 * NS, -30.0)
    });
    assert!(log.rows().is_empty(), "held for the anchor");
    let m = log.take_want().expect("anchor asked for");
    assert_eq!(m.anchor.second, RESERVE_S);
    log.mark_written(MeasId(1), &m, Err("disk full".into()));
    assert_eq!(log.rows().len(), 1, "served once the write was tried");
    assert_eq!(log.rows()[0].gap, Some(LogGap::Known));
    // The exact mark after a clean stop is the last index issued.
    log.issue(s.run, 0, 11_000);
    assert_eq!(log.exact_mark().expect("a mark").anchor.second, 0);
}

/// A mark whose write failed reserves nothing: the write is asked for again [`RETRY_S`]
/// seconds on (not every second, nor only near a reservation never stored), and once one
/// is written its reservation stands.
#[test]
fn a_failed_mark_write_is_retried_not_taken_as_written() {
    let mut log = LeqLog::default();
    log.attach(Waker(Arc::new(|| {})));
    let s = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    let m = log.take_want().expect("anchor asked for");
    log.mark_written(MeasId(1), &m, Err("disk full".into()));
    for k in 0..RETRY_S {
        log.issue(s.run, k, 11_000 + k * 1000);
        assert!(log.take_want().is_none(), "asked again at second {k}");
    }
    log.issue(s.run, RETRY_S, 11_000 + RETRY_S * 1000);
    let m = log.take_want().expect("retried");
    assert_eq!(m.anchor.second, RETRY_S + RESERVE_S);
    log.mark_written(MeasId(1), &m, Ok(()));
    log.issue(s.run, RETRY_S + 1, 12_000 + RETRY_S * 1000);
    assert!(log.take_want().is_none(), "the written reservation stands");
}

/// A write thread that never reports holds at most [`MAX_HELD`] rows: the oldest go, so
/// nothing is served unanchored, and the newest are served once the anchor is written.
#[test]
fn rows_held_for_an_anchor_never_written_are_bounded() {
    let mut log = LeqLog::default();
    log.attach(Waker(Arc::new(|| {})));
    let s = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    let n = MAX_HELD as u64 + 5;
    for k in 0..n {
        log.push_row(SplLogRow {
            second: k,
            run: s.run,
            ..row((T0 + k) * NS, -30.0)
        });
    }
    assert!(log.rows().is_empty(), "nothing served unanchored");
    assert_eq!(log.runs.held.len(), MAX_HELD);
    let m = log.take_want().expect("anchor asked for");
    log.mark_written(MeasId(1), &m, Ok(()));
    // The rows reach past that anchor's reservation: they wait for one covering them.
    assert!(log.rows().is_empty(), "nothing served past the reservation");
    let c = log.take_want().expect("a covering mark asked for");
    assert!(c.anchor.second > n - 1);
    log.mark_written(MeasId(1), &c, Ok(()));
    let rows = log.rows();
    assert_eq!(rows.len(), MAX_HELD);
    assert_eq!((rows[0].second, rows[MAX_HELD - 1].second), (5, n - 1));
    assert_eq!(rows[0].gap, Some(LogGap::Known), "the run's gap kept");
}

/// Rows held while the anchor's write took longer than the reservation's lead are served
/// only under a mark that covers the newest of them; rows below the reservation go at once.
#[test]
fn rows_held_past_the_reservation_wait_for_a_covering_mark() {
    let held_for = |seconds: u64| {
        let mut log = LeqLog::default();
        log.attach(Waker(Arc::new(|| {})));
        let s = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
        let m = log.take_want().expect("anchor asked for");
        for k in 0..seconds {
            log.issue(s.run, k, 11_000 + k * 1000);
            log.push_row(SplLogRow {
                second: k,
                run: s.run,
                ..row((T0 + k) * NS, -30.0)
            });
        }
        log.mark_written(MeasId(1), &m, Ok(()));
        (log, m)
    };
    let (log, _) = held_for(550);
    assert_eq!(log.rows().len(), 550, "below the reservation: served");

    let (mut log, m) = held_for(RESERVE_S + 3);
    assert!(
        log.rows().is_empty(),
        "rows past the reservation are not served"
    );
    let c = log.take_want().expect("a covering mark asked for");
    assert!(c.anchor.second >= m.anchor.second + 2 + RESERVE_S);
    log.mark_written(MeasId(1), &c, Ok(()));
    assert_eq!(log.rows().len(), MAX_HELD);
    assert_eq!(log.rows().last().map(|r| r.second), Some(RESERVE_S + 2));
}

fn band_row(second: u64, run: u32) -> BandLogRow {
    BandLogRow {
        second,
        run,
        start: WallNs((T0 + second) * NS),
        clock: LogClock::CORRECTED,
        gap: None,
        measured: Seconds(1.0),
        utc_offset_s: 0,
        levels: [-70.0; BAND_COUNT],
        correction: Db(0.0),
        period: None,
        sensitivity: None,
    }
}

/// A dropped held row whose gap was unknown passes it on to the next held row, of its run
/// or of the next: the log still shows that nothing is known about the distance there.
#[test]
fn an_unknown_gap_survives_its_runs_rows_being_dropped() {
    let mut log = LeqLog::default();
    log.attach(Waker(Arc::new(|| {})));
    let a = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    log.runs.open = Some((a.run, LogGap::Unknown));
    log.push_row(SplLogRow {
        second: 0,
        run: a.run,
        ..row(T0 * NS, -30.0)
    });
    log.push_band_row(BandLogRow {
        second: 0,
        run: a.run,
        ..band_row(0, a.run)
    });
    // A suspend: a new run, its gap known, its rows held behind the first.
    let b = log.begin_run(&now(BOOT, 20_000, T0 + 10, LogClock::CORRECTED));
    for k in 0..MAX_HELD as u64 {
        log.push_row(SplLogRow {
            second: 10 + k,
            run: b.run,
            ..row((T0 + 10 + k) * NS, -30.0)
        });
        log.push_band_row(BandLogRow {
            second: 10 + k,
            run: b.run,
            ..band_row(10 + k, b.run)
        });
    }
    assert_eq!(log.runs.held[0].run, b.run, "run a's row dropped");
    assert_eq!(log.runs.held[0].gap, Some(LogGap::Unknown));
    assert_eq!(log.runs.held_bands[0].gap, Some(LogGap::Unknown));
}

/// Rows logged before the clock synchronised are re-stamped from their distance to the
/// second it did, and marked derived; synchronised rows and other runs stay as logged.
#[test]
fn a_synchronised_clock_restamps_the_runs_unsynced_rows() {
    let mut r = rows(5, LogClock::NOT_CORRECTED);
    r[4].clock = LogClock::CORRECTED;
    let mut log = LeqLog::from_rows(r, Vec::new());
    let synced = WallNs((T0 + 10_000) * NS);
    log.restamp(0, 4, synced);
    let back = log.rows();
    for (k, r) in back.iter().enumerate().take(4) {
        assert_eq!(r.clock, LogClock::COUNTED_BACK);
        assert_eq!(r.start.0, synced.0 - (4 - k as u64) * NS);
    }
    assert_eq!(back[4].start.0, (T0 + 4) * NS);
    log.restamp(1, 4, WallNs(0));
    assert_eq!(log.rows(), back);
}

/// Rows stamped under an RTC's trust are re-stamped with the unsynced ones when the clock
/// synchronises later in the run: the RTC's drift, which the synchronisation steps out, must
/// not make the run's wall times jump. Rows already on a synchronised clock keep theirs.
#[test]
fn rtc_rows_are_restamped_when_the_clock_synchronises() {
    let mut r = rows(6, LogClock::NOT_CORRECTED_AGREES);
    r[2].clock = LogClock::NOT_CORRECTED;
    r[4].clock = LogClock::CORRECTED;
    r[5].clock = LogClock::CORRECTED_AGREES;
    let mut log = LeqLog::from_rows(r.clone(), Vec::new());
    // The RTC ran 3 min fast: the synchronised time at second 4 is behind the RTC's.
    let synced = WallNs((T0 + 4 - 180) * NS);
    log.restamp(0, 4, synced);
    let back = log.rows();
    for (k, row) in back.iter().enumerate().take(4) {
        assert_eq!(row.clock, LogClock::COUNTED_BACK, "{k}");
        assert_eq!(row.start.0, synced.0 - (4 - k as u64) * NS, "{k}");
    }
    assert_eq!(&back[4..], &r[4..], "the synchronised rows as logged");
    assert!(back.windows(2).all(|w| w[0].start < w[1].start), "{back:?}");
}

/// Across a reboot a gap is measured only between wall times on one time base: the
/// synchronised clock at both ends; or an RTC that vouched for the clock before the cut
/// (`rtc`, `synced_rtc`) and the RTC alone after it (the kernel set the new boot's clock
/// from that RTC). After the cut the RTC counts only alone: a new boot synchronised before
/// the daemon started may have had its RTC rewritten from the stepped clock, so its RTC is
/// not the one that kept the time across the cut. A synchronised clock never seen to agree
/// with the RTC, against the RTC, is two clocks that may be any distance apart: unknown. So
/// is anything unsynced.
#[test]
fn a_gap_across_a_reboot_is_known_only_on_one_time_base() {
    const C: LogClock = LogClock::CORRECTED;
    const CA: LogClock = LogClock::CORRECTED_AGREES;
    const NA: LogClock = LogClock::NOT_CORRECTED_AGREES;
    const D: LogClock = LogClock::COUNTED_BACK;
    let all = LogClock::ALL;
    let known = |last: LogClock, at_start: LogClock| {
        let on_sync = |c| matches!(c, C | CA | D | LogClock::NOT_STATED);
        let on_rtc = |c| matches!(c, NA | CA);
        (on_sync(last) && on_sync(at_start)) || (on_rtc(last) && at_start == NA)
    };
    // The cases the meter meets, said out.
    assert!(known(NA, NA));
    assert!(known(C, C));
    assert!(known(CA, NA));
    assert!(known(CA, CA));
    assert!(!known(NA, CA));
    assert!(!known(C, NA));
    assert!(!known(NA, C));
    assert!(!known(D, NA));
    let mark = || Some(mark(99 + RESERVE_S, 1_600_000));
    let cut = T0 + 99 + 3_600;
    for last in all {
        for at_start in all {
            assert_eq!(last.spans_to(at_start), known(last, at_start));
            let mut log = restored(rows(100, last), mark());
            let s = log.begin_run(&now("boot-b", 5_000, cut, at_start));
            let want = if known(last, at_start) {
                (99 + 3_600, LogGap::Known)
            } else {
                (100 + RESERVE_S, LogGap::Unknown)
            };
            assert_eq!((s.first, s.gap), want, "{last:?} -> {at_start:?}");
            if s.gap == LogGap::Unknown {
                assert_eq!(log.runs.floor, 100 + RESERVE_S);
            }
        }
    }
}

/// On one base, a clock now behind the last row (an RTC that agreed with a clock it set
/// wrong) leaves the gap unknown, never negative or zero.
#[test]
fn a_clock_behind_the_last_row_leaves_the_gap_unknown() {
    let mark = || Some(mark(99 + RESERVE_S, 1_600_000));
    for wall in [T0 + 99, T0 + 50, T0 - 86_400] {
        let mut log = restored(rows(100, LogClock::NOT_CORRECTED_AGREES), mark());
        let s = log.begin_run(&now("boot-b", 5_000, wall, LogClock::NOT_CORRECTED_AGREES));
        assert_eq!(
            (s.first, s.gap),
            (100 + RESERVE_S, LogGap::Unknown),
            "now {wall}"
        );
    }
}

/// Each run's start says how its gap was decided: the row before's clock class, the gap and
/// what counted it, or why it is unknown.
#[test]
fn each_run_start_says_how_its_gap_was_decided() {
    let mut log = LeqLog::default();
    let a = log.begin_run(&now(BOOT, 10_000, T0, LogClock::CORRECTED));
    assert_eq!(a.since, Since::NoRow);
    log.push_row(SplLogRow {
        second: 41,
        clock: LogClock::NOT_CORRECTED_AGREES,
        ..row((T0 + 41) * NS, -30.0)
    });
    log.issue(0, 41, 52_000);
    let b = log.begin_run(&now(BOOT, 351_500, T0 + 341, LogClock::CORRECTED));
    let row = |clock, gap| Since::Row {
        clock: Some(clock),
        gap,
    };
    assert_eq!(
        b.since,
        row(LogClock::NOT_CORRECTED_AGREES, Ok((299, Basis::Process, 0)))
    );

    let cases = [
        // A power cut, trusted wall clocks on both sides.
        (
            Some(mark(99, 1_600_000)),
            now("boot-b", 5_000, T0 + 99 + 3_600, LogClock::NOT_STATED),
            Ok((3_599, Basis::Wall, 0)),
        ),
        // A crash's reservation past the wall clocks' gap: the run starts after it.
        (
            Some(mark(700, 1_600_000)),
            now("boot-b", 5_000, T0 + 99 + 30, LogClock::NOT_STATED),
            Ok((29, Basis::Wall, 572)),
        ),
        (
            None,
            now(BOOT, 1_030_000, T0 + 130, LogClock::CORRECTED),
            Err(Unknown::NoMark),
        ),
        (
            Some(mark(99, 1_000_000)),
            now(BOOT, 500_000, T0 + 130, LogClock::CORRECTED),
            Err(Unknown::BootNotLater),
        ),
        (
            Some(mark(99, 1_000_000)),
            now("boot-b", 5_000, T0 - 86_400, LogClock::CORRECTED),
            Err(Unknown::WallNotLater),
        ),
        (
            Some(mark(99, 1_000_000)),
            now("boot-b", 5_000, T0 + 500, LogClock::NOT_CORRECTED),
            Err(Unknown::NoSpan),
        ),
    ];
    for (m, at, gap) in cases {
        let mut log = restored(rows(100, LogClock::CORRECTED), m);
        assert_eq!(
            log.begin_run(&at).since,
            row(LogClock::CORRECTED, gap),
            "{at:?}"
        );
    }
    let mut log = restored(Vec::new(), Some(mark(99, 1_000_000)));
    assert_eq!(
        log.begin_run(&now(BOOT, 1_030_000, T0, LogClock::CORRECTED))
            .since,
        Since::NoRow
    );
    // The journal's words: the log's own clock names, and the reservation told apart.
    let mut log = restored(
        rows(100, LogClock::CORRECTED_AGREES),
        Some(mark(700, 1_600_000)),
    );
    let text = log
        .begin_run(&now("boot-b", 5_000, T0 + 99 + 30, LogClock::NOT_STATED))
        .since
        .to_string();
    assert_eq!(
        text,
        "last row's clock system time corrected, board clock agrees, gap known: 29 s on the two wall clocks, and the run starts 572 s further on, past seconds the log had reserved"
    );
}
