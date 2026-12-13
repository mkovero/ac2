//! Devices, backends and the audio I/O: selection, opening, stops, recovery, loopback detection (mirrors of ac2-audio).

use serde::{Deserialize, Serialize};

use super::{RemoteInput, ReplayInfo};
use crate::units::{Db, Dbfs, Samples, Seconds, StreamEpoch, WallNs};

/// Audio backend implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// JACK.
    Jack,
    /// The Core Audio HAL directly (macOS): one IOProc per device, exact index. Named as
    /// `--backend` takes it.
    #[serde(rename = "coreaudio")]
    CoreAudio,
    /// Simulated device.
    Fake,
    /// A raw capture file played back (`stream.replay`); never listed by
    /// `stream.devices`.
    Replay,
    /// ASIO drivers (Windows, in builds with the `asio` feature).
    Asio,
}

/// How capture and playback of one device relate in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockRelation {
    /// One callback, one clock.
    SingleCallback,
    /// Unknown; may drift.
    Unknown,
}

/// How the capture index is obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexExactness {
    /// Exact hardware/server counter.
    Exact,
    /// Running count; gaps estimated.
    Estimated,
}

/// Opaque device identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

/// Inclusive range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeU32 {
    /// Smallest.
    pub min: u32,
    /// Largest.
    pub max: u32,
}

/// One direction of a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectionInfo {
    /// Most channels.
    pub max_channels: u16,
    /// Supported sample-rate ranges, Hz.
    pub rates_hz: Vec<RangeU32>,
    /// Buffer sizes in frames, when the host can say.
    pub buffer_frames: Option<RangeU32>,
    /// Default rate, Hz.
    pub default_rate_hz: Option<u32>,
    /// Callback size the device runs at unless asked otherwise, when the host states one.
    pub default_buffer_frames: Option<u32>,
    /// One name per channel (`max_channels` of them) where the backend names its channels
    /// (JACK ports: alias or short name); `None` where it does not.
    pub channel_names: Option<Vec<String>>,
    /// The host's default device for this direction (where the system plays or records
    /// unless told otherwise).
    pub system_default: bool,
    /// Spare inputs a stream can open beyond `max_channels` (JACK): ports tied to no
    /// physical channel, which the operator routes into with the host's own tools. Spare `k`
    /// (zero-based) is device channel `max_channels + k`. Zero where the backend has none
    /// and for outputs.
    pub spare_channels: u16,
}

/// A device as listed by `stream.devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceInfo {
    /// Backend.
    pub backend: BackendKind,
    /// Host name (`jack`, `alsa`, …).
    pub host: String,
    /// Identifier.
    pub id: DeviceId,
    /// Human-readable name.
    pub name: String,
    /// Capture side.
    pub input: Option<DirectionInfo>,
    /// Playback side.
    pub output: Option<DirectionInfo>,
    /// Duplex clock relation.
    pub duplex_clock: ClockRelation,
    /// Capture index exactness.
    pub index: IndexExactness,
    /// The clocks the device can run on, as its driver names them, the current one marked
    /// (ASIO); empty where the backend does not say. Read-only: the clock is set in the
    /// driver's control panel (`stream.control_panel`).
    pub clock_sources: Vec<ClockSource>,
    /// Non-fatal problems.
    pub notes: Vec<String>,
}

/// A clock a device can run on ("Internal", "Word Clock", "ADAT").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockSource {
    /// The driver's name for it.
    pub name: String,
    /// The device runs on it now.
    pub current: bool,
}

/// Whether a backend can be used now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Availability {
    /// Devices listed.
    Available,
    /// Nothing can be opened on it now.
    Unavailable {
        /// Why, for the operator (`JACK server not running`).
        reason: String,
    },
}

/// One backend the daemon offers, as listed by `stream.devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendInfo {
    /// Backend.
    pub kind: BackendKind,
    /// What it is, for the operator.
    pub description: String,
    /// Usable now, or why not.
    pub availability: Availability,
    /// Its devices; empty while unavailable.
    pub devices: Vec<DeviceInfo>,
}

/// Which device to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceSelector {
    /// The host default.
    Default,
    /// A device by id.
    Id {
        /// Device.
        id: DeviceId,
    },
}

/// Generator output and its loopback: stimulus and reference leave the same converter and
/// the reference returns on an input, so all chain latency cancels (§4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoopbackRoute {
    /// Output channel carrying the reference copy (zero-based).
    pub output: u16,
    /// Input channel it returns on (zero-based device channel).
    pub input: u16,
}

/// Arguments of `stream.open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamConfig {
    /// Backend the devices belong to; `None` = the daemon's default backend (the one it was
    /// started on).
    pub backend: Option<BackendKind>,
    /// Capture device.
    pub input_device: DeviceSelector,
    /// Playback device.
    pub output_device: DeviceSelector,
    /// Device input channels captured (zero-based). Spare inputs are listed here like any
    /// other, as the channels after the device's physical ones.
    pub input_channels: Vec<u16>,
    /// Spare inputs the stream opens ([`DirectionInfo::spare_channels`]): input channels
    /// from the device's physical count up to that count plus this one may be captured.
    /// Zero on every backend but JACK.
    pub spare_inputs: u16,
    /// Output channels of the stream.
    pub output_channels: u16,
    /// Requested sample rate; `None` = device default.
    pub sample_rate_hz: Option<u32>,
    /// Requested buffer size; `None` = device default.
    pub buffer_frames: Option<u32>,
    /// Reference loopback; `None` = no internal reference (decision 3b).
    pub loopback: Option<LoopbackRoute>,
    /// Inputs of other rigs captured into this stream; each is listed in
    /// `input_channels` as its stream channel ([`RemoteInput::stream_channel`]).
    pub remote_inputs: Vec<RemoteInput>,
    /// How long audio that meets a remote input waits for it; `None` = the least that
    /// works (two of the source's periods, one of this rig's and 2 ms of network), and a
    /// value below that least is raised to it. Used only while `remote_inputs` is not
    /// empty.
    pub link_offset: Option<Seconds>,
    /// Outputs the operator enabled (zero-based, ascending, each below `output_channels`).
    /// Only an enabled output may carry a generator; a disabled one is written zeros
    /// whatever is routed to it. On a graph host (JACK) enabling links the output to the
    /// physical playback port of its number. The loopback output is an output like any.
    pub enabled_outputs: Vec<u16>,
}

/// An open stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenStream {
    /// Requested configuration.
    pub config: StreamConfig,
    /// Backend actually used.
    pub backend: BackendKind,
    /// Device actually opened for capture.
    pub input_device: DeviceId,
    /// Device actually opened for playback.
    pub output_device: DeviceId,
    /// Actual rate.
    pub sample_rate_hz: u32,
    /// Actual buffer size.
    pub buffer_frames: u32,
    /// Clock relation of the opened pair.
    pub clock: ClockRelation,
    /// When it opened.
    pub opened_at: WallNs,
    /// The recording it plays, for a replay stream (`backend` is then `replay`, the
    /// devices are the ones that recorded it); `None` for a live device.
    pub replay: Option<ReplayInfo>,
    /// The clock source the device ran on when opened, as its driver names it (ASIO).
    pub clock_source: Option<String>,
    /// The stream reopened after its driver reset itself at another rate or buffer size
    /// (a change in the driver's control panel): what it ran at before. `None` otherwise.
    pub driver_change: Option<DriverChange>,
    /// The stream reopened after its driver reset or its clock changed: what the driver
    /// did, and whether that stopped the generator's output. Kept until a client opens a
    /// stream anew. `None` otherwise.
    pub driver_reset: Option<DriverReset>,
    /// The driver's own statement of its latency at the open buffer size (ASIO);
    /// `None` for a backend that states none in frames.
    pub stated_latency: Option<StatedLatency>,
    /// The spare inputs captured, with the port each one is: what the operator routes into.
    pub spare_ports: Vec<SparePort>,
    /// How each output is linked in the host's graph (JACK), as of the latest reading;
    /// `None` on a backend whose outputs are the device's channels themselves.
    pub links: Option<Vec<OutputLinks>>,
}

impl OpenStream {
    /// The stream as it opened: its request with the backend, devices, rate and buffer it
    /// resolved to (a buffer the driver varies stays as asked). Opened again, it opens on
    /// these or fails, where the request's defaults may resolve to another device by then.
    pub fn as_opened(&self) -> StreamConfig {
        StreamConfig {
            backend: Some(self.backend),
            input_device: DeviceSelector::Id {
                id: self.input_device.clone(),
            },
            output_device: DeviceSelector::Id {
                id: self.output_device.clone(),
            },
            sample_rate_hz: Some(self.sample_rate_hz),
            // 0: a buffer the driver varies per callback (Core Audio), not one to ask for.
            buffer_frames: (self.buffer_frames > 0)
                .then_some(self.buffer_frames)
                .or(self.config.buffer_frames),
            ..self.config.clone()
        }
    }
}

/// How one output of a stream is linked in the host's graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputLink {
    /// ac2 linked it to the physical playback port of its number, `port`, because it is
    /// enabled; ac2 removes that link when it is disabled.
    Ours {
        /// The playback port (`system:playback_3`).
        port: String,
        /// Every other port it is linked to, by others; ac2 never removes these.
        others: Vec<String>,
    },
    /// Linked only by others (a spare input, another client, a link made by hand); ac2
    /// never removes these, and carries them to the new ports at a reopen.
    Others {
        /// The ports it is linked to.
        ports: Vec<String>,
    },
    /// Not linked: disabled, or enabled and its link removed outside ac2 (ac2 does not make
    /// it again until the output is disabled and enabled).
    NotLinked,
    /// The device has no playback port of its number (its device unplugged, or none of
    /// that number); what else the output is linked to is not told until the port is back.
    NoPort,
}

/// One output's link state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputLinks {
    /// Output (zero-based).
    pub output: u16,
    /// How it is linked.
    pub link: OutputLink,
}

/// A spare input of an open stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SparePort {
    /// Input channel (zero-based, after the device's physical ones).
    pub input: u16,
    /// The port's full name in the host's graph (`ac2:in_19`).
    pub port: String,
}

/// A driver reset or clock change the stream went through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverReset {
    /// What the driver did.
    pub reason: DriverResetReason,
    /// The generator was emitting: its output was cut, and it stays stopped until a client
    /// starts it again.
    pub output_stopped: bool,
}

/// What a driver did that reset the stream (ASIO). Each one may have moved the
/// sample clock under the stream (another rate, another source, a slip).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverResetReason {
    /// It asked to be reset: its settings changed (control panel, clock source).
    ResetRequest,
    /// It asked to resync: its clock slipped, or lost and regained lock.
    ResyncRequest,
    /// It announced another buffer size.
    BufferSizeChange,
    /// It reported a sample-rate change.
    RateChange,
    /// It reported no sample rate: the clock it follows went away.
    ClockLost,
}

/// What a driver states about its latency at the open buffer size, in frames
/// (ASIO `getLatencies`). Plausibility only: the loopback delay is the measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatedLatency {
    /// From the converter to the buffer ac2 reads.
    pub input_frames: u32,
    /// From the buffer ac2 writes to the converter.
    pub output_frames: u32,
    /// The part of the two above spent in the driver's own buffers (ASIO 2.3
    /// `kAsioGetInternalBufferSamples`, included in `getLatencies` by the SDK's
    /// definition); `None` when the driver does not report it.
    pub driver_buffering: Option<DriverBuffering>,
}

/// Buffering inside a driver, frames per direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverBuffering {
    /// Capture side.
    pub input_frames: u32,
    /// Playback side.
    pub output_frames: u32,
}

/// What a stream ran at before its driver reset itself to other settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverChange {
    /// Rate before, Hz.
    pub from_rate_hz: u32,
    /// Buffer size before, frames.
    pub from_buffer_frames: u32,
}

/// Stream entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    /// Current epoch.
    pub epoch: StreamEpoch,
    /// `None` while closed. Kept through an audio outage: the stream stays open, with its
    /// configuration, until a client closes it.
    pub open: Option<OpenStream>,
    /// The open stream's audio has stopped and the daemon is reopening it
    /// (`docs/design/audio-recovery.md`); `None` while audio runs or no stream is open.
    pub stopped: Option<AudioStopped>,
}

/// An open stream whose audio stopped: since when, why, and how reopening it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioStopped {
    /// Wall time of the last audio received (the open, if none ever came).
    pub since: WallNs,
    /// Why the stream is considered stopped.
    pub cause: StopCause,
    /// Where reopening the same configuration stands.
    pub recovery: Recovery,
}

/// Why a stream's audio stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StopCause {
    /// No audio for `after` while the backend reported nothing (a hung audio server, a
    /// device reset under it).
    NotDelivering {
        /// The silence that counts as stopped for this stream.
        after_ms: u32,
    },
    /// The audio host ended the stream (its server shut down, the device was removed).
    HostEnded,
    /// The driver reset or its clock changed (rate, buffer size or clock source, typically
    /// in its control panel, or a clock it follows; ASIO). The output was cut at once; the
    /// reopen takes the driver's new rate and buffer size.
    DriverReset {
        /// What the driver did.
        reason: DriverResetReason,
    },
    /// The device or its configuration changed, and opening it again failed.
    DeviceChanged,
}

/// Reopening a stopped stream's configuration, attempt by attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Recovery {
    /// Attempt `attempt` (1-based) is opening the stream since `started`; an audio server
    /// that hangs may keep it there.
    Opening {
        /// Attempt number.
        attempt: u32,
        /// When it began.
        started: WallNs,
    },
    /// Attempt `attempt` failed with `error`; the next begins at `next_at`.
    Waiting {
        /// Attempt number that failed.
        attempt: u32,
        /// What the backend said, which names what it waits for (a server to start, a
        /// device to return).
        error: String,
        /// When the next attempt begins.
        next_at: WallNs,
    },
}

/// Reply of `stream.preview`: capture-only meters of a device before a stream opens on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    /// Backend.
    pub backend: BackendKind,
    /// Device metered.
    pub device: DeviceId,
    /// Inputs metered: every input of the device, `0 .. channels`.
    pub channels: u16,
    /// Rate it runs at.
    pub sample_rate_hz: u32,
    /// The preview closes unless `stream.preview` names this device again within this.
    pub expires_in_ms: u32,
}

/// How well one input matched the loopback-detection burst.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoopbackCandidate {
    /// Zero-based device input.
    pub input: u16,
    /// Arrival after the burst left the output (exact on a single-callback clock; with
    /// separate callbacks it includes an offset common to every input).
    pub delay: Seconds,
    /// The same in samples.
    pub delay_samples: Samples,
    /// Normalised cross-correlation at that delay, −1 … 1 (negative: polarity inverted).
    pub correlation: f64,
    /// Level of the return relative to the burst; `None` for a silent input.
    pub gain: Option<Db>,
}

/// Reply of `stream.detect_loopback`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoopbackDetection {
    /// Backend.
    pub backend: BackendKind,
    /// Device the inputs were captured from.
    pub input_device: DeviceId,
    /// Device the burst played on.
    pub output_device: DeviceId,
    /// Output the burst played on (zero-based).
    pub output: u16,
    /// RMS level of the burst.
    pub level: Dbfs,
    /// Every input, best match first.
    pub ranked: Vec<LoopbackCandidate>,
    /// The best-ranked input when it correlates as a loopback cable does; `None` when no
    /// input does.
    pub loopback: Option<u16>,
    /// Clock relation of the stream the burst played on.
    pub clock: ClockRelation,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buffer the driver varies (Core Audio reports 0) is never stored as one to ask
    /// for: what was asked stays.
    #[test]
    fn as_opened_keeps_a_varying_buffer_as_asked() {
        let mut o = crate::samples::state().stream.open.expect("sample stream");
        o.buffer_frames = 256;
        assert_eq!(o.as_opened().buffer_frames, Some(256));
        assert_eq!(o.as_opened().sample_rate_hz, Some(o.sample_rate_hz));
        assert_eq!(
            o.as_opened().input_device,
            DeviceSelector::Id {
                id: o.input_device.clone()
            }
        );
        o.buffer_frames = 0;
        o.config.buffer_frames = None;
        assert_eq!(o.as_opened().buffer_frames, None);
        o.config.buffer_frames = Some(512);
        assert_eq!(o.as_opened().buffer_frames, Some(512));
    }
}
