//! What the SPL logs take from the host's clocks (`docs/design/protocol-next.md` §7): a
//! boot clock that counts suspend, the boot's id, the time zone, and the trust in the wall
//! clock (the system clock's status, the RTC's) as the meter jobs read it.
//!
//! `Instant` stops during suspend on Linux and macOS, so a laptop that sleeps for hours and
//! reopens its stream in the same process would see seconds; the boot clock sees hours.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};

use ac2_proto::model::{ClockTrust, LogClock, RtcState, SystemClock, TimeCorrection, TimeZone};

use crate::config::{BootIdSource, LocalClock, WallClockSource};
use crate::rtc::RtcReading;

mod together;
pub(crate) mod vouch;

/// Milliseconds since boot, suspend included: the OS's boot clock (below), and in unit tests
/// whatever a test moved it on by ([`boot_ahead`]).
pub(crate) fn boot_ms() -> u64 {
    os_boot_ms() + boot_ahead::get()
}

/// A unit test's own boot clock: moved on by hand on the test's thread, so a stall or a
/// suspend of seconds is simulated without taking them.
#[cfg(test)]
pub(crate) mod boot_ahead {
    use std::cell::Cell;

    thread_local! {
        static AHEAD: Cell<u64> = const { Cell::new(0) };
    }

    /// Moves this thread's boot clock on by `ms`.
    pub(crate) fn advance(ms: u64) {
        AHEAD.with(|a| a.set(a.get() + ms));
    }

    pub(super) fn get() -> u64 {
        AHEAD.with(Cell::get)
    }
}

#[cfg(not(test))]
mod boot_ahead {
    pub(super) const fn get() -> u64 {
        0
    }
}

/// Milliseconds since boot, suspend included: `CLOCK_BOOTTIME` on Linux.
#[cfg(target_os = "linux")]
fn os_boot_ms() -> u64 {
    timespec_ms(libc::CLOCK_BOOTTIME)
}

/// Milliseconds since boot, suspend included: Apple's `CLOCK_MONOTONIC`, which keeps
/// counting while the system sleeps (the clock `mach_continuous_time` reads).
#[cfg(target_os = "macos")]
fn os_boot_ms() -> u64 {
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
fn os_boot_ms() -> u64 {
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
fn os_boot_ms() -> u64 {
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

/// How far the wall clock may move against the boot clock before it counts as stepped,
/// ms. Both count the same kernel time: what the discipline daemon steers (the frequency,
/// a slewed offset) applies to both alike, so only a step moves one against the other
/// (a leap second is one of 1 s, within the bound).
pub(crate) const STEP_MS: i64 = 2000;

/// How fast the RTC and a system clock it vouches for may drift apart, ppm. Without
/// synchronisation each runs on its own crystal (the RTC's, the SoC's), each within about
/// ±50 ppm of nominal over temperature, so two healthy ones part by up to about 100 ppm
/// (8.6 s a day). The wall clock's continuity is proved against the boot clock instead;
/// this only keeps an RTC that stopped, jumped or runs far off detectable.
pub(crate) const DRIFT_PPM: i64 = 100;

/// Most the RTC and the system clock may be apart `since_ms` after the RTC vouched for the
/// clock, the clock not stepped since, ms.
pub(crate) fn agree_bound_ms(since_ms: u64) -> i64 {
    let drift = since_ms.saturating_mul(DRIFT_PPM.unsigned_abs()) / 1_000_000;
    crate::rtc::AGREE_MS.saturating_add(i64::try_from(drift).unwrap_or(i64::MAX))
}

/// No vouch: the boot clock's ms of the vouch is never negative.
const NO_VOUCH: i64 = -1;

/// What the meter jobs read of the host's clocks once a second: the control thread writes
/// the system clock's status and the RTC's state when it reads them, the jobs read the trust
/// without a lock and see a step at once.
///
/// The RTC vouches for the clock when the two are compared and agree within
/// [`crate::rtc::AGREE_MS`]: at start, and again after a step; a daemon started again on
/// the same boot takes over the vouch an earlier one made ([`vouch`]). From then on what keeps the
/// clock right is its own continuity, held against the boot clock: two free-running
/// crystals drift apart, and that drift is not the clock going wrong, so a later reading
/// keeps the vouch while it stays within [`agree_bound_ms`] of the time since. A step, or a
/// reading beyond that bound, ends it. A read that gives no time ends nothing (the clock is
/// as continuous as before), but the RTC is not `valid` while it gives none.
#[derive(Debug)]
pub(crate) struct HostClock {
    system: AtomicU8,
    /// The RTC read valid at the last reading.
    rtc_valid: AtomicBool,
    /// The wall clock stepped since the vouch.
    stepped: AtomicBool,
    /// Wall clock minus boot clock, ms, at the vouch.
    offset_ms: AtomicI64,
    /// The boot clock at the vouch, ms; [`NO_VOUCH`] while the RTC vouches for nothing.
    vouched_ms: AtomicI64,
    /// The wall clock the meters stamp by.
    wall: WallClockSource,
    /// Where the vouch is kept for a daemon started again on this boot ([`vouch`]).
    vouch_file: Option<std::path::PathBuf>,
    /// The file holds this daemon's vouch (kept or taken over), not yet removed.
    kept: AtomicBool,
    /// The boot's id.
    pub(crate) boot_id: String,
    /// Local time, for the band limits' day and night.
    pub(crate) local: LocalClock,
}

/// The handle jobs hold.
pub(crate) type SharedHostClock = Arc<HostClock>;

/// The status kept as its one judgement ([`SystemClock::correction`]): nothing here reads
/// the stated error but through it.
fn system_code(c: SystemClock) -> u8 {
    match c.correction() {
        TimeCorrection::Corrected => 0,
        TimeCorrection::NotCorrected => 1,
        TimeCorrection::NotStated => 2,
    }
}

impl HostClock {
    /// The clocks with the system clock's status as read now; the RTC is taken by
    /// [`Self::take_rtc`] (until then it vouches for nothing).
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
            vouched_ms: AtomicI64::new(NO_VOUCH),
            wall,
            vouch_file: None,
            kept: AtomicBool::new(false),
            boot_id,
            local,
        }
    }

    /// A host clock for a job run without a daemon: the OS's wall clock, this boot, the RTC
    /// read as `rtc` states it.
    #[cfg(test)]
    pub(crate) fn stated(system: SystemClock, rtc: RtcState, local: LocalClock) -> Self {
        let h = Self::new(
            system,
            WallClockSource::Os,
            boot_id(&BootIdSource::Os),
            local,
        );
        h.take_rtc(RtcReading::stating(rtc), h.sample_together());
        h
    }

    /// A sample read together, tried until one is ([`Self::sample`]).
    #[cfg(test)]
    pub(crate) fn sample_together(&self) -> (u64, u64) {
        loop {
            if let Some(at) = self.sample() {
                return at;
            }
        }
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
    /// taken against and the step baseline it sets, so a step cannot fall between them,
    /// nor a stall read as one ([`together`]); `None` when a stall came between every try.
    pub(crate) fn sample(&self) -> Option<(u64, u64)> {
        together::together(|| self.wall_ns(), boot_ms)
    }

    fn offset_of((wall_ns, boot_ms): (u64, u64)) -> i64 {
        let wall_ms = i64::try_from(wall_ns / 1_000_000).unwrap_or(i64::MAX);
        wall_ms.saturating_sub(i64::try_from(boot_ms).unwrap_or(i64::MAX))
    }

    fn system(&self) -> TimeCorrection {
        match self.system.load(Ordering::Relaxed) {
            0 => TimeCorrection::Corrected,
            1 => TimeCorrection::NotCorrected,
            _ => TimeCorrection::NotStated,
        }
    }

    /// Whether the RTC's vouch still covers the clock at `at` ([`Self::sample`]): there is
    /// one, and the wall clock, held against the boot clock, has not moved by more than
    /// [`STEP_MS`] since. A clock moved further was stepped, and the vouch is gone until
    /// the RTC agrees again, synchronised or not: a synchronised clock stepped away from
    /// the RTC no longer rests on it either.
    fn vouched(&self, at: (u64, u64)) -> bool {
        if self.vouched_ms.load(Ordering::SeqCst) == NO_VOUCH {
            return false;
        }
        if self.stepped.load(Ordering::SeqCst) {
            return false;
        }
        let moved = Self::offset_of(at).saturating_sub(self.offset_ms.load(Ordering::SeqCst));
        if moved.unsigned_abs() <= STEP_MS.unsigned_abs() {
            return true;
        }
        // The kept file is left to the control thread ([`Self::drop_vouch_if_stepped`]):
        // this runs on the meters' threads too, and a removal from here could land after
        // the control thread wrote a fresh vouch's file.
        if !self.stepped.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                "the system clock was stepped by {:+.1} s since the RTC vouched for it: the \
                 RTC does not vouch for it until it agrees again",
                moved as f64 / 1000.0
            );
        }
        false
    }

    /// [`Self::vouched`] at a sample that may be none ([`Self::sample`]): a pair read
    /// across a stall cannot tell a step from the stall, so it judges nothing and the vouch
    /// stands as the last sample left it; the next sample decides.
    fn covers(&self, at: Option<(u64, u64)>) -> bool {
        match at {
            Some(at) => self.vouched(at),
            None => {
                self.vouched_ms.load(Ordering::SeqCst) != NO_VOUCH
                    && !self.stepped.load(Ordering::SeqCst)
            }
        }
    }

    /// Whether the RTC vouches for the wall clock now: its last reading was valid and the
    /// vouch still covers the clock.
    fn rtc_agrees(&self) -> bool {
        self.rtc_valid.load(Ordering::SeqCst) && self.covers(self.sample())
    }

    /// The trust now ([`ClockTrust::of`], the RTC counted only while it vouches).
    pub(crate) fn trust(&self) -> ClockTrust {
        let rtc = if self.rtc_agrees() {
            RtcState::Valid
        } else {
            RtcState::Invalid
        };
        ClockTrust::of(self.system(), rtc)
    }

    /// Whether the clock was stepped since the RTC last vouched for it.
    pub(crate) fn stepped(&self) -> bool {
        self.stepped.load(Ordering::SeqCst)
    }

    /// What a log row stamped now rests on.
    pub(crate) fn clock(&self) -> LogClock {
        let agrees = self.rtc_agrees();
        match self.system() {
            TimeCorrection::NotStated => LogClock::NOT_STATED,
            TimeCorrection::Corrected if agrees => LogClock::CORRECTED_AGREES,
            TimeCorrection::Corrected => LogClock::CORRECTED,
            TimeCorrection::NotCorrected if agrees => LogClock::NOT_CORRECTED_AGREES,
            TimeCorrection::NotCorrected => LogClock::NOT_CORRECTED,
        }
    }

    /// Takes a new reading of the system clock's status.
    pub(crate) fn set_system(&self, c: SystemClock) {
        self.system.store(system_code(c), Ordering::Relaxed);
    }

    /// Reads the RTC by `rtc` (given the wall clock, ns) against the clocks at `at`
    /// ([`Self::sample`]) and takes it ([`Self::take_rtc`]); `None`, the RTC not read and
    /// nothing changed, when `at` is none: a baseline read across a stall would skew every
    /// later step judged against it.
    pub(crate) fn read_rtc(
        &self,
        at: Option<(u64, u64)>,
        rtc: impl FnOnce(u64) -> RtcReading,
    ) -> Option<RtcState> {
        let at = at?;
        Some(self.take_rtc(rtc(at.0), at))
    }

    /// Takes a new reading of the RTC, read against the clocks at `at` ([`Self::sample`]),
    /// and gives the state it publishes. While a vouch covers the clock (no step since) the
    /// reading stays `valid` within the drift since the vouch ([`agree_bound_ms`]), and the
    /// vouch keeps its moment: a reading within 2 s does not restart it, since the RTC's
    /// whole seconds and the drift so far are already in it. Beyond the bound the vouch
    /// ends. Without a vouch, a reading within [`crate::rtc::AGREE_MS`] vouches afresh: the
    /// wall clock is held from here, any step before forgotten. A reading without a time
    /// leaves the vouch as it was: the clock's continuity does not rest on the RTC, and a
    /// later reading within the bound makes it `valid` again.
    pub(crate) fn take_rtc(&self, reading: RtcReading, at: (u64, u64)) -> RtcState {
        let state = match reading {
            RtcReading::Time { .. } if self.vouched(at) => {
                let from = u64::try_from(self.vouched_ms.load(Ordering::SeqCst)).unwrap_or(0);
                let state = reading.within(agree_bound_ms(at.1.saturating_sub(from)));
                if state != RtcState::Valid {
                    self.vouched_ms.store(NO_VOUCH, Ordering::SeqCst);
                    self.drop_kept_vouch();
                    tracing::warn!(
                        "the RTC is {state:?} against the system clock it vouched for, beyond \
                         what two crystals drift apart: it no longer vouches for the clock"
                    );
                }
                state
            }
            RtcReading::Time { .. } => {
                let state = reading.within(crate::rtc::AGREE_MS);
                if state == RtcState::Valid {
                    self.offset_ms.store(Self::offset_of(at), Ordering::SeqCst);
                    self.vouched_ms
                        .store(i64::try_from(at.1).unwrap_or(i64::MAX), Ordering::SeqCst);
                    self.stepped.store(false, Ordering::SeqCst);
                    self.keep_vouch();
                } else {
                    self.vouched_ms.store(NO_VOUCH, Ordering::SeqCst);
                    self.drop_kept_vouch();
                }
                state
            }
            RtcReading::Absent | RtcReading::Invalid | RtcReading::NotRead => {
                reading.within(crate::rtc::AGREE_MS)
            }
        };
        self.rtc_valid
            .store(state == RtcState::Valid, Ordering::SeqCst);
        state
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
            assert_eq!(ClockTrust::of(SYNCED.correction(), rtc), Synced);
            assert_eq!(
                ClockTrust::of(SystemClock::NotStated.correction(), rtc),
                Synced
            );
            let want = if rtc == RtcState::Valid { Rtc } else { Unknown };
            assert_eq!(ClockTrust::of(UNSYNCED.correction(), rtc), want, "{rtc:?}");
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
        h.take_rtc(RtcReading::stating(rtc), h.sample_together());
        (h, shift)
    }

    /// A step drops the RTC's word until the RTC agrees again: unsynced, the trust with it;
    /// synced, the row's second base. Within the bound nothing changes.
    #[test]
    fn a_step_drops_the_rtc_until_it_agrees_again() {
        let (h, shift) = shifted(UNSYNCED, RtcState::Valid);
        assert_eq!(h.trust(), ClockTrust::Rtc);
        assert_eq!(h.clock(), LogClock::NOT_CORRECTED_AGREES);
        shift.set_ms(1500);
        assert_eq!(h.trust(), ClockTrust::Rtc, "within the bound");
        shift.set_ms(-2600);
        assert_eq!(h.trust(), ClockTrust::Unknown);
        assert_eq!(h.clock(), LogClock::NOT_CORRECTED);
        assert!(h.stepped());
        shift.set_ms(0);
        assert_eq!(
            h.trust(),
            ClockTrust::Unknown,
            "stays until the RTC is read"
        );
        h.take_rtc(
            RtcReading::stating(RtcState::Disagrees { by_s: 3 }),
            h.sample_together(),
        );
        assert_eq!(h.trust(), ClockTrust::Unknown);
        h.take_rtc(RtcReading::stating(RtcState::Valid), h.sample_together());
        assert_eq!(h.trust(), ClockTrust::Rtc);
        assert!(!h.stepped());

        let (h, shift) = shifted(SYNCED, RtcState::Valid);
        assert_eq!(h.clock(), LogClock::CORRECTED_AGREES);
        shift.set_ms(1500);
        assert_eq!(h.clock(), LogClock::CORRECTED_AGREES, "within the bound");
        shift.set_ms(3_600_000);
        assert_eq!(h.trust(), ClockTrust::Synced);
        assert_eq!(h.clock(), LogClock::CORRECTED);
        assert!(h.stepped());
        h.take_rtc(RtcReading::stating(RtcState::Valid), h.sample_together());
        assert_eq!(h.clock(), LogClock::CORRECTED_AGREES);
    }

    /// What a row rests on, for every status against the RTC agreeing or not.
    #[test]
    fn a_rows_clock_names_every_base_it_rests_on() {
        for (system, rtc, want) in [
            (SYNCED, RtcState::Valid, LogClock::CORRECTED_AGREES),
            (SYNCED, RtcState::Invalid, LogClock::CORRECTED),
            (SYNCED, RtcState::Absent, LogClock::CORRECTED),
            (SYNCED, RtcState::Disagrees { by_s: 3 }, LogClock::CORRECTED),
            (UNSYNCED, RtcState::Valid, LogClock::NOT_CORRECTED_AGREES),
            (UNSYNCED, RtcState::Invalid, LogClock::NOT_CORRECTED),
            (
                UNSYNCED,
                RtcState::Disagrees { by_s: 3 },
                LogClock::NOT_CORRECTED,
            ),
            (
                SystemClock::NotStated,
                RtcState::NotRead,
                LogClock::NOT_STATED,
            ),
            (
                SystemClock::NotStated,
                RtcState::Valid,
                LogClock::NOT_STATED,
            ),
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
        h.take_rtc(RtcReading::stating(RtcState::Valid), h.sample_together());
        assert!(!h.time_of_day_unknown());
        h.take_rtc(RtcReading::stating(RtcState::Invalid), h.sample_together());
        assert!(h.time_of_day_unknown());
        let ns = HostClock::stated(SystemClock::NotStated, RtcState::NotRead, LocalClock::Host);
        assert!(!ns.time_of_day_unknown());
        assert_eq!(ns.clock(), LogClock::NOT_STATED);
    }
}

/// The RTC's vouch over one long boot without network: the RTC and the system clock run on
/// crystals of their own and drift apart, which must not withdraw trust; a step, a stuck
/// RTC or one that drifts beyond two crystals' worth must.
#[cfg(test)]
mod vouch_tests {
    use super::*;
    use crate::rtc::read_tree;

    const HOUR_MS: u64 = 3_600_000;

    /// A `/sys/class/rtc` tree whose RTC reads `wall_ms` (whole seconds), or refuses.
    fn rtc_at(root: &std::path::Path, wall_ms: Option<u64>) {
        let dir = root.join("rtc0");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("hctosys"), "1\n").unwrap_or_else(|e| panic!("{e}"));
        let p = dir.join("since_epoch");
        match wall_ms {
            Some(ms) => std::fs::write(p, format!("{}\n", ms / 1000)),
            None => std::fs::create_dir(p),
        }
        .unwrap_or_else(|e| panic!("{e}"));
    }

    /// One boot of a meter whose RTC vouched for its clock at `at0`, the wall clock on a
    /// whole second there so the RTC's whole seconds read alike on every run.
    struct Boot {
        h: HostClock,
        shift: crate::config::WallShift,
        step_ms: std::cell::Cell<i64>,
        at0: (u64, u64),
        tree: tempfile::TempDir,
    }

    impl Boot {
        fn new() -> Self {
            let shift = crate::config::WallShift::new(0);
            let h = HostClock::new(
                SystemClock::Unsynced { maxerror_us: 1 },
                WallClockSource::Shifted(shift.clone()),
                "boot".into(),
                LocalClock::Host,
            );
            let tree = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
            // Both moved back alike: the step baseline is the clocks' own.
            let (wall, boot) = h.sample_together();
            let r = wall / 1_000_000 % 1000;
            let at0 = (wall - wall % 1_000_000 - r * 1_000_000, boot - r);
            let b = Self {
                h,
                shift,
                step_ms: std::cell::Cell::new(0),
                at0,
                tree,
            };
            assert_eq!(b.read(0, Some(0)), RtcState::Valid);
            b
        }

        /// Steps the wall clock by `ms` from where it stands.
        fn step(&self, ms: i64) {
            self.step_ms.set(self.step_ms.get() + ms);
            self.shift.set_ms(self.step_ms.get());
        }

        /// The wall clock (stepped) and the boot clock `t_ms` after the vouch.
        fn at(&self, t_ms: u64) -> (u64, u64) {
            let wall = (self.at0.0 + t_ms * 1_000_000)
                .saturating_add_signed(self.step_ms.get() * 1_000_000);
            (wall, self.at0.1 + t_ms)
        }

        /// The RTC read `t_ms` after the vouch, `ppm` off the system clock as it ran
        /// unstepped, or refusing.
        fn read(&self, t_ms: u64, ppm: Option<i64>) -> RtcState {
            let at = self.at(t_ms);
            let wall0 = self.at0.0 / 1_000_000;
            let rtc = ppm.map(|ppm| {
                let drift = i64::try_from(t_ms).unwrap_or(0) * ppm / 1_000_000;
                (wall0 + t_ms).saturating_add_signed(drift)
            });
            rtc_at(self.tree.path(), rtc);
            self.h.take_rtc(read_tree(self.tree.path(), at.0), at)
        }
    }

    #[test]
    fn the_bound_widens_by_two_crystals_drift() {
        assert_eq!(agree_bound_ms(0), 2000);
        assert_eq!(agree_bound_ms(HOUR_MS), 2360);
        assert_eq!(agree_bound_ms(24 * HOUR_MS), 2000 + 8640);
    }

    /// 40 ppm apart, either way, for a day (3.5 s): the RTC still vouches, read every ten
    /// minutes, and the rows rest on it.
    #[test]
    fn a_day_of_drift_between_two_crystals_keeps_the_trust() {
        for ppm in [40, -40] {
            let b = Boot::new();
            for k in 0..=144 {
                let t = k * 600_000;
                assert_eq!(b.read(t, Some(ppm)), RtcState::Valid, "{ppm} ppm at {k}");
                assert_eq!(b.h.trust(), ClockTrust::Rtc);
                assert_eq!(b.h.clock(), LogClock::NOT_CORRECTED_AGREES);
            }
            // The last reading, 3.5 s apart, is beyond what a fresh comparison accepts.
            assert_ne!(
                RtcReading::Time { by_ms: 3500 }.within(crate::rtc::AGREE_MS),
                RtcState::Valid
            );
        }
    }

    /// A 3 s step ends the vouch at once (the rows see it before the RTC is read again),
    /// and the RTC, 3 s and some drift off the stepped clock, does not vouch again.
    #[test]
    fn a_step_of_3_s_loses_the_trust() {
        let b = Boot::new();
        assert_eq!(b.read(12 * HOUR_MS, Some(40)), RtcState::Valid);
        b.step(-3200);
        assert_eq!(b.h.trust(), ClockTrust::Unknown);
        assert_eq!(b.h.clock(), LogClock::NOT_CORRECTED);
        // 1.7 s of drift, and the RTC's second under way: 4.7 s.
        assert_eq!(
            b.read(12 * HOUR_MS, Some(40)),
            RtcState::Disagrees { by_s: 5 }
        );
        assert_eq!(
            b.read(13 * HOUR_MS, Some(40)),
            RtcState::Disagrees { by_s: 5 }
        );
        assert_eq!(b.h.trust(), ClockTrust::Unknown);
    }

    /// An RTC that stops (or jumps) is caught at the next reading: it parts from the clock
    /// faster than two crystals drift.
    #[test]
    fn a_stopped_rtc_ends_the_vouch() {
        let b = Boot::new();
        assert_eq!(b.read(HOUR_MS, Some(40)), RtcState::Valid);
        // Stopped at the hour, read 10 s later: 9.5 s behind, 2 s allowed.
        let at = b.at(HOUR_MS + 10_000);
        rtc_at(b.tree.path(), Some(b.at0.0 / 1_000_000 + HOUR_MS));
        assert_eq!(
            b.h.take_rtc(read_tree(b.tree.path(), at.0), at),
            RtcState::Disagrees { by_s: -10 }
        );
        assert_eq!(b.h.trust(), ClockTrust::Unknown);
        // Running again, still as far off: no vouch covers it.
        let at = b.at(HOUR_MS + 70_000);
        rtc_at(b.tree.path(), Some(b.at0.0 / 1_000_000 + HOUR_MS + 60_000));
        assert_eq!(
            b.h.take_rtc(read_tree(b.tree.path(), at.0), at),
            RtcState::Disagrees { by_s: -10 }
        );
    }

    /// An RTC that turns unreadable mid-boot is published `invalid` and the clock is not
    /// trusted while it is: the published state is what was read. The vouch stays (the
    /// system clock is as continuous as before), so a later reading within the drift since
    /// is `valid` again; a step while it was unreadable ends the vouch as ever.
    #[test]
    fn an_rtc_unreadable_mid_boot_is_invalid_until_it_reads_again() {
        let b = Boot::new();
        assert_eq!(b.read(18 * HOUR_MS, Some(40)), RtcState::Valid);
        assert_eq!(b.read(19 * HOUR_MS, None), RtcState::Invalid);
        assert_eq!(b.h.trust(), ClockTrust::Unknown);
        assert_eq!(b.h.clock(), LogClock::NOT_CORRECTED);
        assert_eq!(
            b.read(20 * HOUR_MS, Some(40)),
            RtcState::Valid,
            "2.9 s apart"
        );
        assert_eq!(b.h.trust(), ClockTrust::Rtc);

        assert_eq!(b.read(21 * HOUR_MS, None), RtcState::Invalid);
        b.step(-5200);
        // 3.2 s of drift, the RTC's second under way, and the step: 8.7 s.
        assert_eq!(
            b.read(22 * HOUR_MS, Some(40)),
            RtcState::Disagrees { by_s: 9 }
        );
        assert_eq!(b.h.trust(), ClockTrust::Unknown);
    }
}
