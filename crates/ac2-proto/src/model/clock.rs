//! What a daemon can say about its clocks (`docs/design/multi-rig.md` §4): what it measures
//! and what the OS states, never anything inferred from them.

use serde::{Deserialize, Serialize};

use super::{DeviceId, StampMap};
use crate::units::Seconds;

/// The host's clocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clocks {
    /// The system clock, as the OS states it.
    pub system: SystemClock,
    /// The capture device's sample clock (every measurement is timed on it); `None` while
    /// no audio I/O is open.
    pub capture: Option<DeviceClock>,
    /// The capture stream's stamp clock on the system clock, refitted with the capture
    /// clock's reading; `None` while no stream whose stamp clock can be read beside the
    /// system clock is open.
    pub stamp_map: Option<StampMap>,
    /// The host's real-time clock as last read (at start and once a minute).
    pub rtc: RtcState,
    /// What the daemon takes its wall clock's time from: the logs' rows, a restart's gap and
    /// the band meter's day and night all rest on it.
    pub trust: ClockTrust,
}

/// The host's battery-backed real-time clock, as the kernel gives it (Linux:
/// `/sys/class/rtc/rtc*/since_epoch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RtcState {
    /// The host has no RTC.
    Absent,
    /// No RTC gives a time: the kernel refuses to read it (an RTC that lost power says its
    /// time is invalid until set again), or what it gives is not a time.
    Invalid,
    /// An RTC gives a time, but none within 2 s of the system clock.
    Disagrees {
        /// The RTC's time minus the system clock's, whole seconds (the first RTC's).
        by_s: i64,
    },
    /// An RTC gives a time within 2 s of the system clock.
    Valid,
    /// Not read on this OS (macOS, Windows: the OS keeps its clock itself and says nothing
    /// of an RTC).
    NotRead,
}

/// What the daemon's wall clock is trusted as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockTrust {
    /// The OS holds the system clock synchronised, or states nothing (macOS, Windows,
    /// which keep it by network time without saying so).
    Synced,
    /// Unsynchronised, but an RTC agrees with it and the clock has not been stepped since:
    /// a host that was off keeps the time across the cut, so a restart's gap is known.
    Rtc,
    /// Neither: the time of day and the length of a restart's gap are not known.
    Unknown,
}

/// The host's time zone as the OS gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZone {
    /// IANA name (`Europe/Helsinki`); `None` when the OS gives only an offset (a POSIX
    /// `TZ` rule).
    pub name: Option<String>,
    /// Offset from UTC in force now, s east.
    pub utc_offset_s: i32,
}

impl Default for TimeZone {
    fn default() -> Self {
        Self::UTC
    }
}

impl TimeZone {
    /// UTC with no name: what a daemon states before it read its host's zone.
    pub const UTC: Self = Self {
        name: None,
        utc_offset_s: 0,
    };

    /// The zone as a log header names it: its IANA name, else its offset `±hh:mm`.
    pub fn label(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => offset_label(self.utc_offset_s),
        }
    }
}

/// `±hh:mm` of an offset east of UTC, s.
pub fn offset_label(east_s: i32) -> String {
    let sign = if east_s < 0 { '-' } else { '+' };
    let a = east_s.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

/// A device's sample clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceClock {
    /// The device.
    pub device: DeviceId,
    /// Its rate.
    pub rate: SampleClock,
}

/// A sample clock's rate, from the host stamps of the captured blocks over the last
/// minute, said against the clock it was measured against.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SampleClock {
    /// Less than a minute of stamps since the audio opened: no figure yet.
    Measuring,
    /// Measured.
    Measured {
        /// Deviation from the nominal rate, ppm; positive = the device runs fast against
        /// `against`.
        ppm: f64,
        /// Audio the fit spans.
        span: Seconds,
        /// The clock the figure is against.
        against: ClockBasis,
    },
    /// The backend stamps blocks by their sample index (a replayed recording): there is no
    /// device clock to measure.
    Synthetic,
}

/// What a sample clock's measured rate is against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockBasis {
    /// The disciplined system clock: the backend's stamp clock was read beside it over the
    /// same minute and its own rate taken out (Linux `CLOCK_MONOTONIC`).
    SystemClock,
    /// The computer's own clock, undisciplined: the backend stamps on a clock it cannot
    /// read beside a disciplined one (macOS host time, the Windows performance counter),
    /// so the figure includes that clock's own error.
    HostCrystal,
}

/// The system clock's status as the OS states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SystemClock {
    /// The kernel holds the clock synchronised (Linux `adjtimex`: `STA_UNSYNC` clear).
    Synced {
        /// The kernel's maximum error estimate, µs: a bound that grows between updates of
        /// the discipline daemon, not the clock's actual offset.
        maxerror_us: u32,
    },
    /// The kernel says the clock is not synchronised (`STA_UNSYNC` set).
    Unsynced {
        /// The kernel's maximum error estimate, µs.
        maxerror_us: u32,
    },
    /// The OS states nothing (macOS, Windows, or the call failed).
    NotStated,
}

impl Default for Clocks {
    fn default() -> Self {
        Self {
            system: SystemClock::NotStated,
            capture: None,
            stamp_map: None,
            rtc: RtcState::NotRead,
            trust: ClockTrust::Synced,
        }
    }
}
