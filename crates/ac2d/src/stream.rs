//! The open audio I/O: one duplex stream, its generator handle and the capture fan-out.

mod link_record;
mod outputs;

pub(crate) use link_record::{LinkRecords, StoredLinks, check_stored as check_stored_links};

use std::sync::Arc;
use std::sync::mpsc::Sender;

use ac2_audio::{
    AudioError, Backend, DuplexRequest, Gain, GeneratorHandle, GraphPatch, HistoryReader,
    HistoryRequest, MaxLevel, OutputSource, Route, Slot, SpareLink, generator,
};
use ac2_proto::ErrorCode;
use ac2_proto::ProtoError;
use ac2_proto::model::{
    GenKey, OpenStream, REMOTE_BASE, RemoteInput, Route as GenRoute, StreamConfig, remote_slot,
};
use ac2_proto::units::{StreamEpoch, WallNs};

use crate::control::ControlMsg;
use crate::conv;
use crate::fanout::Fanout;
use crate::util::{internal, invalid, perr, wall_ns};

/// Outputs generator `key`'s slot left while it may still be fading out on them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fading {
    pub(crate) key: GenKey,
    pub(crate) slot: Slot,
    pub(crate) outputs: Vec<u16>,
}

/// A running stream.
pub(crate) struct Runtime {
    pub(crate) epoch: StreamEpoch,
    pub(crate) open: OpenStream,
    pub(crate) sample_rate: u32,
    /// Device input channel per block channel (this rig's inputs only).
    pub(crate) input_map: Vec<u16>,
    /// The source tap and the joined feed as set up on this stream; `None` until they are.
    pub(crate) remote: Option<crate::remote::RemoteRun>,
    pub(crate) output_channels: u16,
    /// Output channels each generator slot is routed to, with their trims, by slot.
    routes: Vec<Vec<GenRoute>>,
    /// Outputs a slot left that may still carry its fade-out: each stays claimed for the
    /// generator that left it until the callback has taken the slot's new routes, which it
    /// does only once the fade has ended.
    fading: Vec<Fading>,
    pub(crate) gen_handle: GeneratorHandle,
    /// Links of the stream's outputs to the device's physical outputs (JACK).
    patch: Option<Arc<dyn GraphPatch>>,
    /// The outputs' link readings that no audio has yet flowed after.
    link_readings: link_record::Pending,
    /// The recorded links made outside ac2 that the open could not make again.
    remake: link_record::Remake,
    pub(crate) history: Option<HistoryReader>,
    pub(crate) fanout: Fanout,
    /// The stream's callback load and xruns, for the health meter.
    pub(crate) health: ac2_audio::StreamHealth,
}

pub(crate) fn audio_err(e: AudioError) -> ProtoError {
    let code = match &e {
        AudioError::DeviceNotFound { .. } => ErrorCode::NotFound,
        AudioError::Unsupported(_) | AudioError::Unavailable { .. } => ErrorCode::Unsupported,
        AudioError::InvalidRequest(_) => ErrorCode::Invalid,
        AudioError::Backend { .. } => ErrorCode::Internal,
    };
    perr(code, e.to_string())
}

/// The channels of this rig's device among the stream's inputs, in their order: the
/// device opens these; the remote ones come over the links.
pub(crate) fn local_inputs(cfg: &StreamConfig) -> Vec<u16> {
    cfg.input_channels
        .iter()
        .copied()
        .filter(|&c| remote_slot(c).is_none())
        .collect()
}

/// `cfg` taking `remote` as its remote inputs in place of its own: the local inputs stay,
/// the remote channels become `remote`'s, in its order.
pub(crate) fn with_remote_inputs(cfg: &StreamConfig, remote: &[RemoteInput]) -> StreamConfig {
    let mut c = cfg.clone();
    c.input_channels.retain(|&ch| remote_slot(ch).is_none());
    c.input_channels
        .extend(remote.iter().map(RemoteInput::stream_channel));
    c.remote_inputs = remote.to_vec();
    c
}

/// What every stream opens with beyond what was asked: the loopback output enabled.
pub(crate) fn normalise(cfg: &mut StreamConfig) {
    outputs::enable_loopback(cfg);
}

/// Checks a stream configuration without a device.
pub(crate) fn validate(cfg: &StreamConfig) -> Result<(), ProtoError> {
    if local_inputs(cfg).is_empty() {
        return Err(invalid(
            "no input channels on this rig: its device paces the stream",
        ));
    }
    check_remote(cfg)?;
    for (i, c) in cfg.input_channels.iter().enumerate() {
        if cfg.input_channels[..i].contains(c) {
            return Err(invalid(format!("input {c} listed twice")));
        }
    }
    if let Some(l) = cfg.loopback {
        if remote_slot(l.input).is_some() {
            return Err(invalid(
                "the loopback must be an input of this rig: it pairs with an output on the same converter",
            ));
        }
        if !cfg.input_channels.contains(&l.input) {
            return Err(invalid(format!(
                "loopback input {} is not captured",
                l.input
            )));
        }
        if l.output >= cfg.output_channels {
            return Err(invalid(format!(
                "loopback output {} is not an output of the stream",
                l.output
            )));
        }
    }
    outputs::validate(cfg)
}

/// The remote inputs and the remote channels among `input_channels` name the same slots,
/// each once, and the link offset is a duration.
fn check_remote(cfg: &StreamConfig) -> Result<(), ProtoError> {
    for (i, r) in cfg.remote_inputs.iter().enumerate() {
        if r.slot >= REMOTE_BASE {
            return Err(invalid(format!("remote slot {} out of range", r.slot)));
        }
        if cfg.remote_inputs[..i].iter().any(|o| o.slot == r.slot) {
            return Err(invalid(format!("remote slot {} listed twice", r.slot)));
        }
        if cfg.remote_inputs[..i]
            .iter()
            .any(|o| o.rig == r.rig && o.channel == r.channel)
        {
            return Err(invalid(format!(
                "{} in {} listed twice",
                r.rig_name,
                r.channel + 1
            )));
        }
        if !cfg.input_channels.contains(&r.stream_channel()) {
            return Err(invalid(format!(
                "remote input {} ({} in {}) is not captured",
                r.slot,
                r.rig_name,
                r.channel + 1
            )));
        }
    }
    for &c in &cfg.input_channels {
        if let Some(slot) = remote_slot(c)
            && !cfg.remote_inputs.iter().any(|r| r.slot == slot)
        {
            return Err(invalid(format!(
                "input {c}: no remote input in slot {slot}"
            )));
        }
    }
    if let Some(o) = cfg.link_offset
        && !(o.0.is_finite() && o.0 >= 0.0)
    {
        return Err(invalid(format!("link offset {} s is not a duration", o.0)));
    }
    Ok(())
}

/// The output path's sample-peak limits a stream opens with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// The stream's own limit, from the hard bound (`--max-level`): fixed for the daemon's
    /// life, so a raised system max level never needs a reopen.
    pub(crate) open: MaxLevel,
    /// The limit of the system max level in force, set on the generator before the stream
    /// starts; it follows every later change of the level at once.
    pub(crate) now: MaxLevel,
}

impl Runtime {
    /// Opens the stream with every generator slot unrouted and silent. The stream carries
    /// every output of the stream, so a later routing change ([`Self::set_routes`]) never
    /// reopens it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        backend: &dyn Backend,
        cfg: &StreamConfig,
        limits: Limits,
        epoch: StreamEpoch,
        to_control: Sender<ControlMsg>,
        fps: u32,
        marks: Option<Arc<crate::remote::replay::ReplayMarks>>,
    ) -> Result<Self, ProtoError> {
        validate(cfg)?;
        let (gen_handle, port) =
            generator(cfg.output_channels).map_err(|e| invalid(e.to_string()))?;
        gen_handle.set_max_level(limits.now);
        // Before the stream starts: a disabled output never carries a sample.
        for o in 0..cfg.output_channels {
            gen_handle.set_output_enabled(o, cfg.enabled_outputs.contains(&o));
        }
        let req = DuplexRequest {
            input_device: conv::device_selector(&cfg.input_device),
            output_device: conv::device_selector(&cfg.output_device),
            input_map: local_inputs(cfg),
            spare_inputs: cfg.spare_inputs,
            output_channels: cfg.output_channels,
            sample_rate: cfg.sample_rate_hz,
            buffer_frames: cfg.buffer_frames,
            ring_seconds: DuplexRequest::DEFAULT_RING_SECONDS,
            output: OutputSource::Generator(port),
            max_level: limits.open,
            history: cfg.loopback.map(|l| HistoryRequest::channel(l.output)),
        };
        let stream = backend.open(req).map_err(audio_err)?;
        let n = stream.negotiated().clone();
        let history = stream.history().cloned();
        let patch = stream.graph_patch();
        let health = stream.health();
        let open = OpenStream {
            config: cfg.clone(),
            backend: conv::backend_kind(backend.kind()),
            input_device: ac2_proto::model::DeviceId(n.input_device.0.clone()),
            output_device: ac2_proto::model::DeviceId(n.output_device.0.clone()),
            sample_rate_hz: n.sample_rate,
            buffer_frames: n.buffer_frames.or(cfg.buffer_frames).unwrap_or(0),
            clock: conv::clock(n.clock),
            opened_at: WallNs(wall_ns()),
            replay: None,
            clock_source: n.clock_source.clone(),
            driver_change: None,
            driver_reset: None,
            stated_latency: conv::stated_latency(&n.latency),
            spare_ports: n
                .spare_ports
                .iter()
                .map(|s| ac2_proto::model::SparePort {
                    input: s.channel,
                    port: s.port.clone(),
                })
                .collect(),
            links: None,
        };
        tracing::info!(
            "stream open: {} in / {} out @ {} Hz on {:?}/{:?} ({:?}), epoch {}",
            n.input_channels,
            n.output_channels,
            n.sample_rate,
            n.input_device.0,
            n.output_device.0,
            n.clock,
            epoch.0
        );
        let lossless = backend.kind() == ac2_audio::BackendKind::Replay;
        let marks = marks.filter(|_| lossless);
        let fanout = Fanout::spawn(stream, epoch, to_control, fps, lossless, marks)
            .map_err(|e| internal(format!("cannot start fan-out: {e}")))?;
        Ok(Self {
            epoch,
            open,
            sample_rate: n.sample_rate,
            input_map: local_inputs(cfg),
            output_channels: cfg.output_channels,
            routes: vec![Vec::new(); usize::from(cfg.output_channels)],
            fading: Vec::new(),
            gen_handle,
            patch,
            history,
            fanout,
            health,
            remote: None,
            link_readings: link_record::Pending::default(),
            remake: link_record::Remake::default(),
        })
    }

    /// Routes generator `key`'s slot `slot` to `routes` on the running stream (the whole
    /// slot fades out and back in if audible, so a trim or an output never steps). The
    /// outputs it leaves stay claimed for `key` until the fade has ended
    /// ([`Self::settle`]). Routing never links or unlinks an output in the host's graph.
    pub(crate) fn set_routes(
        &mut self,
        key: GenKey,
        slot: Slot,
        routes: &[GenRoute],
    ) -> Result<(), ProtoError> {
        let i = usize::from(slot.index());
        let Some(old) = self.routes.get(i) else {
            return Err(internal(format!("no generator slot {}", slot.index())));
        };
        if old == routes {
            return Ok(());
        }
        let left: Vec<u16> = old
            .iter()
            .map(|r| r.output)
            .filter(|o| !routes.iter().any(|r| r.output == *o))
            .collect();
        self.gen_handle
            .set_routes(slot, &audio_routes(routes)?)
            .map_err(|e| internal(e.to_string()))?;
        self.routes[i] = routes.to_vec();
        if !left.is_empty() {
            self.fading.push(Fading {
                key,
                slot,
                outputs: left,
            });
        }
        Ok(())
    }

    /// Lets go of the outputs whose fade has ended (their slot's routes are in force on the
    /// callback); whether any was let go.
    pub(crate) fn settle(&mut self) -> bool {
        let h = &self.gen_handle;
        let n = self.fading.len();
        self.fading.retain(|f| !h.routes_settled(f.slot));
        self.fading.len() != n
    }

    /// How long a wait for a slot's fade may last: twice the fade, and two device periods
    /// more, since the callback reports a slot's state only once per block.
    pub(crate) fn fade_bound(&self) -> std::time::Duration {
        let period = f64::from(self.open.buffer_frames) / f64::from(self.sample_rate.max(1));
        std::time::Duration::from_secs_f64(2.0 * (ac2_audio::FADE_SECONDS + period))
    }

    /// The outputs still fading out of a slot.
    pub(crate) fn fading(&self) -> &[Fading] {
        &self.fading
    }

    /// The fades on `outputs` given up on: the callback stood still past their bound (its
    /// rendered frames did not move, so no fade can end; a slow callback is never cut). Each
    /// slot fading on one of them is cut (silent at once when the callback resumes, so the
    /// outputs' next owner starts alone), and its outputs are let go.
    pub(crate) fn cut_fading(&mut self, outputs: &[u16]) {
        let slots: Vec<Slot> = self
            .fading
            .iter()
            .filter(|f| f.outputs.iter().any(|o| outputs.contains(o)))
            .map(|f| f.slot)
            .collect();
        if slots.is_empty() {
            return;
        }
        for s in &slots {
            tracing::warn!(
                "generator slot {} did not fade out in time: cut, its outputs handed on",
                s.index()
            );
            self.gen_handle.cut(*s);
        }
        self.fading.retain(|f| !slots.contains(&f.slot));
    }

    /// The routes generator slot `slot` was last given.
    pub(crate) fn slot_routes(&self, slot: Slot) -> Vec<GenRoute> {
        self.routes
            .get(usize::from(slot.index()))
            .cloned()
            .unwrap_or_default()
    }

    /// What feeds the spare inputs now; `None` where the host cannot say.
    pub(crate) fn spare_links(&self) -> Option<Vec<SpareLink>> {
        let patch = match &self.patch {
            Some(p) if !self.open.spare_ports.is_empty() => p,
            _ => return Some(Vec::new()),
        };
        match patch.spare_links() {
            Ok(l) => Some(l),
            Err(e) => {
                tracing::warn!("cannot read what feeds the spare inputs: {e}");
                None
            }
        }
    }

    /// Connects `spares` to the spare inputs of this stream and, from the output device's
    /// record in `records`, the links made outside ac2 to its outputs, then links the
    /// enabled outputs: a reopen registers new ports, and what the operator routed to the
    /// old ones would otherwise be lost. The recorded links go first, so one to an output's
    /// own playback port stays someone else's, never taken as ac2's; an output whose link of
    /// ac2's was removed outside ac2 (held) stays unlinked, as it was. A held output this
    /// stream opens disabled is released: enabled later, it is linked. A stream without a
    /// graph (a replay) or without outputs neither reads nor changes the record.
    pub(crate) fn restore_links(&mut self, spares: &[SpareLink], records: &mut LinkRecords) {
        let Some(patch) = self.patch.clone() else {
            return;
        };
        let links: Vec<SpareLink> = spares
            .iter()
            .filter(|l| self.open.spare_ports.iter().any(|s| s.input == l.channel))
            .cloned()
            .collect();
        if !links.is_empty() {
            let problems = patch.link_spares(&links);
            for p in &problems {
                tracing::warn!("spare input not connected again: {p}");
            }
            if problems.is_empty() {
                for l in &links {
                    tracing::info!(
                        "spare input {} connected again from {}",
                        l.channel + 1,
                        l.sources.join(", ")
                    );
                }
            }
        }
        let Some(device) = self.link_device() else {
            self.sync_links();
            return;
        };
        let (held, outputs) = records.for_open(
            &device,
            &self.open.config.enabled_outputs,
            self.output_channels,
        );
        let done = patch.link_outputs(&outputs);
        for p in &done.problems {
            tracing::warn!("output link made outside ac2 not made again (tried again): {p}");
        }
        for (o, port) in &done.made {
            tracing::info!("output {} linked again to {port} (made outside ac2)", o + 1);
        }
        // A link that already stands is neither made nor a problem: only those still
        // missing are tried again.
        let now = patch.output_links().unwrap_or_default();
        for (o, ports) in outputs {
            let linked: Vec<&String> = now
                .iter()
                .filter(|l| l.output == o)
                .flat_map(|l| match &l.link {
                    ac2_audio::OutputLink::Ours { others, .. } => others.iter().collect(),
                    ac2_audio::OutputLink::Others { ports } => ports.iter().collect(),
                    _ => Vec::new(),
                })
                .collect();
            let missing: Vec<String> = ports.into_iter().filter(|p| !linked.contains(&p)).collect();
            if !missing.is_empty() {
                self.remake.failed(o, missing);
            }
        }
        for o in &held {
            tracing::info!(
                "output {} stays unlinked: its link was removed outside ac2",
                o + 1
            );
        }
        patch.hold(&held);
        self.sync_links();
    }

    /// Fades out, stops the stream and its threads.
    pub(crate) fn close(self) {
        self.gen_handle.stop_all();
        self.fanout.stop();
        tracing::info!("stream epoch {} closed", self.epoch.0);
    }
}

/// `routes` as the output path takes them: each trim a gain, which admission has checked to
/// be finite and at most 0 dB.
fn audio_routes(routes: &[GenRoute]) -> Result<Vec<Route>, ProtoError> {
    routes
        .iter()
        .map(|r| {
            Ok(Route {
                output: r.output,
                trim: Gain::from_db(r.trim.0).map_err(|e| invalid(e.to_string()))?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ac2_proto::model::{DeviceSelector, LoopbackRoute, RemoteInput};
    use ac2_proto::units::RigId;

    use super::*;

    fn cfg(inputs: Vec<u16>, remote: Vec<u16>) -> StreamConfig {
        StreamConfig {
            backend: None,
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels: inputs,
            spare_inputs: 0,
            output_channels: 2,
            sample_rate_hz: None,
            buffer_frames: None,
            loopback: None,
            remote_inputs: remote
                .into_iter()
                .map(|slot| RemoteInput {
                    slot,
                    rig: RigId(2),
                    rig_name: "ketunkolo".into(),
                    channel: slot,
                })
                .collect(),
            link_offset: None,
            enabled_outputs: Vec::new(),
        }
    }

    #[test]
    fn the_device_opens_only_this_rigs_inputs() {
        let c = cfg(vec![REMOTE_BASE + 1, 0, 3, REMOTE_BASE], vec![0, 1]);
        validate(&c).expect("valid");
        assert_eq!(local_inputs(&c), vec![0, 3]);
    }

    #[test]
    fn remote_inputs_and_channels_must_agree() {
        // A remote channel without its input, and an input not captured.
        assert!(validate(&cfg(vec![0, REMOTE_BASE], vec![])).is_err());
        assert!(validate(&cfg(vec![0], vec![0])).is_err());
        // A slot twice.
        assert!(validate(&cfg(vec![0, REMOTE_BASE], vec![0, 0])).is_err());
        // One channel of the other rig in two slots: the joiner places a channel once.
        let mut c = cfg(vec![0, REMOTE_BASE, REMOTE_BASE + 1], vec![0, 1]);
        c.remote_inputs[1].channel = 0;
        let e = validate(&c).expect_err("invalid");
        assert_eq!(e.msg, "ketunkolo in 1 listed twice");
        // Only remote inputs: nothing paces the stream.
        assert!(validate(&cfg(vec![REMOTE_BASE], vec![0])).is_err());
    }

    #[test]
    fn the_loopback_is_local() {
        let mut c = cfg(vec![0, REMOTE_BASE], vec![0]);
        c.loopback = Some(LoopbackRoute {
            output: 0,
            input: REMOTE_BASE,
        });
        let e = validate(&c).expect_err("invalid");
        assert!(e.msg.contains("must be an input of this rig"), "{}", e.msg);
    }
}
