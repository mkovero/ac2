//! The open audio I/O: one duplex stream, its generator handle and the capture fan-out.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use ac2_audio::{
    AudioError, Backend, DuplexRequest, Gain, GeneratorHandle, GraphPatch, HistoryReader,
    HistoryRequest, MaxLevel, OutputSource, Route, Slot, SpareLink, generator,
};
use ac2_proto::ErrorCode;
use ac2_proto::ProtoError;
use ac2_proto::model::{
    OpenStream, REMOTE_BASE, RemoteInput, Route as GenRoute, StreamConfig, remote_slot,
};
use ac2_proto::units::{StreamEpoch, WallNs};

use crate::control::ControlMsg;
use crate::conv;
use crate::fanout::Fanout;
use crate::util::{internal, invalid, perr, wall_ns};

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
    pub(crate) gen_handle: GeneratorHandle,
    /// Connections of the stream's outputs to the device's physical outputs (JACK).
    patch: Option<Arc<dyn GraphPatch>>,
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
    Ok(())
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
        let rt = Self {
            epoch,
            open,
            sample_rate: n.sample_rate,
            input_map: local_inputs(cfg),
            output_channels: cfg.output_channels,
            routes: vec![Vec::new(); usize::from(cfg.output_channels)],
            gen_handle,
            patch,
            history,
            fanout,
            health,
            remote: None,
        };
        rt.connect_outputs();
        Ok(rt)
    }

    /// Routes generator slot `slot` to `routes` on the running stream (it fades through
    /// silence if audible) and connects the outputs that now carry a stimulus.
    pub(crate) fn set_routes(&mut self, slot: Slot, routes: &[GenRoute]) -> Result<(), ProtoError> {
        let i = usize::from(slot.index());
        if self.routes.get(i).is_some_and(|r| r == routes) {
            return Ok(());
        }
        self.gen_handle
            .set_routes(slot, &audio_routes(routes)?)
            .map_err(|e| internal(e.to_string()))?;
        if let Some(r) = self.routes.get_mut(i) {
            *r = routes.to_vec();
        }
        self.connect_outputs();
        Ok(())
    }

    /// The routes generator slot `slot` was last given.
    pub(crate) fn slot_routes(&self, slot: Slot) -> Vec<GenRoute> {
        self.routes
            .get(usize::from(slot.index()))
            .cloned()
            .unwrap_or_default()
    }

    /// Outputs the operator chose to carry the stimulus: the generator's routes and the
    /// loopback output of the stream. On a backend whose outputs are graph ports (JACK)
    /// these, and only these, are connected to the physical playback ports of the same
    /// number; connections the daemon made for outputs no longer chosen are removed.
    fn connect_outputs(&self) {
        let Some(patch) = &self.patch else {
            return;
        };
        let mut chosen: Vec<u16> = self.routes.iter().flatten().map(|r| r.output).collect();
        if let Some(l) = self.open.config.loopback
            && !chosen.contains(&l.output)
        {
            chosen.push(l.output);
        }
        chosen.sort_unstable();
        match patch.connect_only(&chosen) {
            Ok(st) => {
                for l in &st.links {
                    tracing::info!("output {} connected: {} → {}", l.output + 1, l.from, l.to);
                }
                for o in &st.unmatched {
                    tracing::warn!(
                        "output {} has no physical playback port to connect to",
                        o + 1
                    );
                }
            }
            Err(e) => tracing::warn!("cannot connect the stimulus outputs: {e}"),
        }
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

    /// Connects `links` to the spare inputs of this stream: a reopen registers new ports,
    /// and what the operator routed into the old ones would otherwise be lost.
    pub(crate) fn link_spares(&self, links: &[SpareLink]) {
        let Some(patch) = &self.patch else {
            return;
        };
        let links: Vec<SpareLink> = links
            .iter()
            .filter(|l| self.open.spare_ports.iter().any(|s| s.input == l.channel))
            .cloned()
            .collect();
        if links.is_empty() {
            return;
        }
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
