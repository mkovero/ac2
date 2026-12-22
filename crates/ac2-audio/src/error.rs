//! Error types.

use thiserror::Error;

use crate::backend::{BackendKind, Direction};

/// Anything a backend can refuse or fail at.
#[derive(Debug, Error)]
pub enum AudioError {
    /// The backend cannot be used at all here (no JACK server or library, no audio host).
    #[error("{backend:?} backend unavailable: {reason}")]
    Unavailable {
        /// Which backend.
        backend: BackendKind,
        /// Why, and what to do about it.
        reason: Unavailability,
    },
    /// No device matches the selector.
    #[error("no {direction:?} device {selector}")]
    DeviceNotFound {
        /// Direction that was searched.
        direction: Direction,
        /// What was asked for (device id or "default").
        selector: String,
    },
    /// The device exists but cannot do what was asked.
    #[error("unsupported: {0}")]
    Unsupported(#[from] Unsupported),
    /// The request is inconsistent in itself.
    #[error("invalid request: {0}")]
    InvalidRequest(#[from] RequestError),
    /// The host reported an error.
    #[error("{backend:?} backend failed to {operation:?}: {detail}")]
    Backend {
        /// Which backend.
        backend: BackendKind,
        /// What was being done.
        operation: Operation,
        /// Host-supplied detail.
        detail: String,
    },
}

/// Why a backend cannot be used at all, in the operator's words, each with its remedy.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Unavailability {
    /// PipeWire serves audio, but the libjack that was loaded is JACK2's, which finds no
    /// server: PipeWire's own libjack (pipewire-jack) is what talks to it.
    #[error(
        "PipeWire is running but its JACK library isn't in use: install pipewire-jack \
         (e.g. `sudo apt install pipewire-jack`, `sudo pacman -S pipewire-jack`) or start the \
         daemon with `pw-jack ac2d`"
    )]
    PipeWireWithoutJack,
    /// Neither a JACK server nor PipeWire.
    #[error("No JACK server: start JACK (e.g. `jackd -d alsa`) or use PipeWire")]
    NoJackServer,
    /// No libjack could be loaded at all.
    #[error(
        "No JACK library (libjack) is installed: install pipewire-jack where PipeWire runs \
         (e.g. `sudo apt install pipewire-jack`), else JACK2 (e.g. `sudo apt install jackd2`)"
    )]
    NoJackLibrary,
    /// No ASIO driver is registered on this machine. ASIO is the only audio API ac2 uses on
    /// Windows, so a device without its own driver needs FlexASIO, which serves any device
    /// Windows lists through one ASIO driver.
    #[error(
        "No ASIO driver found: ac2 uses ASIO on Windows. Install the interface's own ASIO \
         driver, or FlexASIO (https://github.com/dechamps/FlexASIO) for a device without one \
         (USB measurement mics, class-compliant interfaces, built-in audio)"
    )]
    NoAsioDriver,
    /// The ASIO driver is held by another program. Many drivers serve one client at a
    /// time; the driver loads, then refuses to start or to make buffers.
    #[error(
        "{driver} is in use by another application (close the DAW or other audio program \
         using it)"
    )]
    AsioDriverInUse {
        /// The driver's name.
        driver: String,
    },
    /// The ASIO driver is installed but finds no hardware (the interface is unplugged or
    /// off). `detail` is the driver's own message, if it gave one.
    #[error(
        "{driver} is installed but its interface is not present (connect it and switch it \
         on){}",
        driver_says(.detail)
    )]
    AsioHardwareNotPresent {
        /// The driver's name.
        driver: String,
        /// The driver's own words (`getErrorMessage`); empty when it gave none.
        detail: String,
    },
    /// macOS denies this process the microphone (Core Audio capture).
    #[error(
        "macOS denies ac2 the microphone: allow it in System Settings › Privacy & Security › \
         Microphone (from a terminal, allow the terminal app)"
    )]
    MicrophoneDenied,
    /// Nobody has answered macOS's microphone prompt yet; capture would wait for it.
    #[error(
        "macOS is asking whether ac2 may use the microphone: answer the system prompt, or \
         allow it in System Settings › Privacy & Security › Microphone (from a terminal or \
         ssh, allow the app that started ac2)"
    )]
    MicrophonePending,
    /// Anything else the host reported.
    #[error("{0}")]
    Host(String),
}

fn driver_says(detail: &str) -> String {
    if detail.trim().is_empty() {
        String::new()
    } else {
        format!("; the driver says: {}", detail.trim())
    }
}

/// What a backend was doing when it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Listing devices or capabilities.
    Enumerate,
    /// Creating streams, clients or ports.
    Open,
    /// Starting streams or activating a client.
    Start,
    /// Connecting ports.
    Connect,
}

/// A capability the device does not have.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Unsupported {
    /// The rate is not available (JACK and the fake device run at one fixed rate).
    #[error("sample rate {requested} Hz (device offers {offered})")]
    SampleRate {
        /// Requested rate.
        requested: u32,
        /// Human-readable list of what the device offers.
        offered: String,
    },
    /// The buffer size is not available.
    #[error("buffer of {requested} frames (fixed at {fixed:?})")]
    BufferFrames {
        /// Requested size.
        requested: u32,
        /// The only size the backend runs at, if it is fixed.
        fixed: Option<u32>,
    },
    /// An input channel index beyond the device.
    #[error("input channel {} (device has {available})", u32::from(*.channel) + 1)]
    InputChannel {
        /// Zero-based device channel asked for.
        channel: u16,
        /// Channels the device has.
        available: u16,
    },
    /// More spare inputs than the backend opens (none, on every backend but JACK and the
    /// fake device).
    #[error("{requested} spare inputs ({backend:?} opens {max})")]
    SpareInputs {
        /// Which backend.
        backend: BackendKind,
        /// Spare inputs asked for.
        requested: u16,
        /// Most it opens.
        max: u16,
    },
    /// A replay was asked for an input its recording does not hold.
    #[error("input {} was not recorded", u32::from(*.channel) + 1)]
    InputNotRecorded {
        /// Zero-based device channel asked for.
        channel: u16,
    },
    /// More output channels than the device has.
    #[error("{requested} output channels (device has {available})")]
    OutputChannels {
        /// Requested count.
        requested: u16,
        /// Channels the device has.
        available: u16,
    },
    /// More ports than the backend's fixed per-callback limit.
    #[error("{requested} channels in one direction (limit {max})")]
    TooManyChannels {
        /// Requested count.
        requested: usize,
        /// Backend limit.
        max: usize,
    },
    /// Input and output on two devices of a backend that serves both directions from one
    /// device's callback (ASIO loads one driver per process).
    #[error(
        "input and output on two devices ({input} and {output}): {backend:?} runs both on one device"
    )]
    SeparateDevices {
        /// Which backend.
        backend: BackendKind,
        /// Capture device asked for.
        input: String,
        /// Playback device asked for.
        output: String,
    },
    /// The backend has no driver settings window of its own ([`crate::Backend::control_panel`]).
    #[error("{backend:?} has no driver control panel")]
    ControlPanel {
        /// Which backend.
        backend: BackendKind,
    },
    /// Output columns on a stream whose capture and playback run in separate callbacks on
    /// separate counters: no capture index is the index an output sample was written at.
    #[error(
        "outputs as capture columns: {backend:?} opened input and output on separate devices \
         with no common sample index"
    )]
    OutputColumnsWithoutCommonIndex {
        /// Which backend.
        backend: BackendKind,
    },
    /// No sample format this crate converts is offered in this direction.
    #[error("no supported sample format for {direction:?} at the requested rate and channels")]
    SampleFormat {
        /// Direction that failed.
        direction: Direction,
    },
}

/// A request that cannot be served by any backend.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RequestError {
    /// No capture channels requested; ac2 always measures.
    #[error("input map is empty")]
    EmptyInputMap,
    /// The generator was made for another number of output channels than the stream opens:
    /// it has one slot per output, and checked its routes against its own count.
    #[error("generator made for {generator} outputs, stream has {output_channels}")]
    GeneratorOutputs {
        /// Output channels the generator was made for.
        generator: u16,
        /// Output channels requested.
        output_channels: u16,
    },
    /// The history channel is not one of the stream's output channels.
    #[error("history of out {}, stream has {output_channels} outputs", u32::from(*.channel) + 1)]
    HistoryChannelOutOfRange {
        /// Zero-based output asked for.
        channel: u16,
        /// Output channels requested.
        output_channels: u16,
    },
    /// An output column names an output the stream does not open.
    #[error("column of out {}, stream has {output_channels} outputs", u32::from(*.output) + 1)]
    OutputColumnOutOfRange {
        /// Zero-based output asked for.
        output: u16,
        /// Output channels requested.
        output_channels: u16,
    },
    /// An output asked for as a column twice.
    #[error("out {} asked for as a column twice", u32::from(*.output) + 1)]
    DuplicateOutputColumn {
        /// Zero-based output asked for.
        output: u16,
    },
    /// A duration that must be positive and finite is not (ring or history length).
    #[error("{what} must be a positive, finite number of seconds")]
    BadDuration {
        /// Which field.
        what: &'static str,
    },
    /// A sample rate or buffer size of zero.
    #[error("{what} must be non-zero")]
    Zero {
        /// Which field.
        what: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Channels are counted from zero here and from 1 by every operator who reads these.
    #[test]
    fn a_channel_in_an_error_is_counted_from_one() {
        let input = [
            (
                Unsupported::InputChannel {
                    channel: 8,
                    available: 8,
                },
                "input channel 9 (device has 8)",
            ),
            (
                Unsupported::InputNotRecorded { channel: 2 },
                "input 3 was not recorded",
            ),
        ];
        let output = [
            (
                RequestError::HistoryChannelOutOfRange {
                    channel: 4,
                    output_channels: 2,
                },
                "history of out 5, stream has 2 outputs",
            ),
            (
                RequestError::OutputColumnOutOfRange {
                    output: 4,
                    output_channels: 2,
                },
                "column of out 5, stream has 2 outputs",
            ),
            (
                RequestError::DuplicateOutputColumn { output: 0 },
                "out 1 asked for as a column twice",
            ),
        ];
        for (e, text) in input {
            assert_eq!(e.to_string(), text);
        }
        for (e, text) in output {
            assert_eq!(e.to_string(), text);
        }
    }

    #[test]
    fn no_asio_driver_names_flexasio_for_devices_without_one() {
        let s = AudioError::Unavailable {
            backend: BackendKind::Asio,
            reason: Unavailability::NoAsioDriver,
        }
        .to_string();
        assert!(s.contains("No ASIO driver found"), "{s}");
        assert!(s.contains("https://github.com/dechamps/FlexASIO"), "{s}");
        assert!(s.contains("USB measurement mics"), "{s}");
    }
}
