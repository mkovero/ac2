//! A daemon started again on the same boot, the clocks injected: the wall clock shifted,
//! the boot clock's moments stated, the RTC following the wall clock at a stated rate.

use super::*;
use crate::config::{LocalClock, WallClockSource, WallShift};
use crate::rtc::FollowingRtc;
use ac2_proto::model::{ClockTrust, RtcState, SystemClock};

const HOUR_MS: u64 = 3_600_000;

/// A meter's host on one boot: its runtime directory, its wall clock's step, and the
/// moment of the first vouch, the wall clock on a whole second there so the RTC's whole
/// seconds read alike on every run.
struct Host {
    run: tempfile::TempDir,
    step_ms: std::cell::Cell<i64>,
    at0: (u64, u64),
}

impl Host {
    fn new() -> Self {
        let (wall, boot) = loop {
            if let Some(at) =
                super::super::together::together(crate::util::wall_ns, super::super::boot_ms)
            {
                break at;
            }
        };
        let r = wall / 1_000_000 % 1000;
        Self {
            run: tempfile::tempdir().unwrap_or_else(|e| panic!("{e}")),
            step_ms: std::cell::Cell::new(0),
            at0: (wall - wall % 1_000_000 - r * 1_000_000, boot - r),
        }
    }

    fn file(&self) -> PathBuf {
        self.run.path().join(FILE)
    }

    /// A daemon started on boot `boot`, keeping its vouch in the runtime directory.
    fn daemon(&self, boot: &str) -> HostClock {
        HostClock::new(
            SystemClock::Unsynced { maxerror_us: 1 },
            WallClockSource::Shifted(WallShift::new(0)),
            boot.into(),
            LocalClock::Host,
        )
        .keeping_vouch(Some(self.file()))
    }

    /// The wall clock (stepped) and the boot clock `t_ms` after the first vouch.
    fn at(&self, t_ms: u64) -> (u64, u64) {
        let wall =
            (self.at0.0 + t_ms * 1_000_000).saturating_add_signed(self.step_ms.get() * 1_000_000);
        (wall, self.at0.1 + t_ms)
    }

    /// `h` reads `rtc` `t_ms` after the first vouch.
    fn read(&self, h: &HostClock, rtc: &FollowingRtc, t_ms: u64) -> RtcState {
        let at = self.at(t_ms);
        h.take_rtc(rtc.read(at.0), at)
    }

    /// A first daemon on boot `boot` whose RTC, running `ppm` fast, vouches at once.
    fn vouched(&self, boot: &str, ppm: i64) -> FollowingRtc {
        let rtc = FollowingRtc::new(0, ppm);
        let h = self.daemon(boot);
        assert!(!h.inherit(self.at(0)));
        assert_eq!(self.read(&h, &rtc, 0), RtcState::Valid);
        assert!(self.file().exists());
        rtc
    }
}

/// 20 h at 40 ppm: 2.9 s apart, beyond a fresh comparison, within the drift since the
/// vouch an earlier daemon made on this boot.
#[test]
fn a_daemon_started_again_on_the_boot_keeps_the_vouch_and_its_drift() {
    let host = Host::new();
    let rtc = host.vouched("boot", 40);
    let t = 20 * HOUR_MS;

    let fresh = HostClock::new(
        SystemClock::Unsynced { maxerror_us: 1 },
        WallClockSource::Shifted(WallShift::new(0)),
        "boot".into(),
        LocalClock::Host,
    );
    assert_ne!(host.read(&fresh, &rtc, t), RtcState::Valid);

    let again = host.daemon("boot");
    assert!(again.inherit(host.at(t)));
    assert_eq!(host.read(&again, &rtc, t), RtcState::Valid);
    assert_eq!(again.trust(), ClockTrust::Rtc);
    // Its trust is held against the boot clock as the first daemon's was.
    host.step_ms.set(-3200);
    assert!(!again.vouched(host.at(t + 1000)));
}

/// The clock stepped 3 s while no daemon ran: the kept vouch no longer covers it, and the
/// RTC, left where it was, does not vouch afresh.
#[test]
fn a_step_while_no_daemon_ran_ends_the_kept_vouch() {
    let host = Host::new();
    let rtc = host.vouched("boot", 0);
    host.step_ms.set(3000);
    rtc.set(-3000, 0);
    let again = host.daemon("boot");
    assert!(!again.inherit(host.at(HOUR_MS)));
    assert!(!again.holds_vouch());
    assert!(
        !host.file().exists(),
        "the vouch the step ended is removed at once"
    );
    // The clock set back near where it was: the ended vouch is not there to take over.
    host.step_ms.set(0);
    assert!(!host.daemon("boot").inherit(host.at(HOUR_MS)));
    assert_ne!(host.read(&again, &rtc, HOUR_MS), RtcState::Valid);
    assert_eq!(again.trust(), ClockTrust::Unknown);
    assert!(!host.file().exists(), "the ended vouch is not kept");
}

/// A vouch kept on another boot: the boot clock it was held against started again.
#[test]
fn a_vouch_of_another_boot_is_not_taken_over() {
    let host = Host::new();
    host.vouched("boot-a", 0);
    assert!(!host.daemon("boot-b").inherit(host.at(HOUR_MS)));
}

/// Whatever the file holds that is no vouch of this version is no vouch: the RTC is
/// compared afresh and vouches anew.
#[test]
fn a_damaged_or_foreign_file_is_ignored() {
    let host = Host::new();
    host.vouched("boot", 0);
    let good = std::fs::read_to_string(host.file()).unwrap_or_else(|e| panic!("{e}"));
    let kept: Kept = serde_json::from_str(&good).unwrap_or_else(|e| panic!("{e}"));
    let future = Kept {
        vouched_ms: host.at(2 * HOUR_MS).1,
        boot_id: kept.boot_id.clone(),
        ..kept
    };
    let bad = [
        "garbage".to_owned(),
        String::new(),
        good.replace("\"version\":1", "\"version\":2"),
        good.replace('}', ",\"more\":1}"),
        good.replace("\"offset_ms\"", "\"offset\""),
        serde_json::to_string(&future).unwrap_or_else(|e| panic!("{e}")),
        "x".repeat(10_000),
    ];
    for text in bad {
        std::fs::write(host.file(), &text).unwrap_or_else(|e| panic!("{e}"));
        let h = host.daemon("boot");
        assert!(!h.inherit(host.at(HOUR_MS)), "{text:.60}");
        let rtc = FollowingRtc::new(0, 0);
        assert_eq!(host.read(&h, &rtc, HOUR_MS), RtcState::Valid);
        assert_eq!(h.trust(), ClockTrust::Rtc);
    }
    // No file, or none readable: nothing to take over.
    std::fs::remove_file(host.file()).unwrap_or_else(|e| panic!("{e}"));
    assert!(!host.daemon("boot").inherit(host.at(HOUR_MS)));
    std::fs::create_dir(host.file()).unwrap_or_else(|e| panic!("{e}"));
    assert!(!host.daemon("boot").inherit(host.at(HOUR_MS)));
}

/// A vouch that ends (the RTC parts from the clock, or the clock is stepped) is not left
/// for a daemon started again.
#[test]
fn an_ended_vouch_is_not_kept() {
    let host = Host::new();
    let rtc = host.vouched("boot", 0);
    let h = host.daemon("boot");
    assert!(h.inherit(host.at(HOUR_MS)));
    rtc.set(-10_000, 0);
    assert_ne!(host.read(&h, &rtc, HOUR_MS), RtcState::Valid);
    assert!(!host.file().exists());

    let rtc = host.vouched("boot", 0);
    let h = host.daemon("boot");
    assert!(h.inherit(host.at(HOUR_MS)));
    assert_eq!(host.read(&h, &rtc, HOUR_MS), RtcState::Valid);
    host.step_ms.set(5000);
    assert!(!h.vouched(host.at(HOUR_MS + 1000)));
    // Seen on a meter's thread: the file is the control thread's to remove.
    assert!(host.file().exists());
    h.drop_vouch_if_stepped();
    assert!(!host.file().exists());
}

/// A boot clock that runs `stall_ms` between any two of its reads, from `at`'s.
fn stalled_boot(at: (u64, u64), stall_ms: u64) -> impl FnMut() -> u64 {
    let mut boot = at.1;
    move || {
        boot += stall_ms;
        boot
    }
}

/// A stall between the boot clock's reads at every try: the sample is none, and neither
/// the step check nor the RTC judges by it. The vouch stands for the next sample to decide.
#[test]
fn a_sample_stalled_at_every_try_is_skipped() {
    let host = Host::new();
    let rtc = host.vouched("boot", 0);
    let h = host.daemon("boot");
    assert!(h.inherit(host.at(HOUR_MS)));
    assert_eq!(host.read(&h, &rtc, HOUR_MS), RtcState::Valid);

    let at = host.at(HOUR_MS + 1000);
    let stalled = super::super::together::together(|| at.0, stalled_boot(at, 3000));
    assert_eq!(stalled, None);
    assert!(h.covers(stalled));
    assert_eq!(
        h.read_rtc(stalled, |_| panic!("no RTC read on a stalled sample")),
        None
    );
    h.drop_vouch_if_stepped();
    assert!(!h.stepped());
    assert!(h.holds_vouch());
    assert!(host.file().exists());
    // The next sample, read together, decides: no step.
    let clean = super::super::together::together(|| at.0, stalled_boot(at, 0));
    assert!(h.covers(clean));
    assert_eq!(h.read_rtc(clean, |w| rtc.read(w)), Some(RtcState::Valid));
}

/// A real step, the clocks read together: still seen, the vouch ended.
#[test]
fn a_step_read_together_is_still_seen() {
    let host = Host::new();
    let rtc = host.vouched("boot", 0);
    let h = host.daemon("boot");
    assert!(h.inherit(host.at(HOUR_MS)));
    host.step_ms.set(3000);
    rtc.set(-3000, 0);
    let at = host.at(HOUR_MS + 1000);
    let clean = super::super::together::together(|| at.0, stalled_boot(at, 1));
    assert!(clean.is_some());
    assert!(!h.covers(clean));
    assert!(h.stepped());
    h.drop_vouch_if_stepped();
    assert!(!host.file().exists());
    assert_ne!(h.read_rtc(clean, |w| rtc.read(w)), Some(RtcState::Valid));
    assert!(!h.holds_vouch());
}

/// Offsets at the ends of `i64`, stored or read: refused, never an overflow.
#[test]
fn extreme_offsets_are_refused_without_overflow() {
    let host = Host::new();
    let at = host.at(HOUR_MS);
    for offset_ms in [i64::MIN, i64::MAX] {
        let kept = Kept {
            version: VERSION,
            boot_id: "boot".into(),
            offset_ms,
            vouched_ms: 0,
        };
        let text = serde_json::to_string(&kept).unwrap_or_else(|e| panic!("{e}"));
        for at in [at, (0, at.1), (u64::MAX, 0)] {
            std::fs::write(host.file(), &text).unwrap_or_else(|e| panic!("{e}"));
            let h = host.daemon("boot");
            assert!(!h.inherit(at), "{offset_ms} at {at:?}");
            // Held in memory as if taken over: the step check refuses it too.
            h.offset_ms.store(offset_ms, Ordering::SeqCst);
            h.vouched_ms.store(0, Ordering::SeqCst);
            assert!(!h.vouched(at), "{offset_ms} at {at:?}");
        }
    }
}
