//! What the SPL logs take from the host's clocks (`docs/design/protocol-next.md` §7): a
//! boot clock that counts suspend, the boot's id, the time zone, and the trust in the wall
//! clock (the system clock's status, the RTC's) as the meter jobs read it.
//!
//! `Instant` stops during suspend on Linux and macOS, so a laptop that sleeps for hours and
//! reopens its stream in the same process would see seconds; the boot clock sees hours.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};

use ac2_proto::model::{ClockTrust, LogClock, RtcState, SystemClock, TimeZone};

use crate::config::{BootIdSource, LocalClock, WallClockSource};

/// Milliseconds since boot, suspend included: `CLOCK_BOOTTIME` on Linux.
#[cfg(target_os = "linux")]
pub(crate) fn boot_ms() -> u64 {
    timespec_ms(libc::CLOCK_BOOTTIME)
}

/// Milliseconds since boot, suspend included: Apple's `CLOCK_MONOTONIC`, which keeps
/// counting while the system sleeps (the clock `mach_continuous_time` reads).
#[cfg(target_os = "macos")]
pub(crate) fn boot_ms() -> u64 {
    timespec_ms(libc::CLOCK_MONOTONIC)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn timespec_ms(clock: libc::clockid_t) -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid, writable timespec; the call writes only within it.
    #[allow(unsafe_code)]
    let r = unsafe { libc::clock_gettime(clock, &mut t) };
    if r != 0 {
        return 0;
    }
    let secs = u64::try_from(t.tv_sec).unwrap_or(0);
    let ns = u64::try_from(t.tv_nsec).unwrap_or(0);
    secs * 1000 + ns / 1_000_000
}

/// Milliseconds since boot, suspend included: the interrupt time (100 ns units), which
/// counts sleep and hibernation.
#[cfg(windows)]
pub(crate) fn boot_ms() -> u64 {
    let mut t = 0u64;
    // SAFETY: `t` is a valid, writable u64; the call writes only it.
    #[allow(unsafe_code)]
    unsafe {
        windows_sys::Win32::System::WindowsProgramming::QueryInterruptTime(&mut t);
    }
    t / 10_000
}

/// Any other OS: the process's monotonic clock, which may stop during suspend.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn boot_ms() -> u64 {
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    let ms = T0
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis();
    u64::try_from(ms).unwrap_or(u64::MAX)
}

/// The boot's id: the kernel's on Linux; elsewhere one made per daemon process, so a new
/// process counts as a new boot there (its boot clock readings are not compared with an
/// earlier process's).
pub(crate) fn boot_id(src: &BootIdSource) -> String {
    static ID: OnceLock<String> = OnceLock::new();
    match src {
        BootIdSource::Stated(id) => id.clone(),
        BootIdSource::Os => ID
            .get_or_init(|| {
                #[cfg(target_os = "linux")]
                if let Ok(s) = std::fs::read_to_string("/proc/sys/kernel/random/boot_id") {
                    let s = s.trim();
                    if !s.is_empty() {
                        return s.to_owned();
                    }
                }
                format!("process-{:016x}", crate::util::random_u64())
            })
            .clone(),
    }
}

/// Whether a `TZ` value names an IANA zone (`Europe/Helsinki`, `UTC`, `EST5EDT`) rather than
/// a POSIX rule (`EET-2EEST,M3.5.0/3,M10.5.0/4`, `EST5`), in the zone database's directories.
#[cfg(unix)]
fn iana_name(tz: &str) -> Option<&str> {
    iana_name_in(tz, &zoneinfo_dirs())
}

/// Where the C library looks a `TZ` name up: `TZDIR`, else the usual places.
#[cfg(unix)]
fn zoneinfo_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("TZDIR")
        .into_iter()
        .map(Into::into)
        .collect();
    dirs.extend(
        [
            "/usr/share/zoneinfo",
            "/var/db/timezone/zoneinfo",
            "/usr/lib/zoneinfo",
        ]
        .map(std::path::PathBuf::from),
    );
    dirs
}

/// [`iana_name`] against the zone files in `dirs`. The C library takes a value as a zone
/// when a zone file of that name exists, and a rule and a zone name can be spelled alike
/// (`EST5EDT` is both); a value naming no zone file is a rule, or no zone at all (`Foo`,
/// which the C library reads as UTC): the header then gives the offset, never the value.
#[cfg(any(unix, test))]
fn iana_name_in<'a>(tz: &'a str, dirs: &[std::path::PathBuf]) -> Option<&'a str> {
    let n = tz.strip_prefix(':').unwrap_or(tz);
    let shaped = !n.is_empty()
        && !n.starts_with('/')
        && n.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '+' | '-'));
    if !shaped {
        return None;
    }
    dirs.iter().any(|d| d.join(n).is_file()).then_some(n)
}

/// The host's zone now under `local`: the IANA name when the host has one (`TZ` when it
/// names one, else the system's), nil when it gives only a POSIX rule; the offset in force.
pub(crate) fn zone(local: LocalClock, wall_ns: u64) -> TimeZone {
    let utc_offset_s = local.offset_s(wall_ns);
    let name = match local {
        LocalClock::FixedOffset { .. } => None,
        LocalClock::Host => host_zone_name(),
    };
    TimeZone { name, utc_offset_s }
}

/// The host zone's IANA name. On Unix `TZ` decides local time when it is set, so it
/// decides the name too: nil when it gives only a POSIX rule.
#[cfg(unix)]
fn host_zone_name() -> Option<String> {
    match std::env::var("TZ") {
        Ok(tz) if !tz.is_empty() => iana_name(&tz).map(str::to_owned),
        _ => iana_time_zone::get_timezone().ok(),
    }
}

/// Elsewhere local time follows the system's zone setting whatever `TZ` says, so the
/// name is the system's.
#[cfg(not(unix))]
fn host_zone_name() -> Option<String> {
    iana_time_zone::get_timezone().ok()
}

/// How far the wall clock may move against the boot clock between two readings of the RTC
/// before it counts as stepped, ms: an unsynchronised clock and the boot clock run on the
/// same crystal, and a synchronised one is slewed by at most 0.5 ms a second (30 ms over
/// the minute between readings), so only a step moves them this far apart.
pub(crate) const STEP_MS: i64 = 2000;

/// What the meter jobs read of the host's clocks once a second: the control thread writes
/// the system clock's status and the RTC's state when it reads them, the jobs read the trust
/// without a lock and see a step at once.
#[derive(Debug)]
pub(crate) struct HostClock {
    system: AtomicU8,
    /// The RTC read valid at the last reading.
    rtc_valid: AtomicBool,
    /// The wall clock stepped since that reading.
    stepped: AtomicBool,
    /// Wall clock minus boot clock, ms, at that reading.
    offset_ms: AtomicI64,
    /// The wall clock the meters stamp by.
    wall: WallClockSource,
    /// The boot's id.
    pub(crate) boot_id: String,
    /// Local time, for the band limits' day and night.
    pub(crate) local: LocalClock,
}

/// The handle jobs hold.
pub(crate) type SharedHostClock = Arc<HostClock>;

fn system_code(c: SystemClock) -> u8 {
    match c {
        SystemClock::Synced { .. } => 0,
        SystemClock::Unsynced { .. } => 1,
        SystemClock::NotStated => 2,
    }
}

impl HostClock {
    /// The clocks with the system clock's status as read now; the RTC is taken by
    /// [`Self::set_rtc`] (until then it vouches for nothing).
    pub(crate) fn new(
        system: SystemClock,
        wall: WallClockSource,
        boot_id: String,
        local: LocalClock,
    ) -> Self {
        Self {
            system: AtomicU8::new(system_code(system)),
            rtc_valid: AtomicBool::new(false),
            stepped: AtomicBool::new(false),
            offset_ms: AtomicI64::new(0),
            wall,
            boot_id,
            local,
        }
    }

    /// A host clock for a job run without a daemon: the OS's wall clock, this boot.
    #[cfg(test)]
    pub(crate) fn stated(system: SystemClock, rtc: RtcState, local: LocalClock) -> Self {
        let h = Self::new(
            system,
            WallClockSource::Os,
            boot_id(&BootIdSource::Os),
            local,
        );
        h.set_rtc(rtc, h.sample());
        h
    }

    /// Now on the meters' wall clock, ns since the Unix epoch.
    pub(crate) fn wall_ns(&self) -> u64 {
        self.wall.now_ns()
    }

    /// An OS wall time (a block's stamp) on the meters' wall clock.
    pub(crate) fn wall_of(&self, os_ns: u64) -> u64 {
        self.wall.of(os_ns)
    }

    /// The wall clock and the boot clock read together, ns and ms: what an RTC reading is
    /// taken against and the step baseline it sets, so a step cannot fall between them.
    pub(crate) fn sample(&self) -> (u64, u64) {
        (self.wall_ns(), boot_ms())
    }

    fn offset_of((wall_ns, boot_ms): (u64, u64)) -> i64 {
        let wall_ms = i64::try_from(wall_ns / 1_000_000).unwrap_or(i64::MAX);
        wall_ms - i64::try_from(boot_ms).unwrap_or(i64::MAX)
    }

    fn system(&self) -> SystemClock {
        match self.system.load(Ordering::Relaxed) {
            0 => SystemClock::Synced { maxerror_us: 0 },
            1 => SystemClock::Unsynced { maxerror_us: 0 },
            _ => SystemClock::NotStated,
        }
    }

    /// Whether the RTC agrees with the wall clock now: it read valid, and the wall clock,
    /// held against the boot clock, has not moved by more than [`STEP_MS`] since. A clock
    /// moved further was stepped, and the RTC's word no longer covers it until the RTC
    /// agrees again, synchronised or not: a synchronised clock stepped away from the RTC
    /// no longer rests on it either.
    fn rtc_agrees(&self) -> bool {
        if !self.rtc_valid.load(Ordering::SeqCst) {
            return false;
        }
        if self.stepped.load(Ordering::SeqCst) {
            return false;
        }
        let moved = Self::offset_of(self.sample()) - self.offset_ms.load(Ordering::SeqCst);
        if moved.abs() <= STEP_MS {
            return true;
        }
        if !self.stepped.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                "the system clock was stepped by {:+.1} s since the RTC agreed with it: the \
                 RTC does not vouch for it until it agrees again",
                moved as f64 / 1000.0
            );
        }
        false
    }

    /// The trust now ([`ClockTrust::of`], the RTC counted only while it agrees).
    pub(crate) fn trust(&self) -> ClockTrust {
        let rtc = if self.rtc_agrees() {
            RtcState::Valid
        } else {
            RtcState::Invalid
        };
        ClockTrust::of(self.system(), rtc)
    }

    /// Whether the clock was stepped since the RTC last agreed.
    pub(crate) fn stepped(&self) -> bool {
        self.stepped.load(Ordering::SeqCst)
    }

    /// What a log row stamped now rests on.
    pub(crate) fn clock(&self) -> LogClock {
        let agrees = self.rtc_agrees();
        match self.system() {
            SystemClock::NotStated => LogClock::NotStated,
            SystemClock::Synced { .. } if agrees => LogClock::SyncedRtc,
            SystemClock::Synced { .. } => LogClock::Synced,
            SystemClock::Unsynced { .. } if agrees => LogClock::Rtc,
            SystemClock::Unsynced { .. } => LogClock::Unsynced,
        }
    }

    /// Takes a new reading of the system clock's status.
    pub(crate) fn set_system(&self, c: SystemClock) {
        self.system.store(system_code(c), Ordering::Relaxed);
    }

    /// Takes a new reading of the RTC, read against the clocks at `at` ([`Self::sample`]):
    /// valid, it is where the wall clock is held from then on, any step before it forgotten
    /// (the clock agrees with the RTC again).
    pub(crate) fn set_rtc(&self, rtc: RtcState, at: (u64, u64)) {
        if rtc == RtcState::Valid {
            self.offset_ms.store(Self::offset_of(at), Ordering::SeqCst);
            self.stepped.store(false, Ordering::SeqCst);
        }
        self.rtc_valid
            .store(rtc == RtcState::Valid, Ordering::SeqCst);
    }

    /// Whether the time of day is unknown: the clock not trusted (a meter cut every night
    /// without an RTC restarts its clock from the last save and falls behind by each
    /// night's off time).
    pub(crate) fn time_of_day_unknown(&self) -> bool {
        self.trust() == ClockTrust::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone database of its own: the tests never depend on the host's.
    fn db(zones: &[&str]) -> tempfile::TempDir {
        let db = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        for z in zones {
            let p = db.path().join(z);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("{e}"));
            }
            std::fs::write(p, b"TZif").unwrap_or_else(|e| panic!("{e}"));
        }
        db
    }

    #[test]
    fn a_tz_names_a_zone_or_a_rule() {
        let db = db(&["Europe/Helsinki", "America/Port-au-Prince", "UTC"]);
        let dirs = [db.path().to_path_buf()];
        assert_eq!(
            iana_name_in("Europe/Helsinki", &dirs),
            Some("Europe/Helsinki")
        );
        assert_eq!(
            iana_name_in(":America/Port-au-Prince", &dirs),
            Some("America/Port-au-Prince")
        );
        assert_eq!(iana_name_in("UTC", &dirs), Some("UTC"));
        assert_eq!(iana_name_in("EET-2EEST,M3.5.0/3,M10.5.0/4", &dirs), None);
        assert_eq!(iana_name_in("/usr/share/zoneinfo/UTC", &dirs), None);
        assert_eq!(iana_name_in("<+0330>-3:30", &dirs), None);
    }

    /// Every name is a zone only when the database has a file of that name, as the C
    /// library reads it: the same spelling without one is a rule, and a name without
    /// digits and without a file is no zone at all.
    #[test]
    fn a_zone_name_is_found_in_the_database() {
        let db = db(&["EST5EDT", "Etc/GMT+5", "Etc/GMT-14", "Europe/Helsinki"]);
        let dirs = [db.path().to_path_buf()];
        for z in ["EST5EDT", "Etc/GMT+5", "Etc/GMT-14", "Europe/Helsinki"] {
            assert_eq!(iana_name_in(z, &dirs), Some(z));
        }
        assert_eq!(iana_name_in(":EST5EDT", &dirs), Some("EST5EDT"));
        assert_eq!(iana_name_in("EST5", &dirs), None);
        assert_eq!(iana_name_in("CST6CDT", &dirs), None);
        assert_eq!(iana_name_in("../EST5EDT", &dirs), None);
        assert_eq!(iana_name_in("Foo", &dirs), None);
        assert_eq!(iana_name_in("Europe/Atlantis", &dirs), None);
    }

    #[test]
    fn the_boot_clock_runs_and_the_boot_has_one_id() {
        let a = boot_ms();
        assert!(a > 0);
        assert!(boot_ms() >= a);
        assert_eq!(boot_id(&BootIdSource::Os), boot_id(&BootIdSource::Os));
        let stated = BootIdSource::Stated("boot-b".into());
        assert_eq!(boot_id(&stated), "boot-b");
    }

    const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 1 };
    const UNSYNCED: SystemClock = SystemClock::Unsynced { maxerror_us: 1 };

    #[test]
    fn the_trust_table() {
        use ClockTrust::*;
        let rtcs = [
            RtcState::Absent,
            RtcState::Invalid,
            RtcState::Disagrees { by_s: 3 },
            RtcState::Valid,
            RtcState::NotRead,
        ];
        for rtc in rtcs {
            assert_eq!(ClockTrust::of(SYNCED, rtc), Synced);
            assert_eq!(ClockTrust::of(SystemClock::NotStated, rtc), Synced);
            let want = if rtc == RtcState::Valid { Rtc } else { Unknown };
            assert_eq!(ClockTrust::of(UNSYNCED, rtc), want, "{rtc:?}");
        }
    }

    fn shifted(system: SystemClock, rtc: RtcState) -> (HostClock, crate::config::WallShift) {
        let shift = crate::config::WallShift::new(0);
        let h = HostClock::new(
            system,
            WallClockSource::Shifted(shift.clone()),
            "boot".into(),
            LocalClock::Host,
        );
        h.set_rtc(rtc, h.sample());
        (h, shift)
    }

    /// A step drops the RTC's word until the RTC agrees again: unsynced, the trust with it;
    /// synced, the row's second base. Within the bound nothing changes.
    #[test]
    fn a_step_drops_the_rtc_until_it_agrees_again() {
        let (h, shift) = shifted(UNSYNCED, RtcState::Valid);
        assert_eq!(h.trust(), ClockTrust::Rtc);
        assert_eq!(h.clock(), LogClock::Rtc);
        shift.set_ms(1500);
        assert_eq!(h.trust(), ClockTrust::Rtc, "within the bound");
        shift.set_ms(-2600);
        assert_eq!(h.trust(), ClockTrust::Unknown);
        assert_eq!(h.clock(), LogClock::Unsynced);
        assert!(h.stepped());
        shift.set_ms(0);
        assert_eq!(
            h.trust(),
            ClockTrust::Unknown,
            "stays until the RTC is read"
        );
        h.set_rtc(RtcState::Disagrees { by_s: 3 }, h.sample());
        assert_eq!(h.trust(), ClockTrust::Unknown);
        h.set_rtc(RtcState::Valid, h.sample());
        assert_eq!(h.trust(), ClockTrust::Rtc);
        assert!(!h.stepped());

        let (h, shift) = shifted(SYNCED, RtcState::Valid);
        assert_eq!(h.clock(), LogClock::SyncedRtc);
        shift.set_ms(1500);
        assert_eq!(h.clock(), LogClock::SyncedRtc, "within the bound");
        shift.set_ms(3_600_000);
        assert_eq!(h.trust(), ClockTrust::Synced);
        assert_eq!(h.clock(), LogClock::Synced);
        assert!(h.stepped());
        h.set_rtc(RtcState::Valid, h.sample());
        assert_eq!(h.clock(), LogClock::SyncedRtc);
    }

    /// What a row rests on, for every status against the RTC agreeing or not.
    #[test]
    fn a_rows_clock_names_every_base_it_rests_on() {
        for (system, rtc, want) in [
            (SYNCED, RtcState::Valid, LogClock::SyncedRtc),
            (SYNCED, RtcState::Invalid, LogClock::Synced),
            (SYNCED, RtcState::Absent, LogClock::Synced),
            (SYNCED, RtcState::Disagrees { by_s: 3 }, LogClock::Synced),
            (UNSYNCED, RtcState::Valid, LogClock::Rtc),
            (UNSYNCED, RtcState::Invalid, LogClock::Unsynced),
            (
                UNSYNCED,
                RtcState::Disagrees { by_s: 3 },
                LogClock::Unsynced,
            ),
            (
                SystemClock::NotStated,
                RtcState::NotRead,
                LogClock::NotStated,
            ),
            (SystemClock::NotStated, RtcState::Valid, LogClock::NotStated),
        ] {
            let (h, _shift) = shifted(system, rtc);
            assert_eq!(h.clock(), want, "{system:?} {rtc:?}");
        }
    }

    #[test]
    fn the_time_of_day_is_unknown_only_when_the_clock_is_not_trusted() {
        let h = HostClock::stated(UNSYNCED, RtcState::Absent, LocalClock::Host);
        assert!(h.time_of_day_unknown());
        h.set_system(SYNCED);
        assert!(!h.time_of_day_unknown());
        h.set_system(UNSYNCED);
        h.set_rtc(RtcState::Valid, h.sample());
        assert!(!h.time_of_day_unknown());
        h.set_rtc(RtcState::Invalid, h.sample());
        assert!(h.time_of_day_unknown());
        let ns = HostClock::stated(SystemClock::NotStated, RtcState::NotRead, LocalClock::Host);
        assert!(!ns.time_of_day_unknown());
        assert_eq!(ns.clock(), LogClock::NotStated);
    }
}
