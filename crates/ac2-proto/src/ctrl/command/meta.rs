//! A command's wire name, whether it only reads, whether a file worker answers it, and its
//! lease token.

use super::Command;

use crate::units::LeaseToken;

impl Command {
    /// Wire name (`op`).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello { .. } => "hello",
            Self::StreamDevices => "stream.devices",
            Self::StreamPreview { .. } => "stream.preview",
            Self::StreamPreviewStop => "stream.preview_stop",
            Self::StreamControlPanel { .. } => "stream.control_panel",
            Self::StreamDetectLoopback { .. } => "stream.detect_loopback",
            Self::StreamOpen { .. } => "stream.open",
            Self::StreamClose => "stream.close",
            Self::StreamStatus => "stream.status",
            Self::StreamInputs { .. } => "stream.inputs",
            Self::StreamOutputs { .. } => "stream.outputs",
            Self::GenAcquire { .. } => "gen.acquire",
            Self::GenArm { .. } => "gen.arm",
            Self::GenFire { .. } => "gen.fire",
            Self::GenSettings { .. } => "gen.settings",
            Self::GenRefresh { .. } => "gen.refresh",
            Self::GenRelease { .. } => "gen.release",
            Self::GenStop { .. } => "gen.stop",
            Self::GenMaxLevel { .. } => "gen.max_level",
            Self::OscTarget { .. } => "osc.target",
            Self::OscTest { .. } => "osc.test",
            Self::ArtnetTarget { .. } => "artnet.target",
            Self::SacnTarget { .. } => "sacn.target",
            Self::ArtnetFade { .. } => "artnet.fade",
            Self::ArtnetTest { .. } => "artnet.test",
            Self::RigMonitorAtStart { .. } => "rig.monitor_at_start",
            Self::RigResumeStreamAtStart { .. } => "rig.resume_stream_at_start",
            Self::LevelsSet { .. } => "levels.set",
            Self::LevelsReset { .. } => "levels.reset",
            Self::MeasCreate { .. } => "meas.create",
            Self::MeasUpdate { .. } => "meas.update",
            Self::MeasColour { .. } => "meas.colour",
            Self::MeasOffset { .. } => "meas.offset",
            Self::MeasPolarity { .. } => "meas.polarity",
            Self::MeasCoherenceMask { .. } => "meas.coherence_mask",
            Self::MeasPhaseReference { .. } => "meas.phase_reference",
            Self::MeasVisible { .. } => "meas.visible",
            Self::MeasLayout { .. } => "meas.layout",
            Self::MeasDelete { .. } => "meas.delete",
            Self::MeasEq { .. } => "meas.eq",
            Self::MeasStart { .. } => "meas.start",
            Self::MeasStop { .. } => "meas.stop",
            Self::MeasReset { .. } => "meas.reset",
            Self::MeasHoldClear(_) => "meas.hold_clear",
            Self::DelayFind { .. } => "delay.find",
            Self::DelayInsert { .. } => "delay.insert",
            Self::DelaySet { .. } => "delay.set",
            Self::DelayNudge { .. } => "delay.nudge",
            Self::DelayTrack { .. } => "delay.track",
            Self::TraceCapture { .. } => "trace.capture",
            Self::TraceList => "trace.list",
            Self::TraceGet { .. } => "trace.get",
            Self::TraceUpdate { .. } => "trace.update",
            Self::TraceDelete { .. } => "trace.delete",
            Self::TraceAverage { .. } => "trace.average",
            Self::TraceImport(..) => "trace.import",
            Self::TraceTarget { .. } => "trace.target",
            Self::TraceMicCurve { .. } => "trace.mic_curve",
            Self::TraceExport { .. } => "trace.export",
            Self::CalSpl { .. } => "cal.spl",
            Self::CalSplElectrical(..) => "cal.spl_electrical",
            Self::CalCurveImport { .. } => "cal.curve_import",
            Self::CalCurveRename { .. } => "cal.curve_rename",
            Self::CalCurveDelete { .. } => "cal.curve_delete",
            Self::CalLine { .. } => "cal.line",
            Self::CalList => "cal.list",
            Self::CalDelete { .. } => "cal.delete",
            Self::SplLogGet { .. } => "spl.log_get",
            Self::SplLogNew { .. } => "spl.log_new",
            Self::SplBandTransfer { .. } => "spl.band_transfer",
            Self::SplBandLogGet { .. } => "spl.band_log_get",
            Self::SplBandHistoryGet(_) => "spl.band_history_get",
            Self::SplHistoryGet { .. } => "spl.history_get",
            Self::SweepRun(_) => "sweep.run",
            Self::DynamicsRun(_) => "dynamics.run",
            Self::LevelStepsRun(_) => "level_steps.run",
            Self::DynamicsTable { .. } => "dynamics.table",
            Self::DynamicsEnvelope(_) => "dynamics.envelope",
            Self::AlignOverlap { .. } => "align.overlap",
            Self::StateSnapshot => "state.snapshot",
            Self::StateSince { .. } => "state.since",
            Self::GridGet { .. } => "grid.get",
            Self::FileSave { .. } => "file.save",
            Self::FileLoad { .. } => "file.load",
            Self::FileList => "file.list",
            Self::FileNew { .. } => "file.new",
            Self::FileRecover => "file.recover",
            Self::FileSalvage { .. } => "file.salvage",
            Self::FileUploadBegin { .. } => "file.upload_begin",
            Self::FileUploadAbort { .. } => "file.upload_abort",
            Self::FileDelete { .. } => "file.delete",
            Self::FileRename { .. } => "file.rename",
            Self::FileUploadChunk { .. } => "file.upload_chunk",
            Self::FileImport { .. } => "file.import",
            Self::FileDownloadBegin { .. } => "file.download_begin",
            Self::FileDownloadChunk { .. } => "file.download_chunk",
            Self::FileDownloadEnd { .. } => "file.download_end",
            Self::RecStart { .. } => "rec.start",
            Self::RecStop => "rec.stop",
            Self::RecList => "rec.list",
            Self::RecDelete { .. } => "rec.delete",
            Self::StreamReplay { .. } => "stream.replay",
            Self::ServerInfo => "server.info",
            Self::ServerNetwork { .. } => "server.network",
            Self::AuthAuthorize { .. } => "auth.authorize",
            Self::AuthRevoke { .. } => "auth.revoke",
            Self::AuthAdmitRig { .. } => "auth.admit_rig",
            Self::AuthRevokeRig { .. } => "auth.revoke_rig",
            Self::RigPair { .. } => "rig.pair",
            Self::RigUnpair { .. } => "rig.unpair",
            Self::RigSharedClock { .. } => "rig.shared_clock",
            Self::SourceState => "source.state",
            Self::PlanSave { .. } => "plan.save",
            Self::PlanList => "plan.list",
            Self::PlanDelete { .. } => "plan.delete",
            Self::WalkNew { .. } => "walk.new",
            Self::WalkUpdate { .. } => "walk.update",
            Self::WalkGoto { .. } => "walk.goto",
            Self::WalkCapture { .. } => "walk.capture",
            Self::WalkSkip { .. } => "walk.skip",
            Self::WalkRedo { .. } => "walk.redo",
            Self::WalkSwap { .. } => "walk.swap",
            Self::WalkDelete { .. } => "walk.delete",
            Self::SimRun { .. } => "sim.run",
            Self::SimFit { .. } => "sim.fit",
            Self::SimMap { .. } => "sim.map",
            Self::SimCancel => "sim.cancel",
        }
    }

    /// Whether a daemon still reading its stored session answers the command: who it is and
    /// its state, which says it is restoring. Any other answer would be of a session that is
    /// not there yet.
    pub fn answered_restoring(&self) -> bool {
        matches!(
            self,
            Self::Hello { .. }
                | Self::StateSnapshot
                | Self::StateSince { .. }
                // A snapshot too large for one reply is fetched with these.
                | Self::FileDownloadChunk { .. }
                | Self::FileDownloadEnd { .. }
        )
    }

    /// Whether the command only reads: its reply is not kept, and a retry of its request id
    /// runs it again. Every other command acts (commits a change, or touches devices,
    /// files or the generator), so its reply is kept and a retry is answered from it,
    /// never run twice. Exhaustive, so a new command is classified where it is added.
    pub fn is_read(&self) -> bool {
        match self {
            Self::Hello { .. }
            | Self::StreamStatus
            | Self::TraceList
            | Self::TraceGet { .. }
            | Self::CalList
            | Self::SplLogGet { .. }
            | Self::SplBandLogGet { .. }
            | Self::SplBandHistoryGet(_)
            | Self::SplHistoryGet { .. }
            | Self::DynamicsTable { .. }
            | Self::DynamicsEnvelope(_)
            | Self::AlignOverlap { .. }
            | Self::StateSnapshot
            | Self::StateSince { .. }
            | Self::GridGet { .. }
            | Self::FileList
            | Self::FileDownloadChunk { .. }
            | Self::RecList
            | Self::ServerInfo
            | Self::SourceState
            | Self::PlanList => true,
            Self::StreamDevices
            | Self::StreamPreview { .. }
            | Self::StreamPreviewStop
            | Self::StreamControlPanel { .. }
            | Self::StreamDetectLoopback { .. }
            | Self::StreamOpen { .. }
            | Self::StreamClose
            | Self::StreamInputs { .. }
            | Self::StreamOutputs { .. }
            | Self::GenAcquire { .. }
            | Self::GenArm { .. }
            | Self::GenFire { .. }
            | Self::GenSettings { .. }
            | Self::GenRefresh { .. }
            | Self::GenRelease { .. }
            | Self::GenStop { .. }
            | Self::GenMaxLevel { .. }
            | Self::OscTarget { .. }
            | Self::OscTest { .. }
            | Self::ArtnetTarget { .. }
            | Self::SacnTarget { .. }
            | Self::ArtnetFade { .. }
            | Self::ArtnetTest { .. }
            | Self::RigMonitorAtStart { .. }
            | Self::RigResumeStreamAtStart { .. }
            | Self::LevelsSet { .. }
            | Self::LevelsReset { .. }
            | Self::MeasCreate { .. }
            | Self::MeasUpdate { .. }
            | Self::MeasColour { .. }
            | Self::MeasOffset { .. }
            | Self::MeasPolarity { .. }
            | Self::MeasCoherenceMask { .. }
            | Self::MeasPhaseReference { .. }
            | Self::MeasVisible { .. }
            | Self::MeasLayout { .. }
            | Self::MeasDelete { .. }
            | Self::MeasEq { .. }
            | Self::MeasStart { .. }
            | Self::MeasStop { .. }
            | Self::MeasReset { .. }
            | Self::MeasHoldClear(_)
            | Self::DelayFind { .. }
            | Self::DelayInsert { .. }
            | Self::DelaySet { .. }
            | Self::DelayNudge { .. }
            | Self::DelayTrack { .. }
            | Self::TraceCapture { .. }
            | Self::TraceUpdate { .. }
            | Self::TraceDelete { .. }
            | Self::TraceAverage { .. }
            | Self::TraceImport(..)
            | Self::TraceTarget { .. }
            | Self::TraceMicCurve { .. }
            | Self::TraceExport { .. }
            | Self::CalSpl { .. }
            | Self::CalSplElectrical(..)
            | Self::CalCurveImport { .. }
            | Self::CalCurveRename { .. }
            | Self::CalCurveDelete { .. }
            | Self::CalLine { .. }
            | Self::CalDelete { .. }
            | Self::SplLogNew { .. }
            | Self::SplBandTransfer { .. }
            | Self::SweepRun(_)
            | Self::DynamicsRun(_)
            | Self::LevelStepsRun(_)
            | Self::FileSave { .. }
            | Self::FileLoad { .. }
            | Self::FileNew { .. }
            | Self::FileRecover
            | Self::FileSalvage { .. }
            | Self::FileUploadBegin { .. }
            | Self::FileUploadAbort { .. }
            | Self::FileDelete { .. }
            | Self::FileRename { .. }
            | Self::FileUploadChunk { .. }
            | Self::FileImport { .. }
            | Self::FileDownloadBegin { .. }
            | Self::FileDownloadEnd { .. }
            | Self::RecStart { .. }
            | Self::RecStop
            | Self::RecDelete { .. }
            | Self::StreamReplay { .. }
            | Self::ServerNetwork { .. }
            | Self::AuthAuthorize { .. }
            | Self::AuthRevoke { .. }
            | Self::AuthAdmitRig { .. }
            | Self::AuthRevokeRig { .. }
            | Self::RigPair { .. }
            | Self::RigUnpair { .. }
            | Self::RigSharedClock { .. }
            | Self::PlanSave { .. }
            | Self::PlanDelete { .. }
            | Self::WalkNew { .. }
            | Self::WalkUpdate { .. }
            | Self::WalkGoto { .. }
            | Self::WalkCapture { .. }
            | Self::WalkSkip { .. }
            | Self::WalkRedo { .. }
            | Self::WalkSwap { .. }
            | Self::WalkDelete { .. }
            | Self::SimRun { .. }
            | Self::SimFit { .. }
            | Self::SimMap { .. }
            | Self::SimCancel => false,
        }
    }

    /// Whether the daemon answers this only after a worker has done its disk or archive work
    /// (`docs/protocol.md`, *Session files*): packing or unpacking a large session takes
    /// as long as the disk needs, so a client waits for it while the daemon is alive
    /// instead of giving up after the usual reply deadline.
    pub fn is_file_operation(&self) -> bool {
        matches!(
            self,
            Self::FileSave { .. }
                | Self::FileLoad { .. }
                | Self::FileNew { .. }
                | Self::FileRecover
                | Self::FileSalvage { .. }
                | Self::FileList
                | Self::FileImport { .. }
                | Self::FileDelete { .. }
                | Self::FileRename { .. }
                | Self::FileDownloadBegin { .. }
        )
    }

    /// The lease token, for commands that require the stimulus lease.
    pub fn lease_token(&self) -> Option<LeaseToken> {
        match self {
            Self::GenArm(super::GenArmArgs { lease_token, .. })
            | Self::GenFire { lease_token, .. }
            | Self::GenSettings(super::GenSettingsArgs { lease_token, .. })
            | Self::GenRefresh { lease_token }
            | Self::GenRelease { lease_token }
            | Self::StreamDetectLoopback { lease_token, .. }
            | Self::SweepRun(super::SweepRunArgs { lease_token, .. })
            | Self::DynamicsRun(super::DynamicsRunArgs { lease_token, .. })
            | Self::LevelStepsRun(super::LevelStepsRunArgs { lease_token, .. }) => {
                Some(*lease_token)
            }
            _ => None,
        }
    }
}
