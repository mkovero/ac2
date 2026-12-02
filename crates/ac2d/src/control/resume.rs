//! Resume stream at start (`rig.resume_stream_at_start`): a restarted daemon reopens the
//! stream a client had open when it stopped, outputs, loopback and remote inputs included,
//! so the restored measurements run with no step by a person.
//!
//! What is resumed is decided while the daemon runs, never at its stop: a stop may be a
//! power cut. With the setting on, every `stream.open`, `stream.replay` and `stream.close`
//! of a client leaves the rig settings holding the stream open after it (none after a
//! close, a replay or an open that failed and left nothing open), on disk before the reply.
//! The stream the daemon opens itself (the monitor's, the resume's) records nothing.
//!
//! The resume opens exactly what is stored or nothing with outputs: when it does not open
//! as stored (device gone, fewer channels, backend error) the start falls back to the
//! monitor at start's capture-only open where that applies, else leaves the audio closed,
//! and tries the stored stream again on the recovery backoff until a stream is open. The
//! generator is disarmed as at every start (a session never holds it armed), and the
//! system max level is the one the start computed before anything opened.

use std::time::Instant;

use ac2_proto::model::StreamConfig;
use ac2_proto::units::{ClientId, Rev};
use ac2_proto::{ProtoError, ReplyBody};

use super::{Control, recovery};
use crate::rig::RigSettings;
use crate::route::Peer;

/// Which open a start retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartOpen {
    /// The monitor at start's capture-only open.
    Monitor,
    /// The stored stream, whole.
    Resume,
}

/// The daemon itself, as the opener of the streams it opens at start.
pub(super) fn daemon_peer() -> Peer {
    Peer::Local(ClientId("ac2d".into()))
}

/// `cfg` in a few words for the journal: device, channel counts, loopback, remote inputs.
fn short(cfg: &StreamConfig) -> String {
    let mut s = format!(
        "{:?}, {} input(s), {} output(s)",
        cfg.input_device,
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

impl Control {
    /// The live stream open now or being reopened after its audio stopped, as a client
    /// opened it; `None` for none or a replay.
    fn held_config(&self) -> Option<StreamConfig> {
        self.open_config().or_else(|| {
            self.audio_recovery
                .as_ref()
                .map(recovery::Recovery::open)
                .filter(|o| o.replay.is_none())
                .map(|o| o.config.clone())
        })
    }

    /// `rig.resume_stream_at_start`. On keeps the stream open now (if any) as the one to
    /// resume and opens nothing; off forgets the stored stream and ends a resume's attempts.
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
        let stream = if on { self.held_config() } else { None };
        self.rig.settings.persist(&RigSettings {
            resume_at_start: on,
            resume_stream: stream.clone(),
            ..self.rig_settings_now()
        })?;
        if !on && matches!(self.rig.meas.retry, Some((_, _, StartOpen::Resume))) {
            self.rig.meas.retry = None;
        }
        let what = stream.as_ref().map(short);
        let rev = self.commit_rig(|r| {
            r.resume_stream_at_start = on;
            r.resume_stream = stream;
        });
        match (on, what) {
            (true, Some(w)) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start on: a restart reopens the stream open now ({w})"
            ),
            (true, None) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start on: no stream open, so nothing to resume until one is \
                 opened"
            ),
            (false, _) => tracing::info!(
                target: crate::AUDIT_TARGET,
                "resume stream at start off: the stored stream is forgotten"
            ),
        }
        Ok(ReplyBody::Ack { rev })
    }

    /// After a client's `stream.open`, `stream.replay` or `stream.close` (whether it
    /// succeeded or not): with the resume on, the stream to resume becomes the one open
    /// now, or none. Stored before the reply goes out, so a power cut a moment later
    /// resumes it; a write that fails leaves the change in force for this run and says
    /// that the next start may differ.
    pub(super) fn resume_follow(&mut self) {
        if !self.store.state().rig.resume_stream_at_start {
            return;
        }
        let now = self.held_config();
        if self.store.state().rig.resume_stream == now {
            return;
        }
        let s = RigSettings {
            resume_stream: now.clone(),
            ..self.rig_settings_now()
        };
        let what = now
            .as_ref()
            .map_or_else(|| "nothing to resume".to_owned(), short);
        match self.rig.settings.persist(&s) {
            Ok(()) => tracing::info!("resume stream at start: stored {what}"),
            Err(e) => tracing::error!(
                "resume stream at start: {what} not stored ({}): the next start may reopen \
                 the stream stored before",
                e.msg
            ),
        }
        self.commit_rig(|r| r.resume_stream = now);
    }

    /// Daemon start, after the autosave restore: reopens the stored stream with the resume
    /// on, else (or when there is nothing to resume) what the monitor at start opens.
    pub(super) fn start_audio(&mut self) {
        let rig = &self.store.state().rig;
        if rig.resume_stream_at_start {
            if rig.resume_stream.is_none() {
                tracing::info!(
                    "resume stream at start: nothing to resume (closed by a client, or none \
                     opened since the setting was turned on)"
                );
            } else if let Err(e) = self.rig.settings.check() {
                // A close this run makes could not be stored: the next start would reopen
                // what the operator closed.
                tracing::warn!(
                    "resume stream at start: the stored stream is not reopened: the rig \
                     settings cannot be written ({})",
                    e.msg
                );
            } else {
                self.resume_open(1);
                return;
            }
        }
        self.start_rig_monitor();
    }

    /// Attempt `attempt` to reopen the stored stream whole; failing, the monitor at start's
    /// capture-only open stands in where it applies, else the next attempt is scheduled.
    pub(super) fn resume_open(&mut self, attempt: u32) {
        self.rig.meas.retry = None;
        let Some(cfg) = self.store.state().rig.resume_stream.clone() else {
            return;
        };
        let what = short(&cfg);
        let failed = match self.open_stream(&daemon_peer(), cfg, None) {
            Ok(_) => {
                tracing::info!(
                    target: crate::AUDIT_TARGET,
                    "resume stream at start: reopened the stored stream ({what}); the \
                     generator disarmed, nothing playing; the restored measurements run"
                );
                return;
            }
            Err(e) => e.msg,
        };
        if self.monitor_applies() {
            match self.monitor_try() {
                Ok(()) => {
                    tracing::warn!(
                        "resume stream at start: the stored stream ({what}) does not open as \
                         stored: {failed}; metering capture-only instead (monitor at start); \
                         the stored stream is kept for the next start"
                    );
                    return;
                }
                Err(m) => tracing::warn!(
                    "resume stream at start: the monitor at start's capture-only open failed \
                     too: {}",
                    m.msg
                ),
            }
        }
        let wait = recovery::backoff(attempt);
        tracing::warn!(
            "resume stream at start: attempt {attempt}: the stored stream ({what}) does not \
             open as stored: {failed}; nothing else with outputs is opened; next attempt in {} s",
            wait.as_secs()
        );
        self.rig.meas.retry = Some((Instant::now() + wait, attempt + 1, StartOpen::Resume));
    }
}
