//! Audio backend trait with explicit capabilities, and sample-indexed multichannel blocks.
//! Backends: JACK on Linux (JACK2, or PipeWire through pipewire-jack), Core Audio on macOS
//! (the HAL through `cahal`), ASIO on Windows, and a simulated device everywhere.
//!
//! # Shape
//!
//! A [`Backend`] lists devices ([`DeviceCaps`]) and opens one [`DuplexStream`] from a
//! [`DuplexRequest`]. Everything after that is shared, backend-independent code:
//!
//! - **Capture.** Each callback becomes one block of interleaved `f32` samples with a
//!   [`BlockHeader`] `{start_sample, frames, channels, flags, callback_ns, capture_ns}`,
//!   carried through two wait-free SPSC rings (samples, then header), whole block or
//!   nothing. Lost blocks, xruns, index gaps and configuration changes travel in-band as
//!   [`BlockFlags`]; consumers reset on [`BlockFlags::BREAKS_CONTINUITY`].
//! - **Output.** Silence unless a [`generator()`] is supplied. The output path fades every
//!   change of audibility over [`FADE_SECONDS`], enforces the request's [`MaxLevel`] on
//!   every sample, records one [`OutputTick`] per callback and keeps a generator history
//!   ([`HistoryReader`]) for the loopback timing monitor.
//! - **Stop.** [`DuplexStream::stop`] (and drop) fades out, waits for silence, then tears
//!   the backend down.
//!
//! # Real-time rules
//!
//! Code that runs in a callback never allocates, locks, blocks or makes syscalls: all
//! buffers are allocated at open, notifications cross threads as atomics, and replaced
//! generator sources are handed back to the control thread to be dropped there.
//!
//! # Audio safety
//!
//! Nothing but zeros is written to an output unless the caller builds a generator, gives it
//! a source and starts it. Automated tests use [`fake`] or a JACK dummy server, never real
//! hardware.
#![deny(unsafe_code)]

pub mod backend;
pub mod block;
pub mod clock;
pub mod error;
pub mod events;
pub mod fake;
pub mod generator;
pub mod history;
pub mod level;
mod load;
pub mod output;
pub mod patch;
pub mod replay;
pub mod stamp;
pub mod stream;
pub mod timer;

#[cfg(any(test, windows))]
#[cfg_attr(not(windows), allow(dead_code))]
mod asio_host;
#[cfg(any(test, target_os = "macos"))]
mod coreaudio_host;
#[cfg(target_os = "linux")]
mod jack_host;
mod rng;

#[cfg(windows)]
pub use asio_host::AsioBackend;
pub use backend::{
    Backend, BackendKind, ClockRelation, ClockSource, Delivery, DeviceCaps, DeviceId,
    DeviceSelector, Direction, DirectionCaps, DriverBuffering, DuplexRequest, FrameRange,
    HistoryRequest, IndexExactness, Negotiated, Presence, RateRange, SHORT_BUFFER_AT_48K,
    SampleFormat, SparePort, StaticLatency, short_buffer_frames,
};
pub use block::{BlockConsumer, BlockFlags, BlockHeader, TransportStats};
#[cfg(target_os = "macos")]
pub use coreaudio_host::CoreAudioBackend;
pub use error::{AudioError, Operation, RequestError, Unavailability, Unsupported};
pub use events::{EventSnapshot, ResetReason};
pub use fake::{
    FAKE_SPARE_INPUTS, FakeBackend, FakeConfig, FakeDriver, FakeEndpoints, FakeReverb, OutageKind,
};
pub use generator::{
    Generation, GeneratorHandle, GeneratorPort, LevelRefused, LevelSink, MAX_ROUTED_CHANNELS,
    Route, RouteError, SignalSource, Slot, SlotError, SourceError, SourceLevel, generator,
};
pub use history::{HistoryError, HistoryReader};
#[cfg(target_os = "linux")]
pub use jack_host::{JackBackend, JackConfig, pipewire_socket};
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use jack_host::{libjack_error_for_test, libjack_guarded_for_test};
pub use level::{Gain, LevelError, MaxLevel};
pub use load::{LoadTotals, StreamHealth};
pub use output::{FADE_SECONDS, OutputSource, OutputState, OutputStats, OutputTick};
pub use patch::{OutputLink, OutputLinks};
pub use replay::{FrameSource, OpenSource, ReplayBackend, ReplayConfig, ReplayMark, ReplaySpeed};
pub use stamp::{ClockPair, HostClocks, StampClock, SystemPair, SystemRead};
#[cfg(target_os = "linux")]
pub use stamp::{MAX_BRACKET_NS, bracket_host_clocks};
pub use stream::{DuplexStream, GraphPatch, Relinked, SpareLink, StopOutcome};
