//! A standalone meter without network, cut every night: its system clock is never
//! synchronised, but the kernel set it from the RTC at boot. When the RTC kept the time
//! (its time reads and agrees with the clock) the Leq windows carry across the cut, aged
//! by its length; when it lost power, disagrees, or the clock was stepped since it last
//! agreed, they start over. The RTC, the boot and the wall clock are the test's, never the
//! host's: a stated boot id per "boot", a `/sys/class/rtc`-shaped tree, and a shifted wall
//! clock.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::MeasId;
use ac2d::{
    AutosaveConfig, BootIdSource, Daemon, Handle, RtcSource, SystemClockSource, WallClockSource,
    WallShift,
};
use common::*;

const T: Duration = Duration::from_secs(10);
const M: MeasId = MeasId(1);
/// The night's cut.
const CUT_MS: i64 = 30 * 60 * 1000;

/// What the RTC holds at the next read.
enum Rtc {
    /// The time on the shifted clock plus `by_s`.
    At { by_s: i64 },
    /// A read the driver refuses (its chip lost power): a directory where the time would be
    /// fails the read as the kernel's refusal does.
    Refused,
}

fn set_rtc(root: &Path, shift_ms: i64, rtc: Rtc) {
    let dir = root.join("rtc0");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("since_epoch");
    match rtc {
        Rtc::At { by_s } => {
            let now_ms = (wall_now_ns() / 1_000_000) as i64 + shift_ms;
            std::fs::write(&p, format!("{}\n", now_ms / 1000 + by_s)).unwrap();
        }
        Rtc::Refused => std::fs::create_dir(&p).unwrap(),
    }
}

/// A boot of the meter: the daemon on `boot`, its clock `shift` off the host's, never
/// synchronised, the RTC under `dir/rtc`.
fn boot(name: &str, dir: &Path, boot: &str, shift: &WallShift) -> (Handle, ac2_audio::FakeBackend) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(&unique(name)));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    cfg.system_clock = SystemClockSource::Stated(SystemClock::Unsynced {
        maxerror_us: 16_000_000,
    });
    cfg.rtc = RtcSource::Tree(dir.join("rtc"));
    cfg.boot_id = BootIdSource::Stated(boot.into());
    cfg.wall_clock = WallClockSource::Shifted(shift.clone());
    (Daemon::start(cfg).unwrap(), backend)
}

fn page(c: &mut Client) -> SplLogPage {
    c.spl_log_page(Command::SplLogGet {
        meas: M,
        log: SplLogWhich::Current,
        from: 0,
        max: 10_000,
    })
}

/// The meter (opened, started) metering until the log holds `total` rows.
fn meter_until(c: &mut Client, d: &mut ac2_audio::FakeDriver, total: u64) -> SplLogPage {
    let deadline = Instant::now() + T;
    loop {
        run(d, 0.5);
        let p = page(c);
        if p.total >= total {
            return p;
        }
        assert!(Instant::now() < deadline, "{} rows of {total}", p.total);
    }
}

fn open_and_start(c: &mut Client) {
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    if !c.meas(M).running {
        c.ok(Command::MeasStart { meas: M });
    }
}

/// The first night: an SPL meter logs a few seconds on boot A, its clock vouched for by
/// the RTC. Returns the last row logged.
fn first_night(dir: &Path, shift: &WallShift) -> SplLogRow {
    set_rtc(&dir.join("rtc"), 0, Rtc::At { by_s: 0 });
    let (h, backend) = boot("rtc-night-1", dir, "boot-a", shift);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let clocks = c.state().clocks;
    assert_eq!(
        (clocks.rtc, clocks.trust),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let p = meter_until(&mut c, &mut d, 4);
    assert!(
        p.rows.iter().all(|r| r.clock == LogClock::Rtc),
        "{:?}",
        p.rows
    );
    drop(c);
    h.shutdown();
    *p.rows.last().unwrap()
}

/// The windows after the cut: per window, the seconds measured, from a `leq` frame of the
/// new run.
fn windows_after(sub: &Sub, d: &mut ac2_audio::FakeDriver, after: u64) -> Vec<f32> {
    let deadline = Instant::now() + T;
    loop {
        run(d, 0.5);
        if let Some(f) = sub.frame(
            Duration::from_millis(200),
            |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > after),
        ) && let ac2_proto::FrameData::Leq(l) = f.data
        {
            return l.measured;
        }
        assert!(Instant::now() < deadline, "no leq frame of the new run");
    }
}

/// The second boot after the night's cut, the RTC as `rtc`: the clocks it reads, the new
/// run's first row, and the windows' measured seconds.
fn after_the_cut(
    dir: &Path,
    shift: &WallShift,
    shift_ms: i64,
    rtc: Rtc,
    rows_before: u64,
) -> (Clocks, SplLogRow, Vec<f32>) {
    shift.set_ms(shift_ms + CUT_MS);
    set_rtc(&dir.join("rtc"), shift_ms + CUT_MS, rtc);
    let (h, backend) = boot("rtc-night-2", dir, "boot-b", shift);
    let (mut c, sub) = connect(&h, &[b"evt", b"d/1/leq"]);
    let clocks = c.state().clocks;
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let p = meter_until(&mut c, &mut d, rows_before + 3);
    let first = *p
        .rows
        .iter()
        .find(|r| r.gap.is_some() && r.run > 0)
        .unwrap();
    let measured = windows_after(&sub, &mut d, rows_before + 3);
    drop((c, sub));
    h.shutdown();
    (clocks, first, measured)
}

/// The RTC kept the time through a 30 min cut: the new run's gap is known and counts the
/// cut, the hour window still holds the night's first seconds, the minute window only
/// the new ones.
#[test]
fn an_rtc_that_kept_the_time_carries_the_windows_across_the_cut() {
    let dir = tempfile::tempdir().unwrap();
    let shift = WallShift::new(0);
    let last = first_night(dir.path(), &shift);
    let (clocks, first, measured) =
        after_the_cut(dir.path(), &shift, 0, Rtc::At { by_s: 0 }, last.second + 1);
    assert_eq!(
        (clocks.rtc, clocks.trust),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    assert_eq!(
        (first.gap, first.clock),
        (Some(LogGap::Known), LogClock::Rtc)
    );
    let jump = first.second - last.second;
    assert!((1800..1800 + 60).contains(&jump), "index jump {jump}");
    // 1, 5, 10, 30 and 60 min: only the hour reaches back across the cut.
    let old = (last.second + 1) as f32;
    assert!(measured[4] >= measured[0] + old - 0.5, "{measured:?}");
    assert!(measured[..4].iter().all(|m| *m < old + 5.0), "{measured:?}");
}

/// The windows start over, the gap unknown, the row's clock untrusted.
fn starts_over(first: &SplLogRow, measured: &[f32]) {
    assert_eq!(
        (first.gap, first.clock),
        (Some(LogGap::Unknown), LogClock::Unsynced)
    );
    assert!(
        measured.iter().all(|m| (m - measured[0]).abs() < 0.5),
        "every window holds the new run alone: {measured:?}"
    );
}

/// The RTC lost power in the cut (its driver refuses the read): the clock is not
/// trusted, and the windows start over.
#[test]
fn an_rtc_without_a_valid_time_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let shift = WallShift::new(0);
    let last = first_night(dir.path(), &shift);
    let (clocks, first, measured) =
        after_the_cut(dir.path(), &shift, 0, Rtc::Refused, last.second + 1);
    assert_eq!(
        (clocks.rtc, clocks.trust),
        (RtcState::Invalid, ClockTrust::Unknown)
    );
    starts_over(&first, &measured);
}

/// The RTC reads, but an hour from the clock it set: neither can be told right, and the
/// windows start over.
#[test]
fn an_rtc_that_disagrees_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let shift = WallShift::new(0);
    let last = first_night(dir.path(), &shift);
    let (clocks, first, measured) = after_the_cut(
        dir.path(),
        &shift,
        0,
        Rtc::At { by_s: 3600 },
        last.second + 1,
    );
    assert_eq!(
        (clocks.rtc, clocks.trust),
        (RtcState::Disagrees { by_s: 3600 }, ClockTrust::Unknown)
    );
    starts_over(&first, &measured);
}

/// The clock is stepped while the meter runs, the RTC left as it was: from that second the
/// rows are untrusted, and after the cut (the RTC agreeing again) the gap from the last
/// untrusted row is unknown and the windows start over.
#[test]
fn a_clock_stepped_before_the_cut_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let shift = WallShift::new(0);
    set_rtc(&dir.path().join("rtc"), 0, Rtc::At { by_s: 0 });
    let (h, backend) = boot("rtc-step", dir.path(), "boot-a", &shift);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let before = meter_until(&mut c, &mut d, 3);
    assert!(before.rows.iter().all(|r| r.clock == LogClock::Rtc));
    shift.set_ms(3_600_000);
    let after = meter_until(&mut c, &mut d, before.total + 3);
    let last = *after.rows.last().unwrap();
    assert_eq!(last.clock, LogClock::Unsynced, "{:?}", after.rows);
    drop(c);
    h.shutdown();

    let (clocks, first, measured) = after_the_cut(
        dir.path(),
        &shift,
        3_600_000,
        Rtc::At { by_s: 0 },
        last.second + 1,
    );
    assert_eq!(
        clocks.trust,
        ClockTrust::Rtc,
        "the RTC agrees at the new boot"
    );
    assert_eq!(first.gap, Some(LogGap::Unknown));
    assert_eq!(first.clock, LogClock::Rtc);
    assert!(
        measured.iter().all(|m| (m - measured[0]).abs() < 0.5),
        "{measured:?}"
    );
}
