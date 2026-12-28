//! The open audio I/O: one duplex stream, its generator handle and the capture fan-out.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use ac2_audio::{
    AudioError, Backend, DuplexRequest, Gain, GeneratorHandle, GraphPatch, HistoryReader,
    HistoryRequest, MaxLevel, OutputSource, Route, Slot, SpareLink, generator,
};
use ac2_proto::model::{
    OUT_BASE, OpenStream, REMOTE_BASE, Route as GenRoute, StreamConfig, input_words, output_source,
    output_source_name, remote_name, remote_slot,
};
use ac2_proto::units::{StreamEpoch, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, OutputSourceRefusal, ProtoError};

use crate::control::ControlMsg;
use crate::conv;
use crate::fanout::Fanout;
use crate::util::{internal, invalid, perr, perr_detail, wall_ns};

/// A running stream.
pub(crate) struct Runtime {
    pub(crate) epoch: StreamEpoch,
    pub(crate) open: OpenStream,
    pub(crate) sample_rate: u32,
    /// What the backend stated its device's latency is when the stream opened.
    pub(crate) device_latency: Option<ac2_proto::model::DeviceLatency>,
    /// Stream channel per block channel, this rig's only: its device inputs, then the
    /// outputs opened as sources (`OUT_BASE + n`) ([`block_map`]).
    pub(crate) input_map: Vec<u16>,
    /// The source tap and the joined feed as set up on this stream; `None` until they are.
    pub(crate) remote: Option<crate::remote::RemoteRun>,
    pub(crate) output_channels: u16,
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
/// device opens these; the remote ones come over the links, the output sources from the
/// stream's own outputs.
pub(crate) fn local_inputs(cfg: &StreamConfig) -> Vec<u16> {
    cfg.input_channels
        .iter()
        .copied()
        .filter(|&c| remote_slot(c).is_none() && output_source(c).is_none())
        .collect()
}

/// The outputs (zero-based) the stream opens as sources, in the order of its inputs: the
/// capture columns after the device inputs.
pub(crate) fn output_sources(cfg: &StreamConfig) -> Vec<u16> {
    cfg.input_channels
        .iter()
        .filter_map(|&c| output_source(c))
        .collect()
}

/// Stream channel per capture block channel: the device inputs, then the output sources.
pub(crate) fn block_map(cfg: &StreamConfig) -> Vec<u16> {
    let mut map = local_inputs(cfg);
    map.extend(output_sources(cfg).into_iter().map(|n| OUT_BASE + n));
    map
}

/// The typed refusal of output `output` opened as a source for what `refusal` names.
pub(crate) fn output_source_refusal(
    code: ErrorCode,
    output: u16,
    refusal: OutputSourceRefusal,
) -> ProtoError {
    let n = u32::from(output) + 1;
    let msg = match refusal {
        OutputSourceRefusal::NotAnOutput => {
            format!("out {n} is not an output of the stream")
        }
        OutputSourceRefusal::Loopback => {
            format!("out {n} is a source: it cannot be the loopback input")
        }
        OutputSourceRefusal::NotAnInput => format!(
            "out {n} is a source: it passes no converter or capsule, so it has no input \
             setup or calibration"
        ),
    };
    perr_detail(code, msg, ErrorDetail::OutputSource { output, refusal })
}

/// Checks a stream configuration without a device.
pub(crate) fn validate(cfg: &StreamConfig) -> Result<(), ProtoError> {
    // An output source is the stream's own output, written in the device's callback: it
    // never paces the stream, only a device input does.
    if local_inputs(cfg).is_empty() {
        return Err(invalid(
            "no input channels on this rig: its device paces the stream",
        ));
    }
    check_remote(cfg)?;
    for (i, c) in cfg.input_channels.iter().enumerate() {
        if cfg.input_channels[..i].contains(c) {
            return Err(invalid(format!("{} listed twice", input_words(*c))));
        }
    }
    for n in output_sources(cfg) {
        if n >= cfg.output_channels {
            return Err(output_source_refusal(
                ErrorCode::Invalid,
                n,
                OutputSourceRefusal::NotAnOutput,
            ));
        }
    }
    if let Some(l) = cfg.loopback {
        if let Some(n) = output_source(l.input) {
            return Err(output_source_refusal(
                ErrorCode::Invalid,
                n,
                OutputSourceRefusal::Loopback,
            ));
        }
        if remote_slot(l.input).is_some() {
            return Err(invalid(
                "the loopback must be an input of this rig: it pairs with an output on the same converter",
            ));
        }
        if !cfg.input_channels.contains(&l.input) {
            return Err(invalid(format!(
                "loopback {} is not captured",
                input_words(l.input)
            )));
        }
        if l.output >= cfg.output_channels {
            return Err(invalid(format!(
                "loopback {} is not an output of the stream",
                output_source_name(l.output)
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
            return Err(invalid(format!(
                "remote input {} out of range",
                u32::from(r.slot) + 1
            )));
        }
        if cfg.remote_inputs[..i].iter().any(|o| o.slot == r.slot) {
            return Err(invalid(format!(
                "remote input {} listed twice",
                u32::from(r.slot) + 1
            )));
        }
        if cfg.remote_inputs[..i]
            .iter()
            .any(|o| o.rig == r.rig && o.channel == r.channel)
        {
            return Err(invalid(format!(
                "{} listed twice",
                remote_name(&r.rig_name, r.channel, None)
            )));
        }
        if !cfg.input_channels.contains(&r.stream_channel()) {
            return Err(invalid(format!(
                "remote input {} ({}) is not captured",
                u32::from(r.slot) + 1,
                remote_name(&r.rig_name, r.channel, None)
            )));
        }
    }
    for &c in &cfg.input_channels {
        if let Some(slot) = remote_slot(c)
            && !cfg.remote_inputs.iter().any(|r| r.slot == slot)
        {
            return Err(invalid(format!(
                "{} is no input of another rig in this stream",
                input_words(c)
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
    /// The stream's own limit, fixed while it runs: full scale, the most a max level can be,
    /// so a raise never needs a reopen that would interrupt the meters.
    pub(crate) open: MaxLevel,
    /// The limit of the max level in force, set on the generator before the stream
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
            output_columns: output_sources(cfg),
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
            device_latency: conv::device_latency(&n.latency),
            input_map: block_map(cfg),
            output_channels: cfg.output_channels,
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
    /// silence if audible); no port is connected: that happens only at open.
    pub(crate) fn set_routes(&mut self, slot: Slot, routes: &[GenRoute]) -> Result<(), ProtoError> {
        let routes = audio_routes(routes)?;
        if self.gen_handle.routes(slot) == routes.as_slice() {
            return Ok(());
        }
        self.gen_handle
            .set_routes(slot, &routes)
            .map_err(|e| invalid(e.to_string()))
    }

    /// Outputs the operator chose to carry the stimulus when opening the stream, and its
    /// loopback output. On a backend whose outputs are graph ports (JACK) these, and only
    /// these, are connected to the physical playback ports of the same number; connections
    /// the daemon made for outputs no longer chosen are removed. Called at open only.
    fn connect_outputs(&self) {
        let Some(patch) = &self.patch else {
            return;
        };
        let mut chosen = self.open.config.stimulus_outputs.clone();
        if let Some(l) = self.open.config.loopback
            && !chosen.contains(&l.output)
        {
            chosen.push(l.output);
        }
        chosen.sort_unstable();
        chosen.dedup();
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
            stimulus_outputs: Vec::new(),
        }
    }

    #[test]
    fn the_device_opens_only_this_rigs_inputs() {
        let c = cfg(vec![REMOTE_BASE + 1, 0, 3, REMOTE_BASE], vec![0, 1]);
        validate(&c).expect("valid");
        assert_eq!(local_inputs(&c), vec![0, 3]);
    }

    #[test]
    fn output_sources_follow_the_device_inputs_and_never_pace_the_stream() {
        let c = cfg(vec![OUT_BASE + 1, 0, REMOTE_BASE, 3], vec![0]);
        validate(&c).expect("valid");
        assert_eq!(local_inputs(&c), vec![0, 3]);
        assert_eq!(output_sources(&c), vec![1]);
        assert_eq!(block_map(&c), vec![0, 3, OUT_BASE + 1]);
        let e = validate(&cfg(vec![OUT_BASE], vec![])).expect_err("invalid");
        assert!(e.msg.contains("paces the stream"), "{}", e.msg);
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

    /// Refusals number a channel, an output and a remote slot from 1, and an output opened
    /// as a source by its output.
    #[test]
    fn a_refused_channel_is_named_as_the_operator_reads_it() {
        let says = |c: &StreamConfig| validate(c).expect_err("refused").msg;
        assert_eq!(says(&cfg(vec![0, 2, 2], vec![])), "input 3 listed twice");
        assert_eq!(
            says(&cfg(vec![0, OUT_BASE + 1, OUT_BASE + 1], vec![])),
            "out 2 listed twice"
        );
        assert_eq!(
            says(&cfg(vec![0, REMOTE_BASE + 1], vec![])),
            "remote input 2 is no input of another rig in this stream"
        );
        assert_eq!(
            says(&cfg(vec![0, REMOTE_BASE], vec![0, 0])),
            "remote input 1 listed twice"
        );
        let mut c = cfg(vec![0], vec![0]);
        c.remote_inputs[0].channel = OUT_BASE + 4;
        assert_eq!(says(&c), "remote input 1 (ketunkolo out 5) is not captured");
        let mut c = cfg(vec![0], vec![]);
        c.loopback = Some(LoopbackRoute {
            output: 5,
            input: 1,
        });
        assert_eq!(says(&c), "loopback input 2 is not captured");
        c.input_channels.push(1);
        assert_eq!(says(&c), "loopback out 6 is not an output of the stream");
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
