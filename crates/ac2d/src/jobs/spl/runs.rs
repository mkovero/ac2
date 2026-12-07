//! The SPL job's side of the log's runs (`docs/design/protocol-next.md` §7): which second
//! index each completed second gets, when a run ends because the boot clock ran ahead of
//! the audio clock, and when the clock's becoming synchronised re-stamps a run's rows.

use ac2_proto::model::{LogClock, LogGap};
use ac2_proto::units::MeasId;

use crate::hostclock::{self, SharedHostClock};
use crate::leq_log::LeqLog;
use crate::leq_log::runs::{RunClock, RunStart};

/// How much further than the stream's capture the boot clock may run between two blocks
/// before the run ends there: a suspend or stall of the capture the backend did not report as
/// a discontinuity.
pub(super) const DRIFT_MS: u64 = 2000;

/// A run's second grid: the second starting at `sample` is index `index`.
#[derive(Debug, Clone, Copy)]
struct Base {
    run: u32,
    sample: u64,
    index: u64,
}

/// Where the job's seconds stand in the log.
pub(super) struct RunIndex {
    meas: MeasId,
    host: SharedHostClock,
    /// Samples per second of the meter's grid.
    per: u64,
    base: Option<Base>,
    /// Boot clock (ms) and the stream's capture progress (sample) at the previous block.
    prev: Option<(u64, u64)>,
    /// The clock of the previous second, to see it become synchronised.
    last_clock: LogClock,
    /// A run's start and now's clock, for the journal once the log's lock is let go.
    begun: Option<(RunStart, LogClock)>,
}

/// A completed second's place in the log.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub(super) second: u64,
    pub(super) run: u32,
    pub(super) clock: LogClock,
}

/// Whether a row's clock is the synchronised system clock.
fn synced(c: LogClock) -> bool {
    matches!(c, LogClock::CORRECTED | LogClock::CORRECTED_AGREES)
}

impl RunIndex {
    pub(super) fn new(meas: MeasId, host: SharedHostClock, per: u64) -> Self {
        Self {
            meas,
            last_clock: host.clock(),
            host,
            per,
            base: None,
            prev: None,
            begun: None,
        }
    }

    /// Starts a run in `log`, its grid's second at `sample` (wall `wall` ns) taking the
    /// run's first index, which is returned. Its journal line waits for [`Self::journal`].
    pub(super) fn begin(&mut self, log: &mut LeqLog, sample: u64, wall: u64) -> RunStart {
        let now = RunClock {
            boot_ms: hostclock::boot_ms(),
            boot_id: &self.host.boot_id,
            wall_ns: wall,
            clock: self.host.clock(),
        };
        let s = log.begin_run(&now);
        self.begun = Some((s, now.clock));
        self.base = Some(Base {
            run: s.run,
            sample,
            index: s.first,
        });
        self.last_clock = now.clock;
        s
    }

    /// Journals the run [`Self::begin`] started, if any: called once the log's lock is let
    /// go, since the journal's write can wait on its sink. A run starts at a stream's open, a
    /// new log or a suspend: an event, never per second.
    pub(super) fn journal(&mut self) {
        let Some((s, clock)) = self.begun.take() else {
            return;
        };
        tracing::info!(
            "SPL meter {}: run {} starts at second {} ({}); {}{}",
            self.meas,
            s.run,
            s.first,
            clock.words(),
            s.since,
            if s.gap == LogGap::Unknown {
                ", so no window reaches across it"
            } else {
                ""
            }
        );
    }

    /// A block is metered at boot-clock `boot_ms`, the stream having captured up to sample
    /// `captured` by then: whether the boot clock ran more than [`DRIFT_MS`] further than the
    /// capture since the block before.
    ///
    /// The capture, not this job's own blocks, is the audio clock here. A suspend stops the
    /// capture while the boot clock runs on, which is the time no audio covers. A stalled job
    /// or fan-out stops neither: the capture runs on, and the backlog it leaves (or the
    /// index jump of what the capture ring dropped meanwhile) is still metered after the
    /// stall, so ending the run there would count the stall's time twice.
    pub(super) fn drifted(&mut self, boot_ms: u64, captured: u64, fs: f64) -> bool {
        let prev = self.prev.replace((boot_ms, captured));
        let Some((b0, s0)) = prev else {
            return false;
        };
        let audio_ms = (captured.saturating_sub(s0) as f64 / fs * 1000.0) as u64;
        boot_ms.saturating_sub(b0) > audio_ms + DRIFT_MS
    }

    /// The index of the second starting at `sample` in the open run.
    pub(super) fn index_of(&self, sample: u64) -> u64 {
        self.base.map_or(0, |b| {
            let k = (sample.saturating_sub(b.sample) + self.per / 2) / self.per.max(1);
            b.index + k
        })
    }

    /// The open run.
    pub(super) fn run(&self) -> u32 {
        self.base.map_or(0, |b| b.run)
    }

    /// The second starting at `sample` (wall `wall` ns) completed: issued in `log`, and,
    /// should the clock have become synchronised since the second before, the run's rows
    /// stamped unsynced or on the RTC re-stamped from it ([`LeqLog::restamp`]).
    pub(super) fn second(&mut self, log: &mut LeqLog, sample: u64, wall: u64) -> Placed {
        let second = self.index_of(sample);
        let run = self.run();
        let clock = self.host.clock();
        if !synced(self.last_clock) && synced(clock) {
            log.restamp(run, second, ac2_proto::units::WallNs(wall));
        }
        self.last_clock = clock;
        log.issue(run, second, hostclock::boot_ms());
        Placed { second, run, clock }
    }
}
