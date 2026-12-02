//! Resume stream at start (`rig.resume_stream_at_start`): a restarted daemon reopens the
//! stream a client had open when it stopped, outputs, loopback and remote inputs included,
//! so the restored measurements run with no step by a person.
//!
//! What is resumed is decided while the daemon runs, never at its stop: a stop may be a
//! power cut. With the setting on, the rig settings file holds the stream a client has open
//! now, as it opened (backend, devices, rate and buffer resolved: a default resolves anew
//! at each open and could land on a device nobody chose). A close is written before the
//! stream closes; an open after it opens. A write that fails leaves the change in force
//! for this run, says so in the reply and in the state (what the file still holds), and is
//! tried again every second. Streams the daemon opens itself (the monitor's, the resume's)
//! are never stored.
//!
//! The resume opens exactly what is stored or nothing with outputs, and only within
//! [`crate::config::RESUME_WINDOW`] of the daemon's start: a stream that does not open as
//! stored is tried again on the recovery backoff until then (deferred while a client's
//! device preview is open), and given up for the run after: an unattended open much later
//! would surprise whoever is at the rig by then. Where the monitor at start applies its capture-only
//! open stands in at once. The generator is disarmed as at every start (a session never
//! holds it armed), and the system max level is the one the start computed before anything
//! opened.

use std::time::{Duration, Instant};

use ac2_proto::model::{DeviceSelector, OpenStream, ResumeProgress, StreamConfig};
use ac2_proto::units::{ClientId, Rev, StreamEpoch, WallNs};
use ac2_proto::{ProtoError, ReplyBody, Warning};

use super::{Change, Control, recovery};
use crate::rig::RigSettings;
use crate::route::Peer;

/// How often a change that could not be written is tried again.
const WRITE_AGAIN: Duration = Duration::from_secs(1);

/// The setting and the stream to resume, as kept in force or as on disk.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Kept {
    pub(crate) on: bool,
    pub(crate) stream: Option<StreamConfig>,
}

/// Resume stream at start for this run.
pub(crate) struct ResumeRun {
    /// In force: what every write of the rig settings writes.
    pub(crate) wanted: Kept,
    /// What the file holds, as last read or written.
    disk: Kept,
    /// Why the last write of `wanted` failed, while it differs from `disk`.
    not_stored: Option<String>,
    /// When to write `wanted` again.
    write_at: Option<Instant>,
    /// The stream open (or being reopened) was opened by the daemon itself (monitor at
    /// start, the resume, its stand-in): never stored.
    pub(crate) daemon_opened: bool,
    /// The next attempt to reopen the stored stream, and its number.
    retry: Option<(Instant, u32)>,
    /// No attempt after this.
    window_end: Instant,
    /// Shown in `rig.resume_progress`.
    progress: ResumeProgress,
}

impl ResumeRun {
    /// `window`: how long after now a stored stream that does not open is tried again.
    pub(crate) fn new(saved: &RigSettings, window: Duration) -> Self {
        let kept = Kept {
            on: saved.resume_at_start,
            stream: saved.resume_stream.clone(),
        };
        Self {
            wanted: kept.clone(),
            disk: kept,
            not_stored: None,
            write_at: None,
            daemon_opened: false,
            retry: None,
            window_end: Instant::now() + window,
            progress: ResumeProgress::Idle,
        }
    }
}

/// The stream a restart reopens with `saved` on disk.
pub(super) fn reopens(saved: &RigSettings) -> Option<StreamConfig> {
    saved
        .resume_at_start
        .then(|| saved.resume_stream.clone())
        .flatten()
}

/// The daemon itself, as the opener of the streams it opens at start.
pub(super) fn daemon_peer() -> Peer {
    Peer::Local(ClientId("ac2d".into()))
}

/// `cfg` in a few words for the journal.
fn short(cfg: &StreamConfig) -> String {
    let dev = |d: &DeviceSelector| match d {
        DeviceSelector::Default => "default device".to_owned(),
        DeviceSelector::Id { id } => id.0.clone(),
    };
    let mut s = dev(&cfg.input_device);
    if cfg.output_channels > 0 && cfg.output_device != cfg.input_device {
        s += &format!(" (out: {})", dev(&cfg.output_device));
    }
    s += &format!(
        ", {} input(s), {} output(s)",
        cfg.input_channels.len(),
        cfg.output_channels
    );
    if let Some(l) = cfg.loopback {
        s += &format!(", loopback out {} → in {}", l.output + 1, l.input + 1);
    }
    if !cfg.remote_inputs.is_empty() {
        s += &format!(", {} remote input(s)", cfg.remote_inputs.len());
    }
    s
}

/// `at` on the wall clock.
fn wall_at(at: Instant) -> WallNs {
    let left = at.saturating_duration_since(Instant::now());
    WallNs(crate::util::wall_ns() + u64::try_from(left.as_nanos()).unwrap_or(u64::MAX))
}

impl Control {
    /// Which stream is open: its epoch, and whether one is open or being reopened. A
    /// client's command that leaves it alike opened and closed nothing.
    pub(super) fn stream_mark(&self) -> (StreamEpoch, bool) {
        (
            self.epoch(),
            self.stream.is_some() || self.audio_recovery.is_some(),
        )
    }

    /// The live stream a client opened, open now or being reopened after its audio
    /// stopped, as it opened; `None` for none, a replay or one the daemon opened.
    fn client_held(&self) -> Option<StreamConfig> {
        if self.rig.resume.daemon_opened {
            return None;
        }
        self.stream
            .as_ref()
            .map(|rt| &rt.open)
            .or_else(|| self.audio_recovery.as_ref().map(recovery::Recovery::open))
            .filter(|o| o.replay.is_none())
            .map(OpenStream::as_opened)
    }

    /// The resume's part of the rig as the state shows it, committed when it changed:
    /// it is not a setting a client sets, so `rig.rev` stays.
    fn publish_resume(&mut self) {
        let r = &self.rig.resume;
        let stream = r.disk.on.then(|| r.disk.stream.clone()).flatten();
        let (not_stored, progress) = (r.not_stored.clone(), r.progress.clone());
        let now = &self.store.state().rig;
        if now.resume_stream == stream
            && now.resume_not_stored == not_stored
            && now.resume_progress == progress
        {
            return;
        }
        let mut rig = now.clone();
        rig.resume_stream = stream;
        rig.resume_not_stored = not_stored;
        rig.resume_progress = progress;
        self.commit(Change::Rig(rig));
    }

    /// Keeps `k` in force and writes it unless the file holds it already. A failed write
    /// keeps the change in force, marks it not stored (written again on the tick) and
    /// returns the reason.
    fn store_resume(&mut self, k: Kept) -> Result<(), String> {
        self.rig.resume.wanted = k;
        let r = &self.rig.resume;
        if r.wanted == r.disk && r.not_stored.is_none() {
            return Ok(());
        }
        let what = r
            .wanted
            .stream
            .as_ref()
            .filter(|_| r.wanted.on)
            .map_or_else(|| "nothing to resume".to_owned(), short);
        let out = match self.rig.settings.persist(&self.rig_settings_now()) {
            Ok(()) => {
                tracing::info!("resume stream at start: stored {what}");
                self.rig.resume.disk = self.rig.resume.wanted.clone();
                self.rig.resume.not_stored = None;
                self.rig.resume.write_at = None;
                Ok(())
            }
            Err(e) => {
                tracing::error!(
                    "resume stream at start: {what} not stored ({}): until it is, a \
                     restart reopens what the file holds; written again every second",
                    e.msg
                );
                self.rig.resume.not_stored = Some(e.msg.clone());
                self.rig.resume.write_at = Some(Instant::now() + WRITE_AGAIN);
                Err(e.msg)
            }
        };
        self.publish_resume();
        out
    }

    /// [`Self::store_resume`] for a client's command: a failed write is a reply warning.
    fn store_for_client(&mut self, k: Kept) {
        if let Err(error) = self.store_resume(k) {
            self.reply_warnings.push(Warning::ResumeNotStored { error });
        }
    }

    /// Ends this run's attempts to reopen the stored stream (a client opened, closed or
    /// turned the setting off).
    fn end_attempts(&mut self) {
        self.rig.resume.retry = None;
        if matches!(self.rig.resume.progress, ResumeProgress::Waiting { .. }) {
            self.rig.resume.progress = ResumeProgress::Idle;
            self.publish_resume();
        }
    }

    /// `rig.resume_stream_at_start`. On keeps the stream a client has open now (if any) as
    /// the one to resume and opens nothing; off forgets the stored stream and ends a
    /// resume's attempts. A write that fails keeps the change in force and warns.
    pub(super) fn rig_resume_stream_at_start(
        &mut self,
        base: Rev,
        on: bool,
    ) -> Result<ReplyBody, ProtoError> {
        self.rig_base(base)?;
        if self.store.state().rig.resume_stream_at_start == on {
            return Ok(ReplyBody::Ack {
                rev: self.store.rev(),
            });
        }
        if !on {
            self.end_attempts();
        }
        let stream = if on { self.client_held() } else { None };
        let what = stream.as_ref().map(short);
        self.commit_rig(|r| r.resume_stream_at_start = on);
        self.store_for_client(Kept { on, stream });
        match (on, what) {
            (true, Some(w)) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start on: a restart reopens the stream open now ({w})"
            ),
            (true, None) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start on: no stream a client opened is open, so nothing \
                 to resume until one is"
            ),
            (false, _) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start off: the stored stream is forgotten"
            ),
        }
        Ok(ReplyBody::Ack {
            rev: self.store.rev(),
        })
    }

    /// Before a client's `stream.close` or `stream.replay` ends the live stream: nothing
    /// to resume, on disk before the stream closes.
    pub(super) fn resume_forget(&mut self) {
        self.end_attempts();
        if self.rig.resume.wanted.on && self.rig.resume.wanted.stream.is_some() {
            self.store_for_client(Kept {
                on: true,
                stream: None,
            });
        }
    }

    /// After a client's `stream.open`, `stream.replay` or session load (whether it
    /// succeeded or not; `mark`: [`Self::stream_mark`] before it): with the resume on, the
    /// stream to resume becomes the one the client has open now, or none. A command that
    /// opened and closed nothing changes nothing, nor does one that left the daemon's own
    /// stream open.
    pub(super) fn resume_follow(&mut self, mark: (StreamEpoch, bool)) {
        let changed = self.stream_mark() != mark;
        if changed {
            self.end_attempts();
        }
        if !self.rig.resume.wanted.on {
            return;
        }
        let live = self.stream_mark().1;
        if (live && self.rig.resume.daemon_opened) || (!live && !changed) {
            return;
        }
        let stream = self.client_held();
        self.store_for_client(Kept { on: true, stream });
    }

    /// Daemon start, after the autosave restore: reopens the stored stream with the resume
    /// on, else (or when there is nothing to resume) what the monitor at start opens.
    pub(super) fn start_audio(&mut self) {
        let r = &self.rig.resume;
        if !r.wanted.on {
            self.start_rig_monitor();
            return;
        }
        if r.wanted.stream.is_none() {
            tracing::info!(
                "resume stream at start: nothing to resume (closed by a client, or none \
                 opened since the setting was turned on)"
            );
            self.start_rig_monitor();
            return;
        }
        // A close this run makes must be kept, or the next start reopens what the operator
        // closed: the file is written once before anything opens.
        if let Err(e) = self.rig.settings.persist(&self.rig_settings_now()) {
            tracing::warn!(
                target: crate::AUDIT_TARGET,
                "resume stream at start: the stored stream is not reopened: the rig settings \
                 cannot be written ({}), so a close would not be kept",
                e.msg
            );
            self.start_rig_monitor();
            self.rig.resume.progress = ResumeProgress::NotResumed {
                error: format!("the rig settings cannot be written ({})", e.msg),
                capture_only: self.stream.is_some(),
            };
            self.publish_resume();
            return;
        }
        self.resume_open(1);
    }

    /// Opens the stored stream if it opens as stored; anything else it opened is closed.
    fn resume_try(&mut self, cfg: &StreamConfig) -> Result<(), String> {
        let opened = self
            .open_stream(&daemon_peer(), cfg.clone(), None)
            .map_err(|e| e.msg)?;
        match opened.open.as_ref().map(OpenStream::as_opened) {
            Some(o) if o == *cfg => {
                self.rig.resume.daemon_opened = true;
                Ok(())
            }
            other => {
                self.stream_close(&daemon_peer());
                Err(format!(
                    "it opened as {} instead",
                    other.as_ref().map_or_else(|| "nothing".to_owned(), short)
                ))
            }
        }
    }

    /// Whether a client's device preview is open or opening: never closed from here.
    fn previewing(&self) -> bool {
        self.preview.is_some() || self.pending.preview.is_some()
    }

    /// Attempt `attempt` to reopen the stored stream whole; failing, the monitor at start's
    /// capture-only open stands in where it applies, else the next attempt is scheduled
    /// within the window. Deferred while a client's device preview is open.
    fn resume_open(&mut self, attempt: u32) {
        self.rig.resume.retry = None;
        let Some(cfg) = self.rig.resume.wanted.stream.clone() else {
            return;
        };
        let what = short(&cfg);
        let tried = if self.previewing() {
            Err("a device preview is open".to_owned())
        } else {
            self.resume_try(&cfg)
        };
        let failed = match tried {
            Ok(()) => {
                let late = if attempt > 1 {
                    format!(" (the device came at attempt {attempt})")
                } else {
                    String::new()
                };
                tracing::info!(
                    target: crate::AUDIT_TARGET,
                    "resume stream at start: reopened the stored stream ({what}){late}; the \
                     generator disarmed, nothing playing; the restored measurements run"
                );
                self.rig.resume.progress = ResumeProgress::Idle;
                self.publish_resume();
                return;
            }
            Err(e) => e,
        };
        if self.monitor_applies() && !self.previewing() {
            match self.monitor_try() {
                Ok(()) => {
                    tracing::warn!(
                        "resume stream at start: the stored stream ({what}) does not open as \
                         stored: {failed}; metering capture-only instead (monitor at start); \
                         the stored stream is kept for the next start"
                    );
                    self.rig.resume.progress = ResumeProgress::NotResumed {
                        error: failed,
                        capture_only: true,
                    };
                    self.publish_resume();
                    return;
                }
                Err(m) => tracing::warn!(
                    "resume stream at start: the monitor at start's capture-only open failed \
                     too: {}",
                    m.msg
                ),
            }
        }
        let end = self.rig.resume.window_end;
        let now = Instant::now();
        if now >= end {
            self.resume_give_up(failed);
            return;
        }
        let at = (now + recovery::backoff(attempt)).min(end);
        tracing::warn!(
            "resume stream at start: attempt {attempt}: the stored stream ({what}) does not \
             open as stored: {failed}; nothing else with outputs is opened; next attempt in \
             {} s, none after {} s from the start",
            at.saturating_duration_since(now).as_secs(),
            self.s.resume_window.as_secs()
        );
        self.rig.resume.retry = Some((at, attempt + 1));
        self.rig.resume.progress = ResumeProgress::Waiting {
            until: wall_at(end),
            error: failed,
        };
        self.publish_resume();
    }

    /// The stored stream did not open within the window: given up for this run, kept for
    /// the next start.
    fn resume_give_up(&mut self, error: String) {
        let what = (self.rig.resume.wanted.stream.as_ref()).map_or_else(String::new, short);
        tracing::warn!(
            target: crate::AUDIT_TARGET,
            "resume stream at start: given up: the stored stream ({what}) did not open within \
             {} s of the start: {error}; open the stream by hand",
            self.s.resume_window.as_secs()
        );
        self.rig.resume.retry = None;
        self.rig.resume.progress = ResumeProgress::NotResumed {
            error,
            capture_only: false,
        };
        self.publish_resume();
    }

    /// When the control loop must wake for the resume: an attempt, or a write again.
    pub(super) fn resume_due(&self) -> Option<Instant> {
        let r = &self.rig.resume;
        [r.retry.map(|(at, _)| at), r.write_at]
            .into_iter()
            .flatten()
            .min()
    }

    /// A write again of a change not stored, and the next attempt, when due.
    pub(super) fn resume_tick(&mut self, now: Instant) {
        if self.rig.resume.write_at.is_some_and(|at| now >= at) {
            let k = self.rig.resume.wanted.clone();
            if self.store_resume(k).is_ok() {
                tracing::info!(
                    target: crate::AUDIT_TARGET,
                    "resume stream at start: the change not stored before is stored now"
                );
            }
        }
        let Some((at, attempt)) = self.rig.resume.retry else {
            return;
        };
        if self.stream_mark().1 {
            self.end_attempts();
        } else if now >= self.rig.resume.window_end {
            let error = match &self.rig.resume.progress {
                ResumeProgress::Waiting { error, .. } => error.clone(),
                _ => "it did not open".to_owned(),
            };
            self.resume_give_up(error);
        } else if now >= at {
            self.resume_open(attempt);
        }
    }
}
