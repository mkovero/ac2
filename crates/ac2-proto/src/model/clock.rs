//! What a daemon can say about its clocks (`docs/design/multi-rig.md` §4): what it measures
//! and what the OS states, never anything inferred from them.

use serde::{Deserialize, Serialize};

use super::{DeviceId, StampMap};
use crate::units::{SampleIndex, Seconds};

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
    /// The open capture stream's own capture stamps watched against its frame count; `None`
    /// while no watched stream is open: none at all, a replay (whose stamps are its index),
    /// or a stream whose backend stamps no capture.
    pub stamp_watch: Option<StampWatch>,
    /// The host's real-time clock as last read (at start, once a minute, and at the next
    /// clock tick, within 5 s, when the system clock was stepped).
    pub rtc: RtcState,
}

/// A stream's capture stamps against its frame count, a second's mean at a time. An audio
/// server can lose whole periods of capture with no gap in the count, and a change of the
/// capture path's delay moves the stamps the same way: from then on every stamp sits the
/// moved time off its line. Past the break bound, held over a few seconds, the move is
/// declared and the stream's time line restarts at it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StampWatch {
    /// How far the stamps scatter about their line.
    pub spread: StampSpread,
    /// A move is told once seconds lie beyond this from the line, ± s: a multiple of the
    /// spread with a floor, so a move smaller than it goes untold.
    pub break_bound: Seconds,
    /// Whether moves are flagged now.
    pub state: StampWatchState,
    /// Moves declared since the stream opened, flagged or not.
    pub moves: u32,
    /// The newest of them; `None` before the first.
    pub last_move: Option<StampMove>,
}

/// How far a stream's capture stamps scatter about their line (latency scatter of the
/// interrupt the stamps are taken at), as the bound a move must exceed is figured from.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StampSpread {
    /// Too few seconds held to measure it: the figure taken meanwhile is the start value, or
    /// what was seen if more.
    NotMeasured {
        /// ± s.
        taken: Seconds,
    },
    /// Measured over the seconds held.
    Measured {
        /// ± s.
        spread: Seconds,
    },
    /// The stamps scatter beyond what latency scatter reaches, as the rule: a move inside
    /// that scatter cannot be told from it, so the spread is held at the ceiling.
    AtCeiling {
        /// The spread held, ± s.
        held: Seconds,
        /// How far the stamps scatter, ± s.
        scatter: Seconds,
    },
}

/// Whether a stream's stamp watch flags its moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StampWatchState {
    /// Moves are flagged as breaks of the stream.
    Watching,
    /// The stream's first seconds, or those after a break the backend flagged: the filter
    /// deriving stamps from interrupt times is still settling on the period, so the stamps
    /// move with no frame lost and no line exists to tell a move against.
    Settling,
    /// The stamps moved so often that each move flagged would break the stream every few
    /// minutes: moves are counted, not flagged, until an hour passes without one or the
    /// stream reopens.
    TooOften {
        /// Moves not flagged since.
        unflagged: u32,
    },
}

/// A move of a stream's capture stamps against its frame count, as declared.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StampMove {
    /// The stream's sample it was declared at, some seconds after it began: the seconds
    /// beyond the bound must agree first.
    pub told_at: SampleIndex,
    pub kind: StampMoveKind,
}

/// What the stamps did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StampMoveKind {
    /// The stamps moved and stayed at the new level.
    Stayed {
        /// The move, s: positive, the stamps later against the count.
        size: Seconds,
        /// Told while the line was still filling: the size is against the few seconds held
        /// before the move, not a full line, and is less sure.
        approximate: bool,
    },
    /// The stamps ran away from the line without settling at a level.
    RanAway {
        /// Their rate against the line before, ppm: positive, the stamps gaining on the count.
        ppm: f64,
    },
}

impl Clocks {
    /// What the daemon takes its wall clock's time from ([`ClockTrust::of`]).
    pub fn trust(&self) -> ClockTrust {
        ClockTrust::of(self.system.correction(), self.rtc)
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
    /// The OS says the system time is corrected, or states nothing (macOS, Windows,
    /// which keep it by network time without saying so).
    Synced,
    /// Not corrected, but the RTC vouches for it ([`RtcState::Valid`]): a host that was off
    /// keeps the time across the cut, so the cut's gap is known.
    Rtc,
    /// Neither: the time of day and the length of a power cut's gap are not known.
    Unknown,
}

impl ClockTrust {
    /// The trust for the system time's correction ([`SystemClock::correction`]) and the
    /// RTC's state. A corrected time needs nothing else; one the OS states nothing about is
    /// a desktop's, kept by network time without saying so; one not corrected is as good as
    /// an RTC that agrees with it.
    pub fn of(system: TimeCorrection, rtc: RtcState) -> Self {
        match system {
            TimeCorrection::Corrected | TimeCorrection::NotStated => Self::Synced,
            TimeCorrection::NotCorrected if rtc == RtcState::Valid => Self::Rtc,
            TimeCorrection::NotCorrected => Self::Unknown,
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

/// Largest maximum error, µs, the kernel may state for a system time still taken as
/// corrected ([`SystemClock::correction`]). A bound is needed besides the unsynchronised
/// flag: when corrections stop arriving the kernel grows its stated error by 500 µs every
/// second, but leaves the flag clear until that error reaches its own 16 s limit, nearly
/// nine hours later; a clear flag alone would keep a drifting time trusted all that while.
///
/// It bounds how stale the last correction is, not the clock's real error: the stated
/// error grows 500 µs each second between corrections whatever the clock does, so the
/// judgement holds for a host corrected at least about every 50 minutes (1.5 s / 500 µs
/// a second), and fails one corrected less often however close its time is. It is a pure
/// function of the kernel's report, so every rig and the app judge a report alike.
pub const MAX_CORRECTED_ERROR_US: u32 = 1_500_000;

/// Whether the system time is being corrected, as far as the OS says
/// ([`SystemClock::correction`]): the one judgement every user of the system time's
/// status takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeCorrection {
    /// Corrected: the unsynchronised flag clear and the stated error within
    /// [`MAX_CORRECTED_ERROR_US`].
    Corrected,
    /// Not corrected: the flag set, or the stated error beyond the bound.
    NotCorrected,
    /// The OS states nothing.
    NotStated,
}

/// Why a system time reads not corrected ([`SystemClock::correction`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotCorrectedWhy {
    /// The kernel's unsynchronised flag is set.
    Unsynchronised,
    /// The flag is clear, but the kernel's stated maximum error is beyond
    /// [`MAX_CORRECTED_ERROR_US`].
    StatedError {
        /// The stated error, s, rounded up to a tenth: it grows 500 µs a second between
        /// corrections, so a tenth changes it every 200 s rather than with every read, and
        /// rounding up never shows it at the bound it is beyond.
        error: Seconds,
    },
}

impl SystemClock {
    /// Why this system time is not corrected; `None` when it is, or nothing is stated.
    pub fn not_corrected_why(self) -> Option<NotCorrectedWhy> {
        match self {
            Self::Unsynced { .. } => Some(NotCorrectedWhy::Unsynchronised),
            Self::Synced { maxerror_us } if maxerror_us > MAX_CORRECTED_ERROR_US => {
                Some(NotCorrectedWhy::StatedError {
                    error: Seconds(f64::from(maxerror_us.div_ceil(100_000)) / 10.0),
                })
            }
            Self::Synced { .. } | Self::NotStated => None,
        }
    }

    /// Whether this system time is being corrected, as far as the kernel says: not when its
    /// unsynchronised flag is set or its stated maximum error exceeds
    /// [`MAX_CORRECTED_ERROR_US`].
    pub fn correction(self) -> TimeCorrection {
        match self {
            Self::Synced { maxerror_us } if maxerror_us <= MAX_CORRECTED_ERROR_US => {
                TimeCorrection::Corrected
            }
            Self::Synced { .. } | Self::Unsynced { .. } => TimeCorrection::NotCorrected,
            Self::NotStated => TimeCorrection::NotStated,
        }
    }
}

impl Default for Clocks {
    fn default() -> Self {
        Self {
            system: SystemClock::NotStated,
            capture: None,
            stamp_map: None,
            stamp_watch: None,
            rtc: RtcState::NotRead,
        }
    }
}
