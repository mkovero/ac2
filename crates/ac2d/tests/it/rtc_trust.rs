//! A standalone meter cut every night: the kernel set its clock from the RTC at boot, and a
//! cabled one synchronises it minutes later. When the RTC kept the time (its time reads and
//! agrees with the clock) the Leq windows carry across the cut, aged by its length, also
//! from a synchronised evening the RTC agreed with; when it lost power, disagrees, was
//! never seen to agree with the synchronised clock, or the clock was stepped since it last
//! agreed, they start over. The RTC, the boot, the system clock's status and the wall clock
//! are the test's, never the host's: a stated boot id per "boot", an RTC that keeps the
//! shifted clock's time (a stated offset from it) or refuses its read, a stated or settable
//! status, and a shifted wall clock.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::MeasId;
use ac2d::{
    AutosaveConfig, BootIdSource, Daemon, FollowingRtc, Handle, RtcSource, SettableClock,
    SystemClockSource, WallClockSource, WallShift,
};
use common::*;

const T: Duration = Duration::from_secs(10);
const M: MeasId = MeasId(1);
/// The night's cut.
const CUT_MS: i64 = 30 * 60 * 1000;

/// What the RTC gives from its next read on.
enum Rtc {
    /// The time on the shifted clock plus `by_s`, running with it.
    At { by_s: i64 },
    /// A read the driver refuses (its chip lost power).
    Refused,
}

/// The meter's host: its wall clock, shifted from the test's, and its RTC.
struct Meter {
    shift: WallShift,
    rtc: FollowingRtc,
}

impl Meter {
    fn new() -> Self {
        Self {
            shift: WallShift::new(0),
            rtc: FollowingRtc::new(0, 0),
        }
    }

    fn set_rtc(&self, rtc: Rtc) {
        match rtc {
            Rtc::At { by_s } => self.rtc.set(by_s * 1000, 0),
            Rtc::Refused => self.rtc.refuse(),
        }
    }
}

const UNSYNCED: SystemClock = SystemClock::Unsynced {
    maxerror_us: 16_000_000,
};
const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 3027 };

/// A boot of the meter `m` on `boot`, never synchronised. The RTC's vouch is kept under
/// `dir/run`, as the runtime directory keeps it.
fn boot(name: &str, dir: &Path, boot: &str, m: &Meter) -> (Handle, ac2_audio::FakeBackend) {
    boot_with(name, dir, boot, m, SystemClockSource::Stated(UNSYNCED))
}

/// [`boot`] with the system clock's status from `system`.
fn boot_with(
    name: &str,
    dir: &Path,
    boot: &str,
    m: &Meter,
    system: SystemClockSource,
) -> (Handle, ac2_audio::FakeBackend) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(&unique(name)));
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    cfg.system_clock = system;
    cfg.rtc = RtcSource::Following(m.rtc.clone());
    cfg.rtc_vouch = Some(dir.join("run").join(ac2d::RTC_VOUCH_FILE));
    cfg.boot_id = BootIdSource::Stated(boot.into());
    cfg.wall_clock = WallClockSource::Shifted(m.shift.clone());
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
fn first_night(dir: &Path, m: &Meter) -> SplLogRow {
    m.set_rtc(Rtc::At { by_s: 0 });
    let (h, backend) = boot("rtc-night-1", dir, "boot-a", m);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let clocks = c.state().clocks;
    assert_eq!(
        (clocks.rtc, clocks.trust()),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let p = meter_until(&mut c, &mut d, 4);
    assert!(
        p.rows
            .iter()
            .all(|r| r.clock == LogClock::NOT_CORRECTED_AGREES),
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

/// After the cut: the clocks the new boot reads, the new run's first row, the windows'
/// measured seconds, and the seconds the log measured before the new run.
struct AfterCut {
    clocks: Clocks,
    first: SplLogRow,
    measured: Vec<f32>,
    before: f32,
}

/// The second boot after the night's cut, the RTC as `rtc`.
fn after_the_cut(dir: &Path, m: &Meter, shift_ms: i64, rtc: Rtc, rows_before: u64) -> AfterCut {
    m.shift.set_ms(shift_ms + CUT_MS);
    m.set_rtc(rtc);
    let (h, backend) = boot("rtc-night-2", dir, "boot-b", m);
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
    let before = p
        .rows
        .iter()
        .filter(|r| r.run < first.run)
        .map(|r| r.measured.0 as f32)
        .sum();
    let measured = windows_after(&sub, &mut d, rows_before + 3);
    drop((c, sub));
    h.shutdown();
    AfterCut {
        clocks,
        first,
        measured,
        before,
    }
}

/// The windows carried across the cut: the minute to half hour hold the new run alone (the
/// minute's figure), the hour the new run and every second before the cut.
fn carried(a: &AfterCut) {
    let m = &a.measured;
    assert!(
        m[..4].iter().all(|x| (x - m[0]).abs() < 0.5),
        "the short windows hold the new run alone: {m:?}"
    );
    assert!(m[0] < 60.0, "{m:?}");
    assert!(
        (m[4] - (m[0] + a.before)).abs() < 0.5,
        "the hour holds the {} s before the cut: {m:?}",
        a.before
    );
}

/// The RTC kept the time through a 30 min cut: the new run's gap is known and counts the
/// cut, the hour window still holds the night's first seconds, the minute window only
/// the new ones.
#[test]
fn an_rtc_that_kept_the_time_carries_the_windows_across_the_cut() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    let last = first_night(dir.path(), &m);
    let a = after_the_cut(dir.path(), &m, 0, Rtc::At { by_s: 0 }, last.second + 1);
    assert_eq!(
        (a.clocks.rtc, a.clocks.trust()),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    assert_eq!(
        (a.first.gap, a.first.clock),
        (Some(LogGap::Known), LogClock::NOT_CORRECTED_AGREES)
    );
    let jump = a.first.second - last.second;
    assert!((1800..1800 + 60).contains(&jump), "index jump {jump}");
    // 1, 5, 10, 30 and 60 min: only the hour reaches back across the cut.
    assert!(a.before >= 4.0, "{}", a.before);
    carried(&a);
}

/// The windows start over, the gap unknown, the row's clock `clock`.
fn starts_over(a: &AfterCut, clock: LogClock) {
    assert_eq!((a.first.gap, a.first.clock), (Some(LogGap::Unknown), clock));
    let m = &a.measured;
    assert!(
        m.iter().all(|x| (x - m[0]).abs() < 0.5) && m[0] < 60.0,
        "every window holds the new run alone: {m:?}"
    );
}

/// The RTC lost power in the cut (its driver refuses the read): the clock is not
/// trusted, and the windows start over.
#[test]
fn an_rtc_without_a_valid_time_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    let last = first_night(dir.path(), &m);
    let a = after_the_cut(dir.path(), &m, 0, Rtc::Refused, last.second + 1);
    assert_eq!(
        (a.clocks.rtc, a.clocks.trust()),
        (RtcState::Invalid, ClockTrust::Unknown)
    );
    starts_over(&a, LogClock::NOT_CORRECTED);
}

/// The RTC reads, but an hour from the clock it set: neither can be told right, and the
/// windows start over.
#[test]
fn an_rtc_that_disagrees_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    let last = first_night(dir.path(), &m);
    let a = after_the_cut(dir.path(), &m, 0, Rtc::At { by_s: 3600 }, last.second + 1);
    // The RTC reads whole seconds, the middle of the one under way taken as now: 3600 s,
    // or a second more at the turn of one.
    assert!(
        matches!(a.clocks.rtc, RtcState::Disagrees { by_s: 3600..=3601 }),
        "{:?}",
        a.clocks
    );
    assert_eq!(a.clocks.trust(), ClockTrust::Unknown);
    starts_over(&a, LogClock::NOT_CORRECTED);
}

/// The clock is stepped while the meter runs, the RTC left as it was: from that second the
/// rows are untrusted, and after the cut (the RTC agreeing again) the gap from the last
/// untrusted row is unknown and the windows start over.
#[test]
fn a_clock_stepped_before_the_cut_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    m.set_rtc(Rtc::At { by_s: 0 });
    let (h, backend) = boot("rtc-step", dir.path(), "boot-a", &m);
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let before = meter_until(&mut c, &mut d, 3);
    assert!(
        before
            .rows
            .iter()
            .all(|r| r.clock == LogClock::NOT_CORRECTED_AGREES)
    );
    // Stepped an hour on, the RTC left where it was.
    m.shift.set_ms(3_600_000);
    m.rtc.set(-3_600_000, 0);
    let after = meter_until(&mut c, &mut d, before.total + 3);
    let last = *after.rows.last().unwrap();
    assert_eq!(last.clock, LogClock::NOT_CORRECTED, "{:?}", after.rows);
    drop(c);
    h.shutdown();

    let a = after_the_cut(
        dir.path(),
        &m,
        3_600_000,
        Rtc::At { by_s: 0 },
        last.second + 1,
    );
    assert_eq!(
        a.clocks.trust(),
        ClockTrust::Rtc,
        "the RTC agrees at the new boot"
    );
    starts_over(&a, LogClock::NOT_CORRECTED_AGREES);
}

/// A cabled meter, every night: it boots on the RTC's time, NTP synchronises the clock a
/// little later in the run (the RTC still agreeing), the power is cut, and the next boot
/// starts on the RTC's time again. The rows before the synchronisation are re-stamped from
/// it, the evening's last row rests on both clocks, and so the gap to the next boot's RTC
/// time is known and the hour window carries the evening.
#[test]
fn slow_a_cabled_meter_synchronised_in_the_evening_carries_its_windows_every_night() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    m.set_rtc(Rtc::At { by_s: 0 });
    let system = SettableClock::new(UNSYNCED);
    let (h, backend) = boot_with(
        "rtc-cabled",
        dir.path(),
        "boot-a",
        &m,
        SystemClockSource::Settable(system.clone()),
    );
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    assert_eq!(c.state().clocks.trust(), ClockTrust::Rtc);
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let before = meter_until(&mut c, &mut d, 3);
    assert!(
        before
            .rows
            .iter()
            .all(|r| r.clock == LogClock::NOT_CORRECTED_AGREES)
    );
    system.set(SYNCED);
    // The status is read every 5 s: meter until the rows rest on both clocks.
    let deadline = Instant::now() + Duration::from_secs(20);
    let evening = loop {
        let total = page(&mut c).total;
        let p = meter_until(&mut c, &mut d, total + 1);
        if p.rows.last().unwrap().clock == LogClock::CORRECTED_AGREES {
            break meter_until(&mut c, &mut d, p.total + 2);
        }
        assert!(Instant::now() < deadline, "{:?}", p.rows);
    };
    assert_eq!(
        c.state().clocks.trust(),
        ClockTrust::Synced,
        "{:?}",
        c.state().clocks
    );
    let synced_from = evening
        .rows
        .iter()
        .position(|r| r.clock == LogClock::CORRECTED_AGREES)
        .unwrap();
    assert!(
        evening.rows[..synced_from]
            .iter()
            .all(|r| r.clock == LogClock::COUNTED_BACK),
        "the RTC's rows re-stamped from the synchronised clock: {:?}",
        evening.rows
    );
    assert!(
        evening.rows[synced_from..]
            .iter()
            .all(|r| r.clock == LogClock::CORRECTED_AGREES),
        "{:?}",
        evening.rows
    );
    let last = *evening.rows.last().unwrap();
    drop(c);
    h.shutdown();

    let a = after_the_cut(dir.path(), &m, 0, Rtc::At { by_s: 0 }, last.second + 1);
    assert_eq!(
        (a.clocks.rtc, a.clocks.trust()),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    assert_eq!(
        (a.first.gap, a.first.clock),
        (Some(LogGap::Known), LogClock::NOT_CORRECTED_AGREES)
    );
    let jump = a.first.second - last.second;
    assert!((1800..1800 + 60).contains(&jump), "index jump {jump}");
    carried(&a);
}

/// The clock was synchronised all evening but the RTC was 3 min off it (never seen to
/// agree), and the next boot's clock is set from that RTC: the two times rest on clocks
/// 3 min apart, so the gap is unknown and the windows start over, though the RTC agrees
/// with the clock it set.
#[test]
fn a_synced_evening_the_rtc_never_agreed_with_starts_the_windows_over() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    m.set_rtc(Rtc::At { by_s: 180 });
    let (h, backend) = boot_with(
        "rtc-off-synced",
        dir.path(),
        "boot-a",
        &m,
        SystemClockSource::Stated(SYNCED),
    );
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let clocks = c.state().clocks;
    assert!(
        matches!(clocks.rtc, RtcState::Disagrees { by_s: 180..=181 }),
        "{clocks:?}"
    );
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    open_and_start(&mut c);
    let mut d = driver(&backend);
    let evening = meter_until(&mut c, &mut d, 4);
    assert!(
        evening.rows.iter().all(|r| r.clock == LogClock::CORRECTED),
        "{:?}",
        evening.rows
    );
    let last = *evening.rows.last().unwrap();
    drop(c);
    h.shutdown();

    // The kernel set the clock from the RTC: 3 min ahead of where it was, and agreeing.
    let a = after_the_cut(
        dir.path(),
        &m,
        180_000,
        Rtc::At { by_s: 0 },
        last.second + 1,
    );
    assert_eq!(
        (a.clocks.rtc, a.clocks.trust()),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    starts_over(&a, LogClock::NOT_CORRECTED_AGREES);
}

/// A daemon started again on the same boot (a crash, a restart of its unit, a deploy)
/// takes over the RTC's vouch kept in the runtime directory, its moment and so the drift
/// allowed since unchanged; after a step while no daemon ran it compares afresh.
#[test]
fn a_daemon_started_again_on_the_boot_takes_over_the_vouch() {
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::new();
    let kept = dir.path().join("run").join(ac2d::RTC_VOUCH_FILE);
    let trust = |name: &str| {
        let (h, _backend) = boot(name, dir.path(), "boot-a", &m);
        let (mut c, _sub) = connect(&h, &[b"evt"]);
        let clocks = c.state().clocks;
        drop(c);
        h.shutdown();
        (clocks.rtc, clocks.trust())
    };
    assert_eq!(trust("rtc-again-1"), (RtcState::Valid, ClockTrust::Rtc));
    let vouch = std::fs::read_to_string(&kept).unwrap();
    assert!(vouch.contains("\"boot_id\":\"boot-a\""), "{vouch}");

    assert_eq!(trust("rtc-again-2"), (RtcState::Valid, ClockTrust::Rtc));
    assert_eq!(
        std::fs::read_to_string(&kept).unwrap(),
        vouch,
        "taken over, not made afresh"
    );

    // Stepped 3 s while no daemon ran, the RTC left where it was.
    m.shift.set_ms(3000);
    m.rtc.set(-3000, 0);
    let (rtc, trust) = trust("rtc-again-3");
    assert!(
        matches!(rtc, RtcState::Disagrees { by_s: -3..=-2 }),
        "{rtc:?}"
    );
    assert_eq!(trust, ClockTrust::Unknown);
    assert!(!kept.exists(), "the ended vouch is not kept");
}
