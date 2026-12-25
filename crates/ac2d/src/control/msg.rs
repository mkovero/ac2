//! Everything that reaches the control thread on its one channel.

use ac2_proto::ProtoError;
use ac2_proto::model::{LoopbackDetection, TimingStatus};
use ac2_proto::units::{MeasId, Rev, StreamEpoch, SweepId, WallNs};

use super::{file_jobs, osc};
use crate::jobs;
use crate::stream::Runtime;
use crate::sweep::Recording;

/// Everything that reaches the control thread.
pub(crate) enum ControlMsg {
    /// Requests wait in the [`Inbox`](crate::inbox::Inbox): one is taken per message, and
    /// this one sent again while more wait, so whatever else came meanwhile goes between.
    Request,
    /// The I/O thread closed network pair `epoch` (its ZAP handler died).
    NetFailed {
        epoch: crate::route::NetEpoch,
        reason: crate::network::NetReason,
    },
    /// The stream of `epoch` reported a configuration change.
    DeviceChanged { epoch: StreamEpoch },
    /// The stream of `epoch` stopped: no audio since `since`, for `cause`.
    AudioStopped {
        epoch: StreamEpoch,
        since: WallNs,
        cause: ac2_proto::model::StopCause,
    },
    /// Reopen attempt `token` of a stopped stream finished.
    Reopened {
        token: u64,
        result: Box<Result<Runtime, ProtoError>>,
    },
    /// Availability probe `token` of a stopped stream's device answered.
    Probed {
        token: u64,
        presence: ac2_audio::Presence,
    },
    /// The fan-out of `epoch` measured the capture clock.
    SampleClock {
        epoch: StreamEpoch,
        rate: ac2_proto::model::SampleClock,
        stamp_map: Option<ac2_proto::model::StampMap>,
        /// The stream's own capture stamps against its frame count.
        stamp_watch: Option<ac2_proto::model::StampWatch>,
    },
    /// A link to another rig, or the joined feed, reports.
    Remote(crate::remote::RemoteMsg),
    /// The timing monitor of `epoch` changed state.
    Timing {
        epoch: StreamEpoch,
        status: TimingStatus,
    },
    /// A `delay.find` started under `token` finished.
    DelayFound {
        token: u64,
        result: Box<Result<crate::jobs::finder::Found, String>>,
    },
    /// Delay tracking of `meas` agreed on a new arrival, in (fractional) samples.
    DelayTracked {
        meas: MeasId,
        epoch: StreamEpoch,
        samples: f64,
    },
    /// A transfer function between rigs stopped, relocked, slipped or raised a cue.
    CrossRig {
        meas: MeasId,
        epoch: StreamEpoch,
        event: crate::jobs::cross_rig::CrossEvent,
    },
    /// The `stream.devices` enumeration started under `token` finished.
    Devices {
        token: u64,
        backends: Vec<ac2_proto::model::BackendInfo>,
    },
    /// The preview opening under `token` opened or failed (its result waits in its
    /// channel).
    PreviewOpened { token: u64 },
    /// The `stream.control_panel` call started under `token` answered (or is showing a
    /// modal panel).
    PanelShown {
        token: u64,
        result: Result<(), ProtoError>,
    },
    /// A `stream.detect_loopback` started under `token` finished.
    LoopbackDetected {
        token: u64,
        result: Box<Result<LoopbackDetection, ProtoError>>,
    },
    /// The burst of detection `token` started (`true`) or has played out (`false`).
    LoopbackBurst { token: u64, sounding: bool },
    /// Sweep `id` started playing repeat `repeat` of level `level` (both 1-based).
    SweepProgress { id: SweepId, level: u8, repeat: u8 },
    /// Sweep `id` has the recording of level `level` (1-based), or lost audio while
    /// recording it.
    SweepRecorded {
        id: SweepId,
        level: u8,
        result: Box<Result<Recording, String>>,
    },
    /// The analysis of level `level` of sweep `id` finished: one result per measurement
    /// input, in the run's order.
    SweepAnalysed {
        id: SweepId,
        level: u8,
        result: crate::sweep::Analysed,
    },
    /// Dynamics run `id` moved on in its programme.
    DynamicsProgress {
        id: ac2_proto::units::DynamicsId,
        phase: ac2_core::dynamics::Phase,
    },
    /// Dynamics run `id` has its whole analysis, or ended without one.
    DynamicsDone {
        id: ac2_proto::units::DynamicsId,
        result: Box<Result<ac2_core::dynamics::DynamicsResult, jobs::dynamics::Failure>>,
    },
    /// Step `step` of level-steps run `id` was read, or the run broke while reading it.
    LevelStepRead {
        id: ac2_proto::units::LevelStepsId,
        step: u32,
        result: Box<Result<jobs::level_steps::StepRead, jobs::level_steps::Failure>>,
    },
    /// The start's reader of the stored session ended ([`super::restoring`]).
    Restored,
    /// The autosave write finished: the time it was written, or why it failed.
    Autosaved { result: Box<Result<WallNs, String>> },
    /// An SPL meter's log file failed to be written (`Some`, the first failure of a run), or
    /// is written again or gone (`None`).
    LogWrite {
        meas: MeasId,
        log: ac2_proto::model::MeterLog,
        failure: Option<ac2_proto::model::LogWriteFailure>,
    },
    /// An SPL meter's job judged its Leq windows after a second (configuration
    /// `config_rev`): a judgement changed, the windows changed or the log began.
    Leq {
        meas: MeasId,
        /// The log's epoch the job judged in.
        epoch: u64,
        config_rev: Rev,
        at: WallNs,
        judgements: Vec<ac2_proto::model::LeqJudgement>,
        /// The peak limits' judgements (`PeakQuantity::ALL` order).
        peak_judgements: [ac2_proto::model::LeqJudgement; 2],
        alarms: Vec<ac2_proto::model::LeqAlarm>,
        /// Every subject's judgement and level, for the OSC cues.
        judged: Vec<osc::Judged>,
    },
    /// The recording under `token` has more audio in its file.
    RecordingProgress { token: u64 },
    /// The recording under `token` ended by itself and is finalised.
    RecordingEnded { token: u64 },
    /// The network sockets are gone (ZAP handler exited); shut down.
    Fatal(String),
    /// The worker of file operation `token` finished its disk work.
    FileDone {
        token: u64,
        done: Box<file_jobs::FileDone>,
    },
    /// The autosave writer put the recovery copy kept under `token` in place on disk, or
    /// why it could not.
    RecoverInstalled {
        token: u64,
        result: Result<(), String>,
    },
    /// The simulation worker of run `id` reports progress or its end.
    Sim {
        id: ac2_proto::units::SimId,
        msg: crate::sim::SimMsg,
    },
    /// Spectrum `meas` fitted the sine played at `played` Hz off that frequency by more
    /// than the fit's uncertainty: its input is on another clock than the output.
    FitOffBin { meas: MeasId, played: f64 },
    /// Orderly shutdown.
    Shutdown,
}
