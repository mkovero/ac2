//! The rig's own SPL meters (`MeasScope::Rig`) and the monitor at start.
//!
//! A rig meter watches a noise limit for the rig, not for a session: whichever client loads
//! whatever session, its limits must stay in force and its log must go on. So:
//! - its configuration (with its id) lives in the rig settings (`rig.json`), written before
//!   each change is committed; session files and the autosave never hold it;
//! - `file.load`, `file.new`, salvage and the autosave restore replace the session's
//!   measurements only: a rig meter keeps running, keeps its log, its Leq history and its
//!   judgements;
//! - its log lives in a directory of its own ([`crate::autosave::RigLogs`]), not in the
//!   autosave a load replaces, and a restarted daemon carries on from it;
//! - session and rig meters share one id counter, so a meter keeps its id when it moves
//!   between them; a loaded session file (made elsewhere, numbered from 1) has the ids a
//!   rig meter holds renumbered past the counter ([`remap_ids`]).
//!
//! Traces are always the session's: a trace filed under a rig meter is saved in the
//! session as an import (no owner), so that the file holds nothing that names a
//! measurement it does not have; a load replaces such traces like any other. A math
//! trace filed under a rig meter is saved the same way.
//!
//! The monitor at start: with `rig.monitor_at_start` on, each successful `stream.open` while
//! rig meters exist is recorded in the rig settings, and a restarted daemon reopens that
//! device capture-only (no output channels, no loopback), so the rig meters meter with no
//! client connected. With no output stream the generator cannot be routed anywhere
//! (`gen.arm` refuses a session without outputs) and it starts disarmed as always, so
//! nothing can be emitted.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use ac2_proto::event::{Change, Patch};
use ac2_proto::model::layout::{EntryRef, PaneContent, RigRef};
use ac2_proto::model::{
    MathExpr, MeasKind, MeasScope, Measurement, Operand, Rig, StateFile, StreamConfig, TraceOwner,
    TraceSource,
};
use ac2_proto::units::{Db, MeasId, Rev, WallNs};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ProtoError, ReplyBody, Warning};
use ac2_traces::session::{SavedMeasurement, SavedSplLog, Session as SessionData, SplLogOnDisk};

use super::{Control, recovery};
use crate::autosave::{LogSpec, RigLogs};
use crate::rig::{RigMeter, RigSettings};
use crate::route::Peer;
use crate::util::{invalid, perr_detail, wall_ns};

/// The control thread's rig meter state.
pub(crate) struct RigMeas {
    /// What the rig settings hold of the rig's meters, by id.
    saved: Vec<RigMeter>,
    /// The audio configuration the monitor at start reopens.
    stream: Option<StreamConfig>,
    /// Their logs on disk; `None`: in memory only.
    logs: Option<RigLogs>,
    /// The next attempt of the monitor at start to open the audio, and its number.
    pub(super) retry: Option<(Instant, u32)>,
}

impl RigMeas {
    /// What the rig settings hold, with the logs kept in `logs_dir`.
    pub(crate) fn new(s: &RigSettings, logs_dir: Option<&Path>) -> Self {
        let logs = logs_dir.and_then(|d| match RigLogs::spawn(d.to_owned()) {
            Ok(l) => Some(l),
            Err(e) => {
                tracing::error!(
                    "rig SPL meters' logs in {} not kept: cannot start their thread: {e}",
                    d.display()
                );
                None
            }
        });
        let mut saved = s.meters.clone();
        saved.sort_by_key(|m| m.id);
        Self {
            saved,
            stream: s.monitor_stream.clone(),
            logs,
            retry: None,
        }
    }

    /// The first id the session's counter may hand out.
    pub(crate) fn next_id(&self) -> u32 {
        self.saved
            .iter()
            .map(|m| m.id.0.saturating_add(1))
            .max()
            .unwrap_or(1)
    }
}

/// A measurement as a session file keeps it.
pub(super) fn saved_of(
    m: &Measurement,
    delay: Option<&ac2_proto::model::Delay>,
    next_run: u32,
) -> SavedMeasurement {
    SavedMeasurement {
        id: m.id,
        config: m.config.clone(),
        running: m.running,
        delay: delay.map(|d| ac2_traces::session::SavedDelay {
            applied: d.applied,
            nudged: d.nudged,
            tracking: d.tracking,
        }),
        colour: m.colour,
        layout: m.layout.clone(),
        offset: m.offset,
        polarity: m.polarity,
        coherence_mask: m.coherence_mask,
        phase_reference: m.phase_reference,
        visible: m.visible,
        eq: m.eq.clone(),
        next_run,
    }
}

/// A `rig.*` command made on rig settings that have changed since.
/// `cfg` without outputs: the monitor at start opens the capture side only.
fn capture_only(cfg: &StreamConfig) -> StreamConfig {
    StreamConfig {
        output_channels: 0,
        loopback: None,
        ..cfg.clone()
    }
}

impl Control {
    /// Whether `id` is one of the rig's meters.
    pub(super) fn is_rig(&self, id: MeasId) -> bool {
        self.meas_scope(id) == MeasScope::Rig
    }

    /// Whose measurement `id` is (an unknown id: the session's).
    pub(super) fn meas_scope(&self, id: MeasId) -> MeasScope {
        self.store
            .state()
            .measurements
            .iter()
            .find(|m| m.id == id)
            .map_or(MeasScope::Session, |m| m.config.scope)
    }

    /// Whether the rig has meters.
    pub(super) fn has_rig_meters(&self) -> bool {
        !self.rig.meas.saved.is_empty()
    }

    /// The rig meters' ids, ascending.
    fn rig_meter_ids(&self) -> Vec<MeasId> {
        self.rig.meas.saved.iter().map(|m| m.id).collect()
    }

    /// `o` as a session file keeps it: a rig meter is no owner the file could name.
    pub(super) fn session_owner(&self, o: TraceOwner) -> TraceOwner {
        match o.meas() {
            Some(id) if self.is_rig(id) => TraceOwner::Imported,
            _ => o,
        }
    }

    /// Every rig setting as it stands, to persist with one of them changed. Whole from the
    /// first commit on: the state was made with every part of the file. The max level is
    /// the one in force, so whichever setting is saved, the file holds it.
    pub(super) fn rig_settings_now(&self) -> RigSettings {
        RigSettings {
            max_level_dbfs: Some(self.s.max_level_dbfs),
            max_level_by: self.generator.max_level_by.as_ref().map(|b| b.name.clone()),
            outputs: self.store.state().outputs.clone(),
            meters: self.rig.meas.saved.clone(),
            monitor_at_start: self.store.state().rig.monitor_at_start,
            monitor_stream: self.rig.meas.stream.clone(),
            resume_at_start: self.rig.resume.wanted.on,
            resume_stream: self.rig.resume.wanted.stream.clone(),
            osc_target: self.store.state().rig.osc_target,
            artnet_target: self.store.state().rig.artnet_target,
            artnet_fade: self.store.state().rig.artnet_fade,
            sacn_target: self.store.state().rig.sacn_target,
            levels: self.store.state().rig.levels,
            peers: self.store.state().remote.peers.clone(),
        }
    }

    /// `conflict` unless `base` is the rig's rev (`osc.target`, `artnet.target`,
    /// `sacn.target`, `artnet.fade`, `rig.monitor_at_start`, `rig.resume_stream_at_start`,
    /// `levels.set`).
    pub(super) fn rig_base(&self, base: Rev) -> Result<(), ProtoError> {
        let rev = self.store.state().rig.rev;
        if base == rev {
            return Ok(());
        }
        Err(perr_detail(
            ErrorCode::Conflict,
            format!(
                "the rig settings changed since (now at rev {}); re-read them",
                rev.0
            ),
            ErrorDetail::Conflict { rev },
        ))
    }

    /// Commits the rig entity changed by `f`, under a new `rig.rev`.
    pub(super) fn commit_rig(&mut self, f: impl FnOnce(&mut Rig)) -> Rev {
        let mut rig = self.store.state().rig.clone();
        f(&mut rig);
        rig.rev = Rev(self.store.rev().0 + 1);
        self.commit(Change::Rig(rig))
    }

    /// Refuses a change to a rig meter when the rig settings cannot be written (an
    /// unreadable file is never overwritten): a meter that would quietly come back
    /// different after a restart is worse than a refused change.
    pub(super) fn rig_preflight(&self, cmd: &Command) -> Result<(), ProtoError> {
        let touches = match cmd {
            Command::MeasCreate { config } => config.scope == MeasScope::Rig,
            Command::MeasUpdate { meas, config, .. } => {
                config.scope == MeasScope::Rig || self.is_rig(*meas)
            }
            Command::MeasColour { meas, .. }
            | Command::MeasLayout { meas, .. }
            | Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas, .. })
            | Command::MeasDelete { meas, .. }
            | Command::MeasStart { meas }
            | Command::MeasStop { meas } => self.is_rig(*meas),
            // Named one by one: a new command that changes a rig meter has to be put
            // above, and the compiler asks for the decision.
            Command::Hello { .. }
            | Command::StreamDevices
            | Command::StreamPreview { .. }
            | Command::StreamPreviewStop
            | Command::StreamControlPanel { .. }
            | Command::StreamDetectLoopback { .. }
            | Command::StreamOpen { .. }
            | Command::StreamClose
            | Command::StreamStatus
            | Command::StreamInputs { .. }
            | Command::StreamOutputs { .. }
            | Command::GenAcquire { .. }
            | Command::GenArm(..)
            | Command::GenFire { .. }
            | Command::GenSettings(..)
            | Command::GenRefresh { .. }
            | Command::GenRelease { .. }
            | Command::GenStop { .. }
            | Command::GenMaxLevel(..)
            | Command::OscTarget { .. }
            | Command::OscTest { .. }
            | Command::ArtnetTarget { .. }
            | Command::SacnTarget { .. }
            | Command::ArtnetFade { .. }
            | Command::ArtnetTest { .. }
            | Command::RigMonitorAtStart { .. }
            | Command::RigResumeStreamAtStart { .. }
            | Command::LevelsSet { .. }
            | Command::LevelsReset { .. }
            | Command::MeasOffset { .. }
            | Command::MeasPolarity(_)
            | Command::MeasCoherenceMask(_)
            | Command::MeasPhaseReference(_)
            | Command::MeasEq { .. }
            | Command::MeasReset { .. }
            | Command::MeasHoldClear(_)
            | Command::DelayFind { .. }
            | Command::DelayInsert { .. }
            | Command::DelaySet { .. }
            | Command::DelayNudge { .. }
            | Command::DelayTrack { .. }
            | Command::TraceCapture { .. }
            | Command::TraceList
            | Command::TraceGet { .. }
            | Command::DynamicsTable { .. }
            | Command::DynamicsEnvelope(_)
            | Command::AlignOverlap { .. }
            | Command::TraceUpdate { .. }
            | Command::TraceDelete { .. }
            | Command::TraceAverage { .. }
            | Command::TraceImport(..)
            | Command::TraceTarget(_)
            | Command::TraceMicCurve { .. }
            | Command::TraceExport { .. }
            | Command::CalSpl { .. }
            | Command::CalSplElectrical(..)
            | Command::CalCurveImport(_)
            | Command::CalCurveRename { .. }
            | Command::CalCurveDelete { .. }
            | Command::CalLine { .. }
            | Command::CalList
            | Command::CalDelete { .. }
            | Command::SplLogGet { .. }
            | Command::SplLogNew { .. }
            | Command::SplBandTransfer { .. }
            | Command::SplBandLogGet(_)
            | Command::SplBandHistoryGet(_)
            | Command::SplHistoryGet { .. }
            | Command::SweepRun(..)
            | Command::DynamicsRun(..)
            | Command::LevelStepsRun(..)
            | Command::StateSnapshot
            | Command::StateSince { .. }
            | Command::GridGet { .. }
            | Command::FileSave { .. }
            | Command::FileLoad { .. }
            | Command::FileList
            | Command::FileNew { .. }
            | Command::FileRecover
            | Command::FileSalvage { .. }
            | Command::FileUploadBegin { .. }
            | Command::FileUploadChunk { .. }
            | Command::FileUploadAbort { .. }
            | Command::FileImport { .. }
            | Command::FileDelete { .. }
            | Command::FileRename { .. }
            | Command::FileDownloadBegin { .. }
            | Command::FileDownloadChunk { .. }
            | Command::FileDownloadEnd { .. }
            | Command::RecStart { .. }
            | Command::RecStop
            | Command::RecList
            | Command::RecDelete { .. }
            | Command::StreamReplay { .. }
            | Command::ServerInfo
            | Command::ServerNetwork { .. }
            | Command::AuthAuthorize { .. }
            | Command::AuthRevoke { .. }
            | Command::AuthAdmitRig { .. }
            | Command::AuthRevokeRig { .. }
            | Command::RigPair { .. }
            | Command::RigUnpair { .. }
            | Command::RigSharedClock { .. }
            | Command::SourceState
            | Command::PlanSave { .. }
            | Command::PlanList
            | Command::PlanDelete { .. }
            | Command::WalkNew { .. }
            | Command::WalkUpdate { .. }
            | Command::WalkGoto { .. }
            | Command::WalkCapture { .. }
            | Command::WalkSkip { .. }
            | Command::WalkRedo { .. }
            | Command::WalkSwap { .. }
            | Command::WalkDelete { .. }
            | Command::SimRun { .. }
            | Command::SimFit { .. }
            | Command::SimMap { .. }
            | Command::SimCancel => false,
        };
        if touches {
            self.rig.settings.check()
        } else {
            Ok(())
        }
    }

    /// Called with every change before it is committed: a change to what the rig settings
    /// hold of a rig meter is written there first.
    pub(super) fn rig_meas_committing(&mut self, change: &Change) {
        let Change::Measurement(p) = change else {
            return;
        };
        let mut next = self.rig.meas.saved.clone();
        match p {
            Patch::Set(m) => {
                next.retain(|s| s.id != m.id);
                if m.config.scope == MeasScope::Rig {
                    next.push(RigMeter::of(m));
                    next.sort_by_key(|s| s.id);
                }
            }
            Patch::Deleted(id) => next.retain(|s| s.id != *id),
        }
        if next == self.rig.meas.saved {
            return;
        }
        let s = RigSettings {
            meters: next.clone(),
            ..self.rig_settings_now()
        };
        self.rig.resume.in_commit = true;
        let written = self.persist_rig_in_commit(&s);
        self.rig.resume.in_commit = false;
        if let Err(e) = written {
            // The commands checked the store is writable first; this is a failed write.
            tracing::error!("rig SPL meters not saved: {}", e.msg);
        }
        self.rig.meas.saved = next;
    }

    /// Prepares a session about to replace the working one: refuses a rig meter in it and
    /// renumbers the measurements whose ids rig meters hold, from `ids`.
    pub(super) fn prepare_load(
        &self,
        data: &mut SessionData,
        ids: &mut super::ids::Ids,
    ) -> Result<(), ProtoError> {
        for m in &data.measurements {
            check_session_scope(m)?;
        }
        let taken: BTreeSet<MeasId> = self.rig.meas.saved.iter().map(|m| m.id).collect();
        let map = remap_ids(data, &taken, ids);
        // A file may hold traces of one slot holder in the same slot (rig meters' captures
        // filed under the imported group as it was written): the first keeps it.
        ac2_traces::meta::unique_slots(data.traces.iter_mut().map(|t| &mut t.meta));
        for (from, to) in &map {
            tracing::info!(
                "session load: measurement {from} is numbered {to} (a rig meter holds {from})"
            );
        }
        Ok(())
    }

    /// The rig logs as read, their damage noted. A directory left in place unread is
    /// never written: the meters run without logs for the run (dropping the writer, which
    /// has written nothing yet).
    fn read_rig_logs(&mut self) -> Option<crate::autosave::Restored<Vec<SavedSplLog>>> {
        let r = self.rig.meas.logs.as_ref().map(RigLogs::read)?;
        if r.held.is_some() {
            self.rig.meas.logs = None;
            self.rig_logs_held();
        }
        for d in r.damage {
            self.note_damage(d);
        }
        r.restored
    }

    /// Daemon start, before the autosave restore: the rig meters from the rig settings,
    /// with their logs from the rig log directory.
    pub(super) fn load_rig_meas(&mut self) {
        if !self.has_rig_meters() {
            // A folder of this version stays exactly as it is: rig meters put back in the
            // rig settings carry its logs on. One this build would not read as its own is
            // read as with meters (set aside or held), since a meter made later writes it.
            let there = self
                .rig
                .meas
                .logs
                .as_ref()
                .is_some_and(RigLogs::anything_there);
            if there {
                // A whole read that writes and moves nothing: a head of this version over
                // a damaged body is read as with meters (its previous copy restored).
                let current = self
                    .rig
                    .meas
                    .logs
                    .as_ref()
                    .is_some_and(|l| ac2_traces::rig_logs::read_manifest(l.dir()).is_ok());
                if !current {
                    let before = self.damaged.len();
                    self.read_rig_logs();
                    // Read only to set aside what this build would not read: with no meter,
                    // nothing of it is restored.
                    for d in &mut self.damaged[before..] {
                        d.reason = d
                            .reason
                            .replace(
                                "restored the previous manifest",
                                &format!(
                                    "the damaged {} was set aside",
                                    ac2_traces::rig_logs::MANIFEST
                                ),
                            )
                            .replace("restored from the previous copy; ", "");
                    }
                }
                // Not when the read set the folder aside whole: nothing left to find.
                if let Some(l) = self.rig.meas.logs.as_mut()
                    && l.anything_there()
                {
                    l.leave_found();
                }
            }
            return;
        }
        let saved = self.rig.meas.saved.clone();
        let before = self.damaged.len();
        let read = self.read_rig_logs();
        // A directory set aside whole says why in its damage entry.
        let found_none = self.damaged.len() == before;
        // Out while the meters load: their logs are handed over once, with where their
        // files stand.
        let mut logs = self.rig.meas.logs.take();
        let had_manifest = read.is_some();
        let (mut spl_logs, mut resume): (Vec<SavedSplLog>, Vec<SplLogOnDisk>) =
            read.map(|r| (r.data, r.logs)).unwrap_or_default();
        spl_logs.retain_mut(|l| {
            // The log's meter is the rig settings' meter of its id: its name and input.
            let meter = saved.iter().find(|m| m.id == l.info.meas);
            let spl = meter.and_then(|m| match &m.config.kind {
                MeasKind::Spl { config } => Some((m.config.name.clone(), config.input)),
                _ => None,
            });
            let Some((name, input)) = spl else {
                let file = resume
                    .iter()
                    .find(|r| r.meas == l.info.meas)
                    .map_or("-", |r| r.file.as_str());
                tracing::warn!(
                    "rig SPL log manifest names measurement {}, not a rig SPL meter in the rig \
                     settings: its log {file} is set aside, unread",
                    l.info.meas.0
                );
                return false;
            };
            l.info.name = name;
            l.info.input = input;
            true
        });
        let mut data = SessionData {
            saved_at: WallNs(wall_ns()),
            measurements: saved.iter().map(RigMeter::saved).collect(),
            spl_logs,
            traces: Vec::new(),
            walks: Vec::new(),
            plans: Vec::new(),
            remote_inputs: Vec::new(),
        };
        // What this build refuses costs only those items: the other meters' logs carry on.
        // The meters themselves come from the rig settings; a refused log's meter starts
        // a new one.
        let read_files = resume.clone();
        let (mut grids, aside) = super::load_check::salvage_rig_logs(&mut data);
        resume.retain(|r| data.spl_logs.iter().any(|l| l.info.meas == r.meas));
        let refused: Vec<(String, Option<String>)> = aside
            .reasons
            .into_iter()
            .zip(aside.log_of)
            .map(|(reason, meas)| {
                let file = meas.and_then(|m| {
                    read_files
                        .iter()
                        .find(|r| r.meas == m)
                        .map(|r| r.file.clone())
                });
                (reason, file)
            })
            .collect();
        for l in data.spl_logs {
            self.set_spl_log(l.info.meas, crate::leq_log::LeqLog::restored(l));
        }
        for sm in saved {
            let grid_id = grids.remove(&sm.id).map(|g| self.register_grid(g));
            let mut m = Measurement {
                id: sm.id,
                running: sm.running && sm.config.kind.is_job(),
                config: sm.config,
                config_rev: Rev(0),
                edit_rev: Rev(0),
                rev: Rev(0),
                grid_id,
                colour: sm.colour,
                layout: sm.layout,
                offset: Db(0.0),
                polarity: ac2_proto::model::Polarity::Normal,
                coherence_mask: None,
                phase_reference: None,
                visible: sm.visible,
                eq: Vec::new(),
            };
            self.ensure_spl_log(&m, None);
            m.config_rev = Rev(self.store.rev().0 + 1);
            self.commit(Change::Measurement(Patch::Set(m)));
        }
        let n = self.rig.meas.saved.len();
        let dir = logs
            .as_ref()
            .map_or_else(|| "-".into(), |l| l.dir().display().to_string());
        tracing::info!("{n} rig SPL meter(s) loaded from the rig settings (logs in {dir})");
        if logs.is_some() && !had_manifest && found_none {
            tracing::info!(
                "no rig SPL log manifest read in {dir}: the logs of {n} rig SPL meter(s) begin \
                 anew"
            );
        }
        let specs = self.spl_log_specs(MeasScope::Rig, &resume);
        // What the manifest written below will not name, its sweep would delete: a log of a
        // run that never wrote one, of a meter whose log is refused, or of a meter that
        // carries none on. Set aside before the write thread starts a file.
        let moved = logs
            .as_ref()
            .map(|l| l.set_aside_not_carried(&specs))
            .unwrap_or_default();
        if let Some(l) = logs.as_ref() {
            self.name_unread(l.dir(), &moved);
        }
        for (reason, file) in refused {
            let Some(f) = file else {
                // No log file lost: the meter itself comes from the rig settings, and the
                // manifest written below holds it as it is now.
                tracing::warn!("rig SPL log manifest in {dir}: {reason}; that entry not read");
                continue;
            };
            let d = crate::damage::Damage {
                kind: StateFile::SplLog,
                cause: crate::damage::Cause::Damaged,
                unread: Vec::new(),
                start_max_level: None,
                path: logs
                    .as_ref()
                    .map_or_else(|| f.clone().into(), |l| l.dir().join(&f)),
                set_aside_as: moved
                    .iter()
                    .find(|(r, _)| *r == f)
                    .map(|(_, to)| to.clone()),
                reason: format!("{reason}; set aside, the meter starts a new log"),
            };
            d.log();
            self.note_damage(d);
        }
        if let Some(l) = logs.as_mut() {
            l.restored(specs);
        }
        self.rig.meas.logs = logs;
        // The manifest read may not name the meters now logging (none read, entries dropped,
        // settings edited in the rig file): it is written now, so the next start finds
        // every log, whether or not anything changes while this daemon runs.
        self.rig_logs_changed();
    }

    /// What the rig log directory's manifest names as of now: the rig meters and their logs.
    fn rig_logs_manifest(&self) -> crate::autosave::RigLogsFingerprint {
        (self.rig_meter_ids(), self.spl_log_ids(MeasScope::Rig))
    }

    /// The measurements or their logs changed: the rig log directory follows.
    pub(super) fn rig_logs_changed(&mut self) {
        if self.rig.meas.logs.is_none() {
            return;
        }
        let fp = self.rig_logs_manifest();
        let specs = self.spl_log_specs(MeasScope::Rig, &[]);
        if let Some(l) = self.rig.meas.logs.as_mut() {
            l.changed(fp, specs);
        }
    }

    /// A rig meter's log ended: its write thread puts it on disk whole and sets it aside.
    pub(super) fn rig_log_ended(&self, log: LogSpec, next: Option<LogSpec>) {
        if let Some(l) = &self.rig.meas.logs {
            l.log_ended(log, next);
        }
    }

    /// Shutdown: the rig meters' logs reach the disk.
    pub(super) fn finish_rig_logs(&mut self) {
        self.rig_logs_changed();
        if let Some(l) = self.rig.meas.logs.as_mut() {
            l.finish();
        }
    }

    /// `rig.monitor_at_start`.
    pub(super) fn rig_monitor_at_start(
        &mut self,
        base: Rev,
        on: bool,
    ) -> Result<ReplyBody, ProtoError> {
        self.rig_base(base)?;
        if self.store.state().rig.monitor_at_start == on {
            return Ok(ReplyBody::Ack {
                rev: self.store.rev(),
            });
        }
        // Turned on with the audio open: that is the device to come back to.
        let stream = match self.open_config() {
            Some(c) if on && self.has_rig_meters() => Some(c),
            _ => self.rig.meas.stream.clone(),
        };
        self.persist_rig(&RigSettings {
            monitor_at_start: on,
            monitor_stream: stream.clone(),
            ..self.rig_settings_now()
        })?;
        self.rig.meas.stream = stream;
        let rev = self.commit_rig(|r| r.monitor_at_start = on);
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "monitor at start {}",
            if on { "on" } else { "off" }
        );
        Ok(ReplyBody::Ack { rev })
    }

    /// The configuration the open stream was opened with by a client (never a replay).
    pub(super) fn open_config(&self) -> Option<StreamConfig> {
        self.stream
            .as_ref()
            .filter(|rt| rt.open.replay.is_none())
            .map(|rt| rt.open.config.clone())
    }

    /// `stream.open`: warns when rig meters move to another device, records the
    /// configuration for the monitor at start.
    pub(super) fn rig_stream_open(
        &mut self,
        client: &Peer,
        config: StreamConfig,
    ) -> Result<ReplyBody, ProtoError> {
        let moved = self.has_rig_meters()
            && self.open_config().is_some_and(|old| {
                old.backend != config.backend || old.input_device != config.input_device
            });
        let r = self.stream_open(client, config.clone())?;
        if moved {
            tracing::warn!(
                "stream.open on another device while {} rig SPL meter(s) run: they meter its \
                 inputs from now on",
                self.rig.meas.saved.len()
            );
            self.reply_warnings.push(Warning::RigMonitorMoved {
                meas: self.rig_meter_ids(),
            });
        }
        self.rig.meas.retry = None;
        if self.store.state().rig.monitor_at_start
            && self.has_rig_meters()
            && self.rig.meas.stream.as_ref() != Some(&config)
        {
            let s = RigSettings {
                monitor_stream: Some(config.clone()),
                ..self.rig_settings_now()
            };
            match self.persist_rig(&s) {
                Ok(()) => self.rig.meas.stream = Some(config),
                Err(e) => tracing::warn!("monitor at start: stream not recorded: {}", e.msg),
            }
        }
        Ok(r)
    }

    /// `stream.close` is about to end the audio the rig meters meter.
    pub(super) fn rig_stream_closing(&mut self) {
        self.rig.meas.retry = None;
        if self.has_rig_meters() && (self.stream.is_some() || self.audio_recovery.is_some()) {
            tracing::warn!(
                "stream.close: {} rig SPL meter(s) stop metering until a stream opens again",
                self.rig.meas.saved.len()
            );
            self.reply_warnings.push(Warning::RigMonitorBlind {
                meas: self.rig_meter_ids(),
            });
        }
    }

    /// Daemon start, after the autosave restore: with the monitor at start on, reopens the
    /// recorded device capture-only.
    pub(super) fn start_rig_monitor(&mut self) {
        if !self.store.state().rig.monitor_at_start {
            return;
        }
        if !self.has_rig_meters() {
            tracing::info!("monitor at start: no rig SPL meters; the audio stays closed");
            return;
        }
        if self.rig.meas.stream.is_none() {
            tracing::info!(
                "monitor at start: no stream recorded yet (one is, at the next stream.open); \
                 the audio stays closed"
            );
            return;
        }
        self.monitor_open(1);
    }

    /// Whether the monitor at start would open the audio now: on, with rig meters and a
    /// stream recorded.
    pub(super) fn monitor_applies(&self) -> bool {
        self.store.state().rig.monitor_at_start
            && self.has_rig_meters()
            && self.rig.meas.stream.is_some()
    }

    /// Attempt `attempt` of the monitor at start to open the audio; deferred while a
    /// client's device preview is open, which an open would close.
    pub(super) fn monitor_open(&mut self, attempt: u32) {
        self.rig.meas.retry = None;
        if self.previewing() {
            // Not an attempt: the device may be there, and the backoff stays where it was.
            tracing::debug!("monitor at start: a device preview is open; next look in 1 s");
            self.rig.meas.retry = Some((Instant::now() + Duration::from_secs(1), attempt));
            return;
        }
        if let Err(e) = self.monitor_try() {
            let wait = recovery::backoff(attempt);
            tracing::warn!(
                "monitor at start: attempt {attempt} to open the audio failed: {}; next in {} s",
                e.msg,
                wait.as_secs()
            );
            self.rig.meas.retry = Some((Instant::now() + wait, attempt + 1));
        }
    }

    /// One open of the recorded stream capture-only, said in the journal when it opens.
    pub(super) fn monitor_try(&mut self) -> Result<(), ProtoError> {
        let Some(cfg) = self.rig.meas.stream.as_ref().map(capture_only) else {
            return Err(invalid("no stream recorded"));
        };
        let s = self.open_stream(&super::resume::daemon_peer(), cfg, None)?;
        self.rig.resume.opener = super::resume::Opener::Monitor;
        let dev = s
            .open
            .as_ref()
            .map_or_else(String::new, |o| format!("{:?}", o.input_device));
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "monitor at start: audio opened capture-only on {dev} (no outputs, the generator \
             disarmed); {} rig SPL meter(s) metering",
            self.rig.meas.saved.len()
        );
        Ok(())
    }

    /// When the control loop must wake for an attempt to open the audio at start.
    pub(super) fn rig_due(&self) -> Option<Instant> {
        let monitor = self.rig.meas.retry.map(|(at, _)| at);
        [monitor, self.resume_due()].into_iter().flatten().min()
    }

    /// The rig log directory, while its writer runs.
    pub(super) fn rig_logs_dir(&self) -> Option<std::path::PathBuf> {
        self.rig.meas.logs.as_ref().map(|l| l.dir().to_owned())
    }

    /// The next attempt to open the audio at start, when due and no stream came meanwhile.
    pub(super) fn rig_tick(&mut self, now: Instant) {
        self.resume_tick(now);
        self.note_late_set_asides();
        let Some((at, attempt)) = self.rig.meas.retry else {
            return;
        };
        if self.stream.is_some() || self.audio_recovery.is_some() {
            self.rig.meas.retry = None;
        } else if now >= at {
            self.monitor_open(attempt);
        }
    }
}

/// Renumbers the measurements of `data` whose ids are `taken`, from the counter on (past every
/// id taken or in `data`), and every reference to them. Returns what moved where.
pub(super) fn remap_ids(
    data: &mut SessionData,
    taken: &BTreeSet<MeasId>,
    counter: &mut super::ids::Ids,
) -> Vec<(MeasId, MeasId)> {
    let ids: BTreeSet<MeasId> = data.measurements.iter().map(|m| m.id).collect();
    let mut map = HashMap::new();
    for id in ids.iter().filter(|i| taken.contains(i)) {
        loop {
            let c = counter.meas_candidate();
            if !taken.contains(&c) && !ids.contains(&c) {
                map.insert(*id, c);
                break;
            }
        }
    }
    if map.is_empty() {
        return Vec::new();
    }
    let re = |id: &mut MeasId| {
        if let Some(n) = map.get(id) {
            *id = *n;
        }
    };
    let owner = |o: &mut TraceOwner| {
        if let TraceOwner::Meas { meas } = o {
            re(meas);
        }
    };
    let expr = |e: &mut MathExpr| {
        let ops: Vec<&mut Operand> = match e {
            MathExpr::Binary { a, b, .. } | MathExpr::Align { a, b, .. } => vec![a, b],
            MathExpr::Average { of, .. } => of.iter_mut().collect(),
        };
        for o in ops {
            if let Operand::Meas { meas } | Operand::Eq { meas, .. } = o {
                re(meas);
            }
        }
    };
    for m in &mut data.measurements {
        re(&mut m.id);
        if let MeasKind::Math { config } = &mut m.config.kind {
            owner(&mut config.owner);
            expr(&mut config.expr);
        }
        // A pane reference of this rig naming a moved measurement named it in the file,
        // where no rig meter held that id; one naming an id the file has no measurement of
        // names a rig meter of this rig and stays. Another rig's references are that rig's
        // ids, which this load does not move. Walks and traces keep their ids on a load. A
        // phase reference moves with the measurement it names; one naming what the file does
        // not hold is dropped after ([`super::files`]): a rig meter has no phase.
        if let Some(ac2_proto::model::CurveRef::Live { meas }) = &mut m.phase_reference {
            re(meas);
        }
        for c in m.layout.iter_mut().flat_map(|l| l.contents_mut()) {
            match c {
                PaneContent::Curves { entries } => {
                    for e in entries.iter_mut().filter(|e| e.rig == RigRef::ThisRig) {
                        if let EntryRef::Group { meas } | EntryRef::Live { meas } = &mut e.what {
                            re(meas);
                        }
                    }
                }
                PaneContent::Meter {
                    rig: RigRef::ThisRig,
                    meas,
                } => re(meas),
                PaneContent::Nothing
                | PaneContent::Meter { .. }
                | PaneContent::Inputs { .. }
                | PaneContent::Pair { .. }
                | PaneContent::Walk { .. } => {}
            }
        }
    }
    for t in &mut data.traces {
        owner(&mut t.meta.edit.owner);
        match &mut t.meta.source {
            TraceSource::Captured { meas, .. }
            | TraceSource::Sweep { meas, .. }
            | TraceSource::Eq { meas, .. } => re(meas),
            TraceSource::Math { meas, expr: e, .. } => {
                re(meas);
                expr(e);
            }
            _ => {}
        }
    }
    for l in &mut data.spl_logs {
        re(&mut l.info.meas);
    }
    for w in &mut data.walks {
        for m in &mut w.mics {
            re(&mut m.meas);
        }
        if let Some(a) = &mut w.average {
            re(a);
        }
        for p in &mut w.points {
            re(&mut p.mic.meas);
        }
    }
    let mut moved: Vec<_> = map.into_iter().collect();
    moved.sort();
    moved
}

/// A session holds session measurements only: the rig meters are the rig settings'.
pub(super) fn check_session_scope(m: &SavedMeasurement) -> Result<(), ProtoError> {
    if m.config.scope == MeasScope::Rig {
        return Err(invalid(format!(
            "measurement {} is a rig meter: a session holds session measurements only",
            m.id
        )));
    }
    Ok(())
}
