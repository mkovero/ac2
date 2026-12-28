//! SPL log: Leq window and peak states, alarms, log rows and pages, history.

use serde::{Deserialize, Serialize};

use super::{LeqJudgement, LeqWindow, LevelScale, PeakQuantity, PositionCorrection, Weighting};
use crate::units::{Db, DbSpl, Dbfs, Hz, MeasId, Seconds, WallNs};

/// The per-second log of an SPL meter and the state of its Leq windows
/// (`docs/design/leq.md`). Changes only when a window's judgement changes, the windows
/// change or the log starts; values arrive in `leq` frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplLog {
    /// SPL measurement.
    pub meas: MeasId,
    /// Wall time of the oldest second held; `None` before the first.
    pub started_at: Option<WallNs>,
    /// Each configured window's state, in configuration order.
    pub windows: Vec<LeqWindowState>,
    /// The peak limits' states.
    pub peaks: PeakStates,
    /// Over and recovered events, oldest first (the newest [`SplLog::MAX_ALARMS`]).
    pub alarms: Vec<LeqAlarm>,
}

/// State of a peak limit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqPeakState {
    /// Current judgement (`no_limit` without a limit).
    pub judgement: LeqJudgement,
    /// When the judgement began.
    pub since: WallNs,
}

/// The states of an SPL meter's peak limits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeakStates {
    /// LCpeak.
    pub lcpeak: LeqPeakState,
    /// LAFmax.
    pub lafmax: LeqPeakState,
}

impl PeakStates {
    /// The state of `q`.
    pub fn get(&self, q: PeakQuantity) -> LeqPeakState {
        match q {
            PeakQuantity::LcPeak => self.lcpeak,
            PeakQuantity::LafMax => self.lafmax,
        }
    }

    /// The state of `q`, to change.
    pub fn get_mut(&mut self, q: PeakQuantity) -> &mut LeqPeakState {
        match q {
            PeakQuantity::LcPeak => &mut self.lcpeak,
            PeakQuantity::LafMax => &mut self.lafmax,
        }
    }
}

impl SplLog {
    /// Alarms kept.
    pub const MAX_ALARMS: usize = 100;
}

/// State of one Leq window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqWindowState {
    /// Window length.
    pub duration: Seconds,
    /// Window weighting.
    pub weighting: Weighting,
    /// Current judgement.
    pub judgement: LeqJudgement,
    /// When the judgement began.
    pub since: WallNs,
}

/// What happened to a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeqAlarmKind {
    /// The window went over its limit.
    Over,
    /// The window came back to or below its limit.
    Recovered,
}

/// What an alarm is about.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AlarmSubject {
    /// A rolling Leq window.
    Window {
        /// Window length.
        duration: Seconds,
        /// Window weighting.
        weighting: Weighting,
    },
    /// A peak limit.
    Peak {
        /// LCpeak or LAFmax.
        quantity: PeakQuantity,
    },
    /// A 1/3-octave band of a band window of the band meter (its limit at the mic).
    Band {
        /// Window length.
        duration: Seconds,
        /// Window weighting.
        weighting: Weighting,
        /// Nominal centre.
        nominal: Hz,
    },
    /// The band meter's predicted LAeq window at the transfer's place.
    Predicted,
}

impl AlarmSubject {
    /// A window's length; `None` for a peak limit.
    pub fn duration(&self) -> Option<Seconds> {
        match self {
            AlarmSubject::Window { duration, .. } => Some(*duration),
            AlarmSubject::Peak { .. } | AlarmSubject::Band { .. } | AlarmSubject::Predicted => None,
        }
    }
}

/// A window or a peak limit going over its limit, or recovering.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeqAlarm {
    /// When (wall time of the end of the second that decided it).
    pub at: WallNs,
    /// The window or the peak limit.
    pub subject: AlarmSubject,
    /// Over or recovered.
    pub kind: LeqAlarmKind,
    /// The level judged then (a window's Leq, a peak limit's highest second within its
    /// hold), with `position` added.
    pub level: DbSpl,
    /// Its limit.
    pub limit: DbSpl,
    /// The measuring-position correction included in `level` (dB), if any.
    pub position: Option<Db>,
}

/// What the system time of a log row rested on when it was stamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSystemTime {
    /// The kernel said the system time was being corrected (its unsynchronised flag clear
    /// and its stated maximum error within bound).
    Corrected,
    /// The kernel said the system time was not being corrected.
    NotCorrected,
    /// Stamped while not corrected, then counted back on the boot clock from the point
    /// where the time became corrected in the same run.
    CountedBack,
    /// The OS states nothing about its system time (macOS, Windows, a failed `adjtimex`).
    NotStated,
}

/// Whether the board's battery-backed clock (the RTC) agreed with the system time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogBoardClock {
    /// The RTC vouched for the system time ([`RtcState::Valid`](super::RtcState::Valid),
    /// the clock not stepped since): what ties the time to a later boot whose clock the
    /// kernel set from that RTC.
    Agrees,
    /// No RTC, none with a valid time, one off by more than 2 s, or not read on this OS.
    None,
}

/// What the wall time of a log row rests on (`docs/design/protocol-next.md` §7): an
/// annotation, never the row's key. Of the eight pairs of its two parts two cannot be
/// stamped — a time counted back rests on the corrected time it was counted from alone, and
/// a time the OS states nothing about is never held against the RTC — and the type refuses
/// them ([`Self::new`]), on the wire and in a log file alike: read as any other pair they
/// would put a stamp on a time base it never rested on, and a gap across a reboot measured
/// from it would be taken as known when it is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "LogClockParts", into = "LogClockParts")]
pub struct LogClock {
    system_time: LogSystemTime,
    board_clock: LogBoardClock,
}

/// [`LogClock`] as it goes on the wire, checked on the way in.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogClockParts {
    system_time: LogSystemTime,
    board_clock: LogBoardClock,
}

impl From<LogClock> for LogClockParts {
    fn from(c: LogClock) -> Self {
        Self {
            system_time: c.system_time,
            board_clock: c.board_clock,
        }
    }
}

impl TryFrom<LogClockParts> for LogClock {
    type Error = UnstampableLogClock;
    fn try_from(p: LogClockParts) -> Result<Self, Self::Error> {
        Self::new(p.system_time, p.board_clock)
    }
}

/// A pair of [`LogClock`] parts no row is stamped with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a {0:?} system time is never stamped with the board clock agreeing")]
pub struct UnstampableLogClock(pub LogSystemTime);

impl LogClock {
    /// Corrected, the RTC not seen to agree.
    pub const CORRECTED: Self = Self::of(LogSystemTime::Corrected, LogBoardClock::None);
    /// Corrected, and the RTC vouched for it: the time rests on both.
    pub const CORRECTED_AGREES: Self = Self::of(LogSystemTime::Corrected, LogBoardClock::Agrees);
    /// Not corrected, and no RTC vouched for it.
    pub const NOT_CORRECTED: Self = Self::of(LogSystemTime::NotCorrected, LogBoardClock::None);
    /// Not corrected, but the RTC vouched for it and it was not stepped since
    /// ([`ClockTrust::Rtc`](super::ClockTrust::Rtc)).
    pub const NOT_CORRECTED_AGREES: Self =
        Self::of(LogSystemTime::NotCorrected, LogBoardClock::Agrees);
    /// Counted back from a corrected time.
    pub const COUNTED_BACK: Self = Self::of(LogSystemTime::CountedBack, LogBoardClock::None);
    /// The OS states nothing.
    pub const NOT_STATED: Self = Self::of(LogSystemTime::NotStated, LogBoardClock::None);

    const fn of(system_time: LogSystemTime, board_clock: LogBoardClock) -> Self {
        Self {
            system_time,
            board_clock,
        }
    }

    /// The clock of its two parts; `Err` for the two pairs no row is stamped with.
    pub fn new(
        system_time: LogSystemTime,
        board_clock: LogBoardClock,
    ) -> Result<Self, UnstampableLogClock> {
        match (system_time, board_clock) {
            (LogSystemTime::CountedBack | LogSystemTime::NotStated, LogBoardClock::Agrees) => {
                Err(UnstampableLogClock(system_time))
            }
            _ => Ok(Self::of(system_time, board_clock)),
        }
    }

    /// What the system time rested on.
    pub fn system_time(self) -> LogSystemTime {
        self.system_time
    }

    /// Whether the RTC agreed.
    pub fn board_clock(self) -> LogBoardClock {
        self.board_clock
    }

    /// The time bases a wall time stamped so rests on: (the corrected clock, the RTC).
    /// A desktop OS that states nothing keeps its clock by network time; a counted-back
    /// time is counted from a corrected one.
    fn bases(self) -> (bool, bool) {
        let corrected = match self.system_time {
            LogSystemTime::Corrected | LogSystemTime::CountedBack | LogSystemTime::NotStated => {
                true
            }
            LogSystemTime::NotCorrected => false,
        };
        (corrected, self.board_clock == LogBoardClock::Agrees)
    }

    /// Whether the distance between a wall time stamped under `self` and one stamped under
    /// `later` (across a reboot, where no boot clock spans both) is known: both rest on one
    /// time base. Two clocks on different bases (a corrected one, an RTC never seen to
    /// agree with it) can be apart by any amount, and a gap measured across them could
    /// leave seconds in the windows that are not in them. On the later side the RTC counts
    /// only alone ([`Self::NOT_CORRECTED_AGREES`]): a boot corrected before the first row may
    /// have stepped its clock and had the kernel write it to the RTC, so a later corrected
    /// time the RTC agrees with rests on the correction alone, not on the RTC that kept the
    /// time across the cut.
    pub fn spans_to(self, later: Self) -> bool {
        let (a_sync, a_rtc) = self.bases();
        let (b_sync, _) = later.bases();
        (a_sync && b_sync) || (a_rtc && later == Self::NOT_CORRECTED_AGREES)
    }

    /// The clock in the words shown to the operator: what the system time rested on, and
    /// the board clock only when it agreed.
    pub fn words(self) -> String {
        let time = match self.system_time {
            LogSystemTime::Corrected => "system time corrected",
            LogSystemTime::NotCorrected => "system time not corrected",
            LogSystemTime::CountedBack => "time counted back from a corrected clock",
            LogSystemTime::NotStated => "system time not stated by this OS",
        };
        match self.board_clock {
            LogBoardClock::Agrees => format!("{time}, board clock agrees"),
            LogBoardClock::None => time.to_owned(),
        }
    }

    /// The six clocks a row can be stamped with.
    pub const ALL: [Self; 6] = [
        Self::CORRECTED,
        Self::CORRECTED_AGREES,
        Self::NOT_CORRECTED,
        Self::NOT_CORRECTED_AGREES,
        Self::COUNTED_BACK,
        Self::NOT_STATED,
    ];
}

/// How the seconds between a run's first row and the row before it are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogGap {
    /// Measured on the boot clock or a trusted wall clock: the index counts them.
    Known,
    /// Not known (a reboot with an untrusted clock, a lost high-water mark): the index
    /// moves on by one and no window spans it.
    Unknown,
}

/// One second of an SPL meter's log.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplLogRow {
    /// The row's key: an index into the log that only rises; within a run it advances by
    /// the seconds the audio clock counted.
    pub second: u64,
    /// The run (one stretch of the meter on one open stream) the row is of, rising.
    pub run: u32,
    /// Wall time of the second's first sample, as read (an annotation).
    pub start: WallNs,
    /// What `start` rests on.
    pub clock: LogClock,
    /// On a run's first row, how the distance to the row before is known; `None` on the
    /// others.
    pub gap: Option<LogGap>,
    /// Time measured within the second (< 1 s next to a capture gap).
    pub measured: Seconds,
    /// LAeq over the measured time.
    pub laeq: Dbfs,
    /// LCeq over the measured time.
    pub lceq: Dbfs,
    /// LZeq over the measured time.
    pub lzeq: Dbfs,
    /// Highest C-weighted peak of the second.
    pub lcpeak: Dbfs,
    /// Highest A-weighted Fast level of the second.
    pub lafmax: Dbfs,
    /// Sensitivity in force (dB SPL of 0 dBFS); `None` uncalibrated.
    pub sensitivity: Option<Db>,
    /// Measuring-position correction in force: not in the levels (a row is what was
    /// measured); `None` without one or uncalibrated.
    pub position: Option<PositionCorrection>,
}

/// Which of an SPL meter's logs `spl.log_get` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplLogWhich {
    /// The log the meter is writing.
    Current,
    /// The log `spl.log_new` ended last (kept in memory until the next one).
    Previous,
}

/// The mic curve every row of an SPL meter's log was measured with: the rows' levels have it
/// in them, so a sum over rows of two is a level of neither.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogCurve {
    /// Not known: a log no meter has logged into, or one read back from a file that does
    /// not say.
    #[default]
    NotRecorded,
    /// None was in force.
    None,
    /// A curve was.
    Applied {
        /// Its label among the mic's curves when the log started.
        label: String,
        /// What the curve corrected, 16 lowercase hex digits: equal for the same correction
        /// under any label, all zeros for one that is 0 dB everywhere.
        fingerprint: String,
    },
}

/// Rows of an SPL meter's log (`spl.log_get`). Rows are numbered from the first second the
/// meter logged; the oldest are dropped after [`SplLogPage::RETAINED_ROWS`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplLogPage {
    /// SPL measurement.
    pub meas: MeasId,
    /// When the log started: a log whose rows may differ from what a client cached (a new
    /// log, a high-water mark lost) starts anew with a new one, and a downloader that sees
    /// it change mid-download starts over.
    pub started_at: WallNs,
    /// The mic curve its rows were measured with.
    pub curve: LogCurve,
    /// Number of the first row returned.
    pub from: u64,
    /// Rows logged so far (one past the newest row's number).
    pub total: u64,
    /// The rows.
    pub rows: Vec<SplLogRow>,
}

impl SplLogPage {
    /// Rows a meter keeps: 48 h.
    pub const RETAINED_ROWS: usize = 48 * 3600;
    /// Most rows one reply carries: a row with every field and its clock's two parts named
    /// is about 245 bytes, so 16 000 of them stay under the 4 MiB ctrl limit with room.
    pub const MAX_ROWS: u32 = 16_000;
}

/// Which seconds of an SPL meter's log `spl.history_get` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistorySpan {
    /// The newest `seconds` (at most [`SplHistory::MAX_POINTS`], else refused), a point a
    /// second.
    Newest {
        /// Seconds wanted.
        seconds: u32,
    },
    /// The seconds whose index lies in `from ..= to`, anywhere in the log, a point per
    /// `step_s` seconds: buckets of the whole multiples of `step_s` on the index
    /// (`second / step_s`), each window's highest Leq in the bucket and over when it was
    /// over in any second of it (a limit is about the worst moment). At most
    /// [`SplHistory::MAX_POINTS`] buckets, else refused.
    Range {
        /// First second index (inclusive).
        from: u64,
        /// Last second index (inclusive).
        to: u64,
        /// Seconds per point, ≥ 1 (1: each second as the frames carried it).
        step_s: u32,
    },
}

/// Each Leq window of an SPL meter second by second (or bucket by bucket), as its `leq`
/// frames carried them (`spl.history_get`): what a client that was not connected missed, or
/// any span of the log looked back at, computed by the daemon from the meter's current log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplHistory {
    /// SPL measurement.
    pub meas: MeasId,
    /// The windows the series are of: the meter's, in configuration order.
    pub windows: Vec<LeqWindow>,
    /// Unit of `leq`: the meter's as of the newest second returned (the series start after
    /// the last change of unit).
    pub scale: LevelScale,
    /// Seconds per point: 1, or the `step_s` of a [`HistorySpan::Range`].
    pub step_s: u32,
    /// Index of the oldest second the log holds; `None` for an empty log.
    pub first_second: Option<u64>,
    /// Index of the newest second the log holds; `None` for an empty log.
    pub last_second: Option<u64>,
    /// Wall start of the oldest second held, as logged (an annotation of `first_second`).
    pub log_start: Option<WallNs>,
    /// Wall end of the newest second held, as logged (an annotation of `last_second`).
    pub log_until: Option<WallNs>,
    /// Index of each second (of each bucket's last row, with `step_s` > 1), oldest first.
    /// A second without a row (nothing measured) has none, as no frame was sent for it; a
    /// bucket without any row neither.
    pub second: Vec<u64>,
    /// Wall end of each point's second, as logged (an annotation beside `second`).
    pub at: Vec<WallNs>,
    /// Per window (as `windows`), its Leq at each point of `at` in `scale` (the highest in
    /// the bucket); NaN when nothing was measured in the window.
    pub leq: Vec<Vec<f32>>,
    /// Per window, whether it was over its limit at each point of `at` (in any second of
    /// the bucket).
    pub over: Vec<Vec<bool>>,
}

impl SplHistory {
    /// Most points a reply carries, either span: 4 h a second at a time, which with every
    /// window a meter may have still fits one ctrl message.
    pub const MAX_POINTS: u32 = 4 * 3600;
}

#[cfg(test)]
#[path = "spl_clock_tests.rs"]
mod clock_tests;
