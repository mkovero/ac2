//! Stream commands: open, close, reopen, preview, detection, and per-input calibration refresh.

use std::sync::Arc;
use std::time::Instant;

use ac2_audio::Backend;
use ac2_proto::event::{Change, Patch};
use ac2_proto::model::{
    Availability, BackendInfo, GenAction, Measurement, Stream, StreamConfig, SweepFailure,
};
use ac2_proto::units::{Dbfs, LeaseToken, Rev, Seconds, StreamEpoch};
use ac2_proto::{ProtoError, ReplyBody};

use crate::conv;
use crate::preview::Preview;
use crate::route::Peer;
use crate::stream::{self, Runtime};
use crate::util::{internal, invalid, missing, refused};

use super::{
    Control, ControlMsg, PendingReply, PreviewKey, PreviewOpening, delay_samples, recovery,
};

impl Control {
    pub(super) fn stream_open(
        &mut self,
        client: &Peer,
        mut config: StreamConfig,
    ) -> Result<ReplyBody, ProtoError> {
        if config.backend == Some(ac2_proto::model::BackendKind::Replay) {
            return Err(invalid("a recording is played with stream.replay"));
        }
        // Refused when the operator opens the stream only: one the daemon reopens on its
        // own (monitor at start, after a power cut) keeps its remote inputs, and the joiner
        // reports why one gives no audio.
        self.check_remote_inputs(&config)?;
        // Only an operator's open names the loopback afresh; a stored stream (resume) keeps
        // the set it was stored with, the loopback's output disabled by hand included.
        stream::normalise(&mut config);
        self.open_stream(client, config, None)
            .map(ReplyBody::Stream)
    }

    /// Opens a stream on `config` (a replay of `replay`, on the replay backend).
    pub(super) fn open_stream(
        &mut self,
        client: &Peer,
        config: StreamConfig,
        replay: Option<ac2_proto::model::ReplayInfo>,
    ) -> Result<Stream, ProtoError> {
        stream::validate(&config)?;
        let backend = self.backend_for(config.backend)?;
        let blocked = Instant::now();
        // The preview may hold the very device the stream is about to open.
        if let Err(e) = self.close_preview() {
            self.excuse_blocked(blocked);
            return Err(e);
        }
        if self.stream.is_some() || self.audio_recovery.is_some() {
            self.stream_close(client);
        }
        let epoch = StreamEpoch(self.epoch().0 + 1);
        let rt = Runtime::open(
            &*backend,
            &config,
            self.s.limits(),
            epoch,
            self.s.to_self.clone(),
            self.s.fps,
            self.replay_marks.clone(),
        );
        self.excuse_blocked(blocked);
        let mut rt = match rt {
            Ok(rt) => rt,
            Err(e) => {
                tracing::warn!("stream open failed: {}", e.msg);
                return Err(e);
            }
        };
        rt.open.replay = replay;
        rt.restore_links(&self.spare_links, &mut self.output_links);
        let s = Stream {
            epoch,
            open: Some(rt.open.clone()),
            stopped: None,
        };
        self.stream = Some(rt);
        self.commit(Change::Stream(s.clone()));
        self.after_open();
        self.release_replay();
        Ok(s)
    }

    /// Stops what runs on a stream about to close: the sweep, the jobs, the generator source
    /// and the published frames of the stream.
    pub(super) fn wind_down(&mut self, recording: ac2_proto::model::RecordingEnd) {
        self.abort_runs(SweepFailure::StreamClosed, "the audio I/O reopened");
        self.end_recording(recording);
        self.stop_all_jobs();
        // The slots go with the stream; whatever generator stays armed takes one anew.
        self.out.slots.clear();
        self.s.outbox.clear(b"d/");
        self.s.outbox.clear(b"bins/");
        self.s.outbox.clear(b"timing");
        self.s.outbox.clear(b"stream/levels");
    }

    /// Starts jobs and re-derives sample-rate dependent state for a freshly opened stream.
    pub(super) fn after_open(&mut self) {
        // A stream opened on another thread (recovery) may predate a change of the system
        // max level. The handle refuses any source or level above the ceiling's RMS.
        if let Some(rt) = &mut self.stream {
            rt.gen_handle.set_max_level(self.s.max_level);
            if let Err(e) = rt
                .gen_handle
                .set_ceiling_rms(ac2_core::generator::dbfs_to_rms(self.s.ceiling_dbfs))
            {
                tracing::error!("generator ceiling not set: {e}");
            }
        }
        self.remote_attach();
        let Some(fs) = self.stream.as_ref().map(|r| f64::from(r.sample_rate)) else {
            return;
        };
        // The delays in samples follow the new rate first, so the jobs start with them:
        // a delay that moved takes this commit's rev, and its frames the newer stamp.
        let delays: Vec<_> = self.store.state().delays.clone();
        for mut d in delays {
            let samples = delay_samples(d.applied.0, fs);
            let nudged = delay_samples(d.nudged.0, fs);
            if samples != d.applied_samples || nudged != d.nudged_samples {
                d.applied_samples = samples;
                d.applied = Seconds(samples / fs);
                d.nudged_samples = nudged;
                d.nudged = Seconds(nudged / fs);
                d.rev = Rev(self.store.rev().0 + 1);
                self.commit(Change::Delay(Patch::Set(d)));
            }
        }
        let ms: Vec<Measurement> = self.store.state().measurements.clone();
        for mut m in ms {
            let mut changed = false;
            if m.running {
                match self.start_job(&m) {
                    Ok(Some(g)) => {
                        let id = self.register_grid(g);
                        if m.grid_id != Some(id) {
                            m.grid_id = Some(id);
                            changed = true;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!("measurement {} not started: {}", m.id.0, e.msg),
                }
            }
            if changed {
                self.commit(Change::Measurement(Patch::Set(m)));
            }
        }
        self.resume_walks();
        self.start_timing_job();
        self.start_stream_levels();
    }

    pub(super) fn stream_close(&mut self, client: &Peer) {
        self.abort_runs(SweepFailure::StreamClosed, "the audio I/O closed");
        self.end_recording(ac2_proto::model::RecordingEnd::StreamClosed);
        self.stop_sim(ac2_proto::model::SimCancel::StreamClosed);
        self.stop_all_jobs();
        self.stop_all_gens(GenAction::Stop, Some(client), "the audio I/O closed");
        self.rig.resume.opener = super::resume::Opener::Client;
        // A close ends the attempts to reopen a stopped stream too; an attempt still
        // running closes what it opens.
        let recovering = self.audio_recovery.take().is_some();
        let rt = self.stream.take();
        let had = rt.is_some() || recovering;
        if let Some(mut rt) = rt {
            self.keep_spare_links(&mut rt);
            recovery::close_bounded(rt, recovery::CLOSE_BOUND);
        }
        if had {
            self.health.stream_closed();
            self.s.outbox.clear(b"d/");
            self.s.outbox.clear(b"bins/");
            self.s.outbox.clear(b"timing");
            self.s.outbox.clear(b"stream/levels");
            let epoch = StreamEpoch(self.epoch().0 + 1);
            self.commit(Change::Stream(Stream {
                epoch,
                open: None,
                stopped: None,
            }));
        }
    }

    /// Remembers what feeds `rt`'s spare inputs, and takes its outputs' link readings into
    /// the record (a last one taken now, counted once the audio passes it), before the
    /// daemon closes it. A stream that cannot say what feeds its spares (its host gone)
    /// leaves the last reading in place.
    pub(super) fn keep_spare_links(&mut self, rt: &mut Runtime) {
        if let Some(l) = rt.spare_links() {
            self.spare_links = l;
        }
        rt.confirm_links_at_close(&mut self.output_links);
        self.store_link_records();
    }

    /// Writes the output devices' link records into the rig settings when they changed, so
    /// a restart (the host graph still up) applies them as this run would. A failed write is
    /// tried again at the next keepalive; said once until one succeeds.
    pub(super) fn store_link_records(&mut self) {
        if !self.output_links.take_changed() {
            return;
        }
        match self.persist_rig(&self.rig_settings_now()) {
            Ok(()) => {
                if self.output_links.stored_again() {
                    tracing::info!("output link records stored again");
                }
            }
            Err(e) => {
                if self.output_links.not_stored() {
                    tracing::warn!(
                        "output link records not stored ({}): a restart applies the ones \
                         stored before",
                        e.msg
                    );
                }
            }
        }
    }

    /// `stream.output_enable`: enables or disables one output of the open stream. Disabling
    /// an output a generator is armed, firing or fading on is refused naming it: the toggle
    /// steps, so it never happens under a signal, and stopping the generator first fades it.
    pub(super) fn stream_output_enable(
        &mut self,
        output: u16,
        enabled: bool,
    ) -> Result<ReplyBody, ProtoError> {
        let Some(n) = self.stream.as_ref().map(|rt| rt.output_channels) else {
            return Err(refused("no open stream: open the audio I/O first"));
        };
        if output >= n {
            return Err(invalid(format!(
                "output {} is not an output of the stream ({n} outputs)",
                output + 1
            )));
        }
        if !enabled {
            self.check_muted();
            self.check_free_output(output)?;
        }
        let Some(rt) = self.stream.as_mut() else {
            return Err(refused("no open stream: open the audio I/O first"));
        };
        if rt.set_output_enabled(output, enabled) {
            if !enabled && let Some(device) = rt.link_device() {
                self.output_links.release(&device, output);
            }
            self.publish_stream();
            self.store_link_records();
        }
        Ok(ReplyBody::Stream(self.store.state().stream.clone()))
    }

    /// The open stream's link state read again at the keepalive's pace: a link made or
    /// removed outside ac2 shows without anything relinked. The recorded links the open
    /// could not make are tried again first; the readings audio has flowed after since go
    /// into the output device's record, and the record into the rig settings if it changed
    /// (also after a stream stopped, whose last confirmed readings went in then).
    pub(super) fn check_links(&mut self) {
        if let Some(rt) = self.stream.as_mut() {
            rt.retry_links(&self.output_links);
            let changed = rt.refresh_links();
            rt.confirm_links(&mut self.output_links);
            if changed {
                self.publish_stream();
            }
        }
        self.store_link_records();
    }

    /// Commits the open stream as it stands now, same epoch.
    fn publish_stream(&mut self) {
        let Some(rt) = &self.stream else {
            return;
        };
        let mut s = self.store.state().stream.clone();
        s.open = Some(rt.open.clone());
        self.commit(Change::Stream(s));
    }

    /// Reopens the stream with the same configuration, every generator disarmed: a device
    /// change is a configuration change, so it starts a new stream epoch (5b).
    pub(super) fn reopen(&mut self) -> Result<(), ProtoError> {
        let epoch = StreamEpoch(self.epoch().0 + 1);
        self.reopen_at(epoch)
    }

    /// [`Self::reopen`] into a given (newer) epoch.
    pub(super) fn reopen_at(&mut self, epoch: StreamEpoch) -> Result<(), ProtoError> {
        let Some(kind) = self.stream.as_ref().map(|rt| rt.open.backend) else {
            return Err(invalid("no open stream"));
        };
        let backend = self.backend_for(Some(kind))?;
        let blocked = Instant::now();
        // The stimulus source goes with the old stream; the reopened one plays none. Stopped
        // while the stream is still ours, so each generator fades out before the close.
        self.disarm_for_outage();
        let Some(mut rt) = self.stream.take() else {
            return Err(invalid("no open stream"));
        };
        let config = rt.open.config.clone();
        let replay = rt.open.replay.clone();
        let last_open = rt.open.clone();
        self.wind_down(ac2_proto::model::RecordingEnd::StreamReopened);
        self.keep_spare_links(&mut rt);
        recovery::close_bounded(rt, recovery::CLOSE_BOUND);
        let rt = Runtime::open(
            &*backend,
            &config,
            self.s.limits(),
            epoch,
            self.s.to_self.clone(),
            self.s.fps,
            self.replay_marks.clone(),
        );
        self.excuse_blocked(blocked);
        match rt {
            Ok(mut rt) => {
                rt.open.replay = replay;
                rt.restore_links(&self.spare_links, &mut self.output_links);
                let s = Stream {
                    epoch,
                    open: Some(rt.open.clone()),
                    stopped: None,
                };
                self.stream = Some(rt);
                self.commit(Change::Stream(s));
                self.after_open();
                self.release_replay();
                Ok(())
            }
            Err(e) => {
                // The stream stays open, its audio stopped, and the attempts carry on.
                self.reopen_failed(last_open, epoch, &e);
                Err(e)
            }
        }
    }

    // -- backends, preview, loopback detection ----------------------------------------------

    /// The open input device's channel names as its backend reports them (empty when it
    /// reports none).
    pub(super) fn input_channel_names(&self, rt: &Runtime) -> Vec<String> {
        self.backend_for(Some(rt.open.backend))
            .ok()
            .and_then(|b| b.enumerate().ok())
            .and_then(|devs| {
                devs.into_iter()
                    .find(|d| d.id.0 == rt.open.input_device.0)
                    .and_then(|d| d.input.and_then(|i| i.channel_names))
            })
            .unwrap_or_default()
    }

    /// The backend `kind` names; `None` = the default one.
    pub(super) fn backend_for(
        &self,
        kind: Option<ac2_proto::model::BackendKind>,
    ) -> Result<Arc<dyn Backend>, ProtoError> {
        match kind {
            Some(ac2_proto::model::BackendKind::Replay) => {
                self.replay_backend.clone().map(|b| b as Arc<dyn Backend>)
            }
            None => self.s.backends.first().cloned(),
            Some(k) => self
                .s
                .backends
                .iter()
                .find(|b| conv::backend_kind(b.kind()) == k)
                .cloned(),
        }
        .ok_or_else(|| missing(format!("this daemon offers no {kind:?} backend")))
    }

    /// Starts `stream.devices` on its own thread: a driver may take its time to list its
    /// devices. Answered with [`ControlMsg::Devices`]; a request while one runs waits for
    /// that one's answer.
    pub(super) fn start_devices(&mut self, waiter: PendingReply) -> Result<(), ProtoError> {
        if let Some((_, waiters)) = &mut self.pending.devices {
            waiters.push(waiter);
            return Ok(());
        }
        let backends = self.s.backends.clone();
        let token = self.ids.token();
        let to = self.s.to_self.clone();
        std::thread::Builder::new()
            .name("ac2d-devices".into())
            .spawn(move || {
                let backends = backend_infos(&backends);
                let _ = to.send(ControlMsg::Devices { token, backends });
            })
            .map_err(|e| internal(format!("cannot list the devices: {e}")))?;
        self.pending.devices = Some((token, vec![waiter]));
        Ok(())
    }

    /// Closes the preview, and one still opening as soon as it has: whatever comes next
    /// needs its device. Waits for an opening one at most [`PREVIEW_OPEN_WAIT`]; one still
    /// opening then holds the device, so the caller is refused and asks again (the opening
    /// one closes when it opens).
    pub(super) fn close_preview(&mut self) -> Result<(), ProtoError> {
        if let Some(mut o) = self.pending.preview.take() {
            match o.result.recv_timeout(PREVIEW_OPEN_WAIT) {
                Ok(r) => self.preview_settled(o, r, true),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    o.stopped = true;
                    self.pending.preview = Some(o);
                    return Err(refused(
                        "the preview is still opening the device; ask again once it has",
                    ));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => self.preview_settled(
                    o,
                    Err(internal("the preview opening ended without a result")),
                    true,
                ),
            }
        }
        self.close_running_preview();
        Ok(())
    }

    /// Closes the running preview (not one still opening).
    pub(super) fn close_running_preview(&mut self) {
        if let Some(p) = self.preview.take() {
            p.close();
            self.s.outbox.clear(b"stream/preview");
        }
    }

    /// `stream.preview_stop`: the preview closes; one still opening closes once it has,
    /// without waiting for it here.
    pub(super) fn stop_preview(&mut self) {
        if let Some(o) = &mut self.pending.preview {
            o.stopped = true;
        }
        self.close_running_preview();
    }

    /// `stream.preview`: the running preview renewed (`Some`), or `waiter` answered once
    /// the device opens on its own thread (`None`).
    pub(super) fn start_preview(
        &mut self,
        key: PreviewKey,
        waiter: PendingReply,
    ) -> Result<Option<ReplyBody>, ProtoError> {
        if self.pending.detecting.is_some() {
            // The burst holds the device; a preview asked for before the detection started
            // must not reopen it under the burst.
            return Err(refused(
                "a loopback detection holds the device; the meters return with its result",
            ));
        }
        if let Some(o) = &mut self.pending.preview {
            if o.key != key {
                return Err(refused(
                    "another preview is still opening; ask again once it has answered",
                ));
            }
            o.stopped = false;
            o.waiters.push(waiter);
            return Ok(None);
        }
        // The declared kinds and pairs travel in every frame's meta, fixed when the stream
        // opens: a changed declaration reopens the preview like another device would.
        if let Some(p) = &mut self.preview
            && p.backend == key.backend
            && p.device == key.device
            && p.meta.inputs == key.inputs
            && p.meta.pairs == key.pairs
        {
            match p.dead(Instant::now()) {
                None => {
                    p.renew();
                    return Ok(Some(ReplyBody::Preview(p.wire())));
                }
                Some(why) => {
                    tracing::warn!(
                        "preview of {:?} {:?}: {why}; reopening it",
                        key.backend,
                        key.device.0
                    );
                }
            }
        }
        let backend = self.backend_for(Some(key.backend))?;
        // Nothing is opening here (refused or joined above): only a running one closes.
        self.close_running_preview();
        let token = self.ids.token();
        let (tx, rx) = std::sync::mpsc::channel();
        let to = self.s.to_self.clone();
        let what = (key.backend, key.device.clone());
        let (inputs, pairs) = (key.inputs.clone(), key.pairs.clone());
        let (max_level, env, levels) = (
            self.s.max_level,
            self.env_at(self.epoch()),
            Arc::clone(&self.levels),
        );
        std::thread::Builder::new()
            .name("ac2d-preview-open".into())
            .spawn(move || {
                let r = Preview::open(&*backend, what, inputs, pairs, max_level, env, levels);
                // The result first: the message only says it is there.
                let _ = tx.send(r);
                let _ = to.send(ControlMsg::PreviewOpened { token });
            })
            .map_err(|e| internal(format!("cannot open the preview: {e}")))?;
        self.pending.preview = Some(PreviewOpening {
            token,
            key,
            waiters: vec![waiter],
            stopped: false,
            result: rx,
        });
        Ok(None)
    }

    /// The preview opening under `token` reported back.
    pub(super) fn preview_opened(&mut self, token: u64) {
        let Some(o) = self.pending.preview.take_if(|o| o.token == token) else {
            return;
        };
        let r = o
            .result
            .try_recv()
            .unwrap_or_else(|_| Err(internal("the preview opening ended without a result")));
        self.preview_settled(o, r, false);
    }

    /// An opening preview's result `r`: kept and sent to every waiter, or closed when it was
    /// stopped (or `closing`) meanwhile.
    fn preview_settled(
        &mut self,
        o: PreviewOpening,
        r: Result<Preview, ProtoError>,
        closing: bool,
    ) {
        let r = match r {
            Ok(p) if o.stopped || closing => {
                p.close();
                Err(refused("the preview was stopped before its device opened"))
            }
            Ok(p) => {
                let wire = p.wire();
                self.preview = Some(p);
                Ok(ReplyBody::Preview(wire))
            }
            Err(e) => Err(e),
        };
        let now = Instant::now();
        for w in o.waiters {
            self.answer(&w.route, &w.client, w.id, r.clone(), now);
        }
    }

    /// Checks a `stream.detect_loopback` and starts it on its own thread.
    pub(super) fn start_detect(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        kind: ac2_proto::model::BackendKind,
        (input_device, output_device): (ac2_proto::model::DeviceId, ac2_proto::model::DeviceId),
        output: u16,
        level: Dbfs,
    ) -> Result<(u64, crate::detect::Cut), ProtoError> {
        self.check_lease(Instant::now());
        self.lease_check(client, token)?;
        if !level.0.is_finite() {
            return Err(invalid("level must be finite"));
        }
        if level.0 > self.s.ceiling_dbfs {
            return Err(refused(format!(
                "{:.1} dBFS is above the global maximum {:.1} dBFS",
                level.0, self.s.ceiling_dbfs
            )));
        }
        if self.generator.any_armed() {
            return Err(refused(
                "a generator is armed: stop it before detecting the loopback",
            ));
        }
        if self.pending.detecting.is_some() {
            return Err(refused("a loopback detection is already running"));
        }
        self.check_detect_output(kind, &output_device, output)?;
        let backend = self.backend_for(Some(kind))?;
        // Waiting for a preview still opening blocks the loop as a stream open does.
        let blocked = Instant::now();
        let closed = self.close_preview();
        self.excuse_blocked(blocked);
        closed?;
        let token = self.ids.token();
        let cut = crate::detect::Cut::default();
        let req = crate::detect::DetectRequest {
            cut: cut.clone(),
            backend,
            kind,
            input_device,
            output_device,
            output,
            level_dbfs: level.0,
            ceiling_dbfs: self.s.ceiling_dbfs,
            max_level: self.s.max_level,
            sounding: {
                let to = self.s.to_self.clone();
                Box::new(move |sounding| {
                    let _ = to.send(ControlMsg::LoopbackBurst { token, sounding });
                })
            },
        };
        tracing::info!(
            target: crate::AUDIT_TARGET,
            "loopback detection on output {} by {}",
            output + 1,
            client.id().0
        );
        let to = self.s.to_self.clone();
        std::thread::Builder::new()
            .name("ac2d-detect".into())
            .spawn(move || {
                let result = crate::detect::run(&req);
                let _ = to.send(ControlMsg::LoopbackDetected {
                    token,
                    result: Box::new(result),
                });
            })
            .map_err(|e| internal(format!("cannot start detection: {e}")))?;
        Ok((token, cut))
    }

    /// A detection's burst on `output` of `device` is refused while the stream open on that
    /// device (or being reopened) has it disabled: a disabled output never sounds.
    fn check_detect_output(
        &self,
        kind: ac2_proto::model::BackendKind,
        device: &ac2_proto::model::DeviceId,
        output: u16,
    ) -> Result<(), ProtoError> {
        let open = self
            .stream
            .as_ref()
            .map(|rt| &rt.open)
            .or_else(|| self.audio_recovery.as_ref().map(recovery::Recovery::open));
        match open {
            Some(o)
                if o.backend == kind
                    && o.output_device == *device
                    && output < o.config.output_channels
                    && !o.config.enabled_outputs.contains(&output) =>
            {
                Err(crate::util::perr_detail(
                    ac2_proto::ErrorCode::Refused,
                    format!("output {} is disabled: enable it first", output + 1),
                    ac2_proto::ErrorDetail::OutputDisabled { output },
                ))
            }
            _ => Ok(()),
        }
    }

    /// The burst of detection `token` started or played out: the generator shows it as
    /// `detecting` meanwhile, so every client sees that the rig makes sound. A stop
    /// meanwhile (`gen.stop`, a role taken down) has cut it, and its end clears the flag.
    pub(super) fn loopback_burst(&mut self, token: u64, sounding: bool) {
        let Some(d) = self.pending.detecting.as_mut().filter(|d| d.token == token) else {
            return;
        };
        if d.sounding == sounding {
            return;
        }
        // A burst may only start while its requester holds the lease: one that ended has
        // already cut it, and the state must never show a burst no lease holder asked for.
        let leased = self.out.leases.iter().any(|l| l.owner == d.reply.client);
        if sounding && !leased {
            d.cut.set();
            return;
        }
        d.sounding = sounding;
        let client = d.reply.client.clone();
        let mut g = self.generator.clone();
        if sounding {
            g.detecting = true;
            self.audit(&mut g, GenAction::LoopbackBurst, Some(&client), None);
        } else if g.detecting {
            g.detecting = false;
        } else {
            return;
        }
        self.commit_gen(g);
    }

    /// Opens `device`'s driver control panel on a thread of its own, and answers once the
    /// driver returns or after [`PANEL_WAIT`] while a modal panel stays open: the call
    /// blocks for as long as such a dialog shows, and the client is not kept waiting on it.
    pub(super) fn start_panel(
        &mut self,
        kind: ac2_proto::model::BackendKind,
        device: ac2_proto::model::DeviceId,
    ) -> Result<u64, ProtoError> {
        let backend = self.backend_for(Some(kind))?;
        let token = self.ids.token();
        let selector = ac2_audio::DeviceSelector::Id(ac2_audio::DeviceId(device.0.clone()));
        tracing::info!("driver control panel of {:?} ({kind:?})", device.0);
        let to = self.s.to_self.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ac2d-panel".into())
            .spawn(move || {
                let _ = tx.send(backend.control_panel(&selector));
            })
            .map_err(|e| internal(format!("cannot open the panel: {e}")))?;
        std::thread::Builder::new()
            .name("ac2d-panel-wait".into())
            .spawn(move || {
                let result = match rx.recv_timeout(PANEL_WAIT) {
                    Ok(r) => r.map_err(stream::audio_err),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(()),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        Err(internal("the control panel call ended without an answer"))
                    }
                };
                let _ = to.send(ControlMsg::PanelShown { token, result });
            })
            .map_err(|e| internal(format!("cannot open the panel: {e}")))?;
        Ok(token)
    }
}

/// Every backend with its devices, or why it offers none.
fn backend_infos(backends: &[Arc<dyn Backend>]) -> Vec<BackendInfo> {
    backends
        .iter()
        .map(|b| {
            let (availability, devices) = match b.enumerate() {
                Ok(d) => (
                    Availability::Available,
                    d.iter().map(conv::device_info).collect(),
                ),
                Err(ac2_audio::AudioError::Unavailable { reason, .. }) => (
                    Availability::Unavailable {
                        reason: reason.to_string(),
                    },
                    Vec::new(),
                ),
                Err(e) => (
                    Availability::Unavailable {
                        reason: e.to_string(),
                    },
                    Vec::new(),
                ),
            };
            BackendInfo {
                kind: conv::backend_kind(b.kind()),
                description: crate::backend::describe(b.kind()),
                availability,
                devices,
            }
        })
        .collect()
}

/// How long closing the preview waits for one still opening before the request that needs
/// the device is refused: within a client's reply deadline (1.5 s per try), so the client
/// hears the refusal and asks again instead of giving the daemon up.
const PREVIEW_OPEN_WAIT: std::time::Duration = std::time::Duration::from_millis(1200);

/// How long `stream.control_panel` waits for the driver before answering that its panel
/// is showing: within a client's reply deadline (1.5 s per try).
const PANEL_WAIT: std::time::Duration = std::time::Duration::from_millis(1200);
