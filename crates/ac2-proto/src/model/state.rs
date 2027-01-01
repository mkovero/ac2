//! Daemon status: loopback timing, the mirrored State root, autosave, and server features.

use serde::{Deserialize, Serialize};

use super::{
    CalEntry, Clocks, Delay, DelayFinding, DynamicsRun, Generator, InputSetup, LevelStepsRun,
    LineCalEntry, MeasKind, Measurement, Mic, Operand, OutputSetup, Pair, PlanSpec, RecordingRun,
    RemoteState, Rig, ServerSummary, SimFitKept, SimState, SplLog, Stream, SweepRun, TraceMeta,
    WalkState, WorkingSession,
};
use crate::units::{MeasId, SampleIndex, Samples, Seconds, WallNs};

/// Loopback timing monitor state (Q3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TimingState {
    /// No generator output.
    NoStimulus,
    /// This rig plays a sweep, which cannot time the loopback: nothing is measured until it
    /// has passed. `last_lock` and `drift` are from before it.
    Sweeping,
    /// Collecting agreeing windows.
    Acquiring,
    /// Offset validated.
    Locked {
        /// Offset.
        offset: Samples,
    },
    /// A jump was confirmed.
    Jumped {
        /// Before.
        from: Samples,
        /// After.
        to: Samples,
    },
    /// Stimulus present, no confident offset.
    Lost,
}

/// Last lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastLock {
    /// Offset epoch.
    pub epoch: u64,
    /// Offset.
    pub offset: Samples,
    /// Capture index of the locking window.
    pub at_sample: SampleIndex,
    /// Wall time of it (for age display).
    pub at: WallNs,
}

/// Drift between the output and the input clock, from the slope of the loopback offset
/// (`docs/design/multi-device.md`). Kept after the stimulus stops and through offset
/// epochs of the same stream; a new stream starts without one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drift {
    /// ppm, positive = offset grows (the output clock is slow against the input's).
    pub ppm: f64,
    /// Capture time the regression covers.
    pub span: Seconds,
    /// Above the threshold on a span long enough to judge: output and input are on
    /// different clocks.
    pub warning: bool,
    /// Wall time of the newest window in the estimate (for its age once the stimulus
    /// stopped).
    pub at: WallNs,
}

/// Timing status entity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingStatus {
    /// Offset epoch.
    pub epoch: u64,
    /// State.
    pub state: TimingState,
    /// Last lock.
    pub last_lock: Option<LastLock>,
    /// Drift.
    pub drift: Option<Drift>,
    /// Whether an internal reference is available.
    pub internal_reference: bool,
}

/// The whole mirrored state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    /// The audio stream.
    pub stream: Stream,
    /// Measurements.
    pub measurements: Vec<Measurement>,
    /// The transfer measurements' delays, sorted by measurement.
    pub delays: Vec<Delay>,
    /// The transfer measurements' last delay findings, sorted by measurement.
    pub delay_findings: Vec<DelayFinding>,
    /// Traces.
    pub traces: Vec<TraceMeta>,
    /// Generator.
    pub generator: Generator,
    /// Sensitivity calibrations.
    pub calibrations: Vec<CalEntry>,
    /// Mic library (named curves per mic).
    pub mics: Vec<Mic>,
    /// Line calibrations.
    pub line_calibrations: Vec<LineCalEntry>,
    /// Input setup (kinds, mic names, active curves), sorted by channel.
    pub inputs: Vec<InputSetup>,
    /// Stereo pairs among the inputs, sorted by left channel.
    pub pairs: Vec<Pair>,
    /// Output labels of the rig, sorted by channel; only labelled outputs are listed.
    pub outputs: Vec<OutputSetup>,
    /// SPL logs.
    pub spl_logs: Vec<SplLog>,
    /// Timing.
    pub timing: TimingStatus,
    /// The host's clocks: the capture device's against the system clock, and the system
    /// clock's status as the OS states it.
    pub clocks: Clocks,
    /// Remote inputs: the rigs paired with this one, and the stream's remote rigs and
    /// inputs as this rig runs them.
    pub remote: RemoteState,
    /// The latest sweep run, if any.
    pub sweep: Option<SweepRun>,
    /// The latest dynamics run, if any.
    pub dynamics: Option<DynamicsRun>,
    /// The latest level-steps run, if any.
    pub level_steps: Option<LevelStepsRun>,
    /// Autosave of the measurements and traces.
    pub autosave: Autosave,
    /// The session the measurements and traces belong to, and unsaved changes.
    pub working: WorkingSession,
    /// The latest recording, if any.
    pub recording: Option<RecordingRun>,
    /// Rig settings, OSC sending and cue states.
    pub rig: Rig,
    /// The plan library (room plans by name), the daemon's and not the session's.
    pub plans: Vec<PlanSpec>,
    /// The session's spatial walks.
    pub walks: Vec<WalkState>,
    /// The session's copies of the plans its walks walk, by name: a session opened elsewhere
    /// carries its rooms, and a library edit changes no walk.
    pub walk_plans: Vec<PlanSpec>,
    /// The latest room simulation, if any: simulated, not a trace, and not saved with the
    /// session (a rerun is cheap and a plan edit outdates it).
    pub sim: Option<SimState>,
    /// The latest coverage map (`sim.map`), apart from [`Self::sim`] so a map and a run at
    /// a walk's points are shown together; simulated, not saved with the session.
    pub sim_map: Option<SimState>,
    /// The absorption fit kept for later runs on its plan, if any.
    pub sim_fit: Option<SimFitKept>,
    /// The network listener, in short (details and key lists: `server.info`).
    pub server: ServerSummary,
}

impl State {
    /// The delay of transfer measurement `meas`; `None` between its measurement's commit and
    /// the delay's, which a reader takes as zero and not settled.
    pub fn delay(&self, meas: MeasId) -> Option<&Delay> {
        self.delays
            .binary_search_by_key(&meas, |d| d.meas)
            .ok()
            .map(|i| &self.delays[i])
    }

    /// The last delay finding of transfer measurement `meas`, if one stands.
    pub fn delay_finding(&self, meas: MeasId) -> Option<&DelayFinding> {
        self.delay_findings
            .binary_search_by_key(&meas, |f| f.meas)
            .ok()
            .map(|i| &self.delay_findings[i])
    }

    /// The rigs whose clocks did not hold through the recording of a stored trace that goes
    /// into a combination of `operands` ([`TraceMeta::clocks_lost`]), itself or through a
    /// math trace or an EQ set among them; each rig once.
    pub fn clocks_lost_in(&self, operands: impl IntoIterator<Item = Operand>) -> Vec<String> {
        let mut left: Vec<Operand> = operands.into_iter().collect();
        let mut seen: Vec<Operand> = Vec::new();
        let mut rigs: Vec<String> = Vec::new();
        let meas = |id| self.measurements.iter().find(|m| m.id == id);
        while let Some(o) = left.pop() {
            if seen.contains(&o) {
                continue;
            }
            seen.push(o);
            match o {
                Operand::Meas { meas: id } => {
                    if let Some(MeasKind::Math { config }) = meas(id).map(|m| &m.config.kind) {
                        left.extend(config.expr.operands());
                    }
                }
                Operand::Eq { meas: id, set } => {
                    let sets = meas(id).into_iter().flat_map(|m| &m.eq);
                    let used = sets.filter(|s| s.id == set).flat_map(|s| s.body.measured());
                    left.extend(used.map(|trace| Operand::Trace { trace }));
                }
                Operand::Trace { trace } => {
                    let t = self.traces.iter().filter(|t| t.id == trace);
                    for rig in t.flat_map(|t| &t.clocks_lost) {
                        if !rigs.contains(rig) {
                            rigs.push(rig.clone());
                        }
                    }
                }
            }
        }
        rigs.sort();
        rigs
    }
}

/// Autosave of the measurements and traces: the daemon writes them, in the session file
/// format, to its autosave directory shortly after they change, and restores them when it
/// starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autosave {
    /// What the autosave is doing.
    pub state: AutosaveState,
    /// When the autosave on disk was written (after a restore: when the restored one was).
    /// `None` until something has been written.
    pub saved_at: Option<WallNs>,
    /// The SPL meters' log files that cannot be written at the moment: the Leq history on
    /// disk misses the seconds logged since each `since` until its write succeeds again
    /// (retried every 30 s). Empty while every log is on disk.
    pub log_failures: Vec<LogWriteFailure>,
    /// The rig meters' log folder was left in place unread at start (of another format
    /// version or damaged, and not set aside): every rig meter meters without a log on disk
    /// for the run, its Leq windows not kept across a restart.
    pub rig_logs_held: bool,
}

/// An SPL meter's log file the daemon fails to write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogWriteFailure {
    /// The meter.
    pub meas: MeasId,
    /// Which of its logs.
    pub log: MeterLog,
    /// Why, short: `disk full`, `read-only file system`, `permission denied`, else as the
    /// file system said it.
    pub reason: String,
    /// When the first write of this run of failures failed.
    pub since: WallNs,
}

/// One of an SPL meter's two log files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeterLog {
    /// The A/C/Z seconds.
    Spl,
    /// The band meter's seconds.
    Bands,
}

/// State of the autosave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutosaveState {
    /// This daemon does not autosave.
    Off,
    /// The daemon started and is still reading the stored session: the measurements and
    /// traces of a state that says so are not the session yet, and nothing is written.
    Restoring,
    /// What is on disk is the current state.
    Saved,
    /// A change waits to be written, or is being written.
    Pending,
    /// The last write failed; the next change, or a retry, writes again.
    Failed {
        /// Why, as the file system said it.
        reason: String,
    },
    /// Not written this run: the directory holds a session this build may not write over
    /// (another format version that could not be set aside). A restart once it is moved
    /// away autosaves again.
    OffThisRun {
        /// Why, and what lifts it.
        reason: String,
    },
}
