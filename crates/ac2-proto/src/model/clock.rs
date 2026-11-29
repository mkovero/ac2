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
    /// The host's real-time clock as last read (at start, once a minute, and at the next
    /// clock tick, within 5 s, when the system clock was stepped).
    pub rtc: RtcState,
}

impl Clocks {
    /// What the daemon takes its wall clock's time from ([`ClockTrust::of`]).
    pub fn trust(&self) -> ClockTrust {
        ClockTrust::of(self.system, self.rtc)
    }
}

/// The host's battery-backed real-time clock, as the kernel gives it (Linux:
/// `/sys/class/rtc/rtc*/since_epoch`). Of several, the one the kernel set the system clock
/// from at boot (`hctosys`), else the lowest-numbered: the others (a SoC's volatile RTC set
/// from the system clock) agree with it by construction and vouch for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RtcState {
    /// The host has no RTC.
    Absent,
    /// The RTC gives no time: the kernel refuses to read it (an RTC that lost power says
    /// its time is invalid until set again), or what it gives is not a time.
    Invalid,
    /// The RTC gives a time, but does not vouch for the system clock: further from it than
    /// `valid` allows.
    Disagrees {
        /// The RTC's time minus the system clock's, whole seconds.
        by_s: i64,
    },
    /// The RTC vouches for the system clock: its time was within 2 s of the clock when
    /// compared afresh (at start, after a step), and every reading since, the clock not
    /// stepped meanwhile, is within 2 s plus 100 ppm of the time since that comparison. The
    /// two run on crystals of their own and drift apart; the clock's continuity in between
    /// is held against the boot clock. So this may be some seconds from the system clock
    /// after a long uptime, which is also how far a gap measured on the RTC can be off.
    Valid,
    /// Not read: never on macOS and Windows (the OS keeps its clock itself and says nothing
    /// of an RTC), and on any OS at the start until the first reading, which needs the clocks
    /// read together: a stall at the start puts it off, tried again each second.
    NotRead,
}

/// What the daemon's wall clock is trusted as: the logs' rows, a power cut's gap and the
/// band meter's day and night all rest on it. Not sent: it follows from the system clock's
/// status and the RTC's state as published, since a daemon that sees its clock stepped
/// reads the RTC again before it publishes the clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockTrust {
    /// The OS holds the system clock synchronised, or states nothing (macOS, Windows,
    /// which keep it by network time without saying so).
    Synced,
    /// Unsynchronised, but the RTC vouches for it ([`RtcState::Valid`]): a host that was off
    /// keeps the time across the cut, so the cut's gap is known.
    Rtc,
    /// Neither: the time of day and the length of a power cut's gap are not known.
    Unknown,
}

impl ClockTrust {
    /// The trust for the system clock's status and the RTC's state. A synchronised clock
    /// needs nothing else; one the OS states nothing about is a desktop's, kept by network
    /// time without saying so; an unsynchronised one is as good as an RTC that agrees with
    /// it.
    pub fn of(system: SystemClock, rtc: RtcState) -> Self {
        match system {
            SystemClock::Synced { .. } | SystemClock::NotStated => Self::Synced,
            SystemClock::Unsynced { .. } if rtc == RtcState::Valid => Self::Rtc,
            SystemClock::Unsynced { .. } => Self::Unknown,
        }
    }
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
        }
    }
}
