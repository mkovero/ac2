//! The audio backends a front end (the `ac2d` binary, an app embedding the daemon) can name.
//!
//! Each platform has one real backend: JACK on Linux (JACK2, or PipeWire through
//! pipewire-jack; there is no ALSA backend), Core Audio on macOS (`coreaudio`, the HAL
//! through `cahal`), ASIO on Windows.
//! The simulated rig is never a fallback: a fake device must never stand in for a missing
//! real one, so it runs only when named.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use ac2_audio::fake::{FakeDrive, FakePath, FakeReverb, InputContent, Pace};
use ac2_audio::{Backend, FakeBackend, FakeConfig};

/// A backend by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// The Core Audio HAL directly, one IOProc per device; macOS.
    CoreAudio,
    /// JACK (JACK2, or PipeWire through pipewire-jack); Linux.
    Jack,
    /// ASIO drivers; Windows.
    Asio,
    /// A simulated rig ([`FAKE_RIG`]); never real audio.
    Fake,
}

impl BackendChoice {
    /// This platform's real backend, and the default: JACK on Linux, ASIO on Windows, Core
    /// Audio on macOS.
    pub const fn platform() -> Self {
        if cfg!(target_os = "linux") {
            Self::Jack
        } else if cfg!(windows) {
            Self::Asio
        } else {
            Self::CoreAudio
        }
    }

    /// The name `--backend` takes.
    pub fn name(self) -> &'static str {
        match self {
            Self::CoreAudio => "coreaudio",
            Self::Jack => "jack",
            Self::Asio => "asio",
            Self::Fake => "fake",
        }
    }
}

impl fmt::Display for BackendChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for BackendChoice {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "coreaudio" => Ok(Self::CoreAudio),
            "jack" => Ok(Self::Jack),
            "asio" => Ok(Self::Asio),
            "fake" => Ok(Self::Fake),
            other => Err(format!(
                "unknown backend {other} ({} or fake)",
                Self::platform()
            )),
        }
    }
}

/// What the fake backend simulates, in real time: output 1 → input 1 through a loopback
/// cable (32 samples) and output 1 → input 2 through an "acoustic" path (5 ms, −6 dB, a
/// little noise), so a transfer measurement with reference 1 and measurement 2 shows a
/// real delay and magnitude once a stimulus plays. The acoustic path's driver distorts
/// ([`FAKE_RIG_DISTORTION`]): a sweep measurement shows known H2 and H3. Output 1 → input 3
/// is a mic in a hall ([`FAKE_RIG_HALL`]): direct sound after 10 ms and a diffuse tail of a
/// known reverberation time, for the room parameters of a sweep. The times are at the
/// default 48 kHz: the delays are in frames, so at another `--fake-rate` they scale by
/// 48 kHz / rate (the T60 is in seconds and holds).
pub const FAKE_RIG: &str = "fake rig: out 1 → in 1 loopback (32 samples), out 1 → in 2 \
                            acoustic (5 ms, −6 dB; H2 −40 dB, H3 −50 dB at −20 dBFS), out 1 → \
                            in 3 hall (10 ms, T60 0.8 s)";

/// The fake rig's hall (output 1 → input 3): its tail falls 60 dB in 0.8 s at every
/// frequency.
pub const FAKE_RIG_HALL: FakeReverb = FakeReverb {
    t60_s: 0.8,
    level: 2.0,
};

/// The fake rig's acoustic path is `y = x + c2·x² + c3·x³` before the room: at a sweep of
/// −20 dBFS (peak 0.1) the second harmonic is `c2·0.1/2` = −40 dB and the third
/// `c3·0.01/4` ≈ −50 dB re the fundamental; each harmonic falls with the level (H2 10 dB, H3
/// 20 dB per 10 dB less).
pub const FAKE_RIG_DISTORTION: [f64; 2] = [0.2, 1.265];

/// The simulated rig's device shape: what `ac2d --backend fake` can be told to simulate
/// beyond [`FAKE_RIG`]'s paths, which every shape keeps (so it needs 3 inputs and 1 output).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FakeShape {
    /// Device input channels.
    pub inputs: u16,
    /// Device output channels.
    pub outputs: u16,
    /// Rate, Hz: the device runs only at it.
    pub sample_rate: u32,
    /// Frames per callback: the device runs only at it.
    pub period: u32,
    /// Device clock against the host's clock, ppm; positive = the device fast, so it
    /// delivers more samples per host second and its block stamps advance by
    /// `period / rate · (1 − ppm·1e-6)` per block.
    pub clock_ppm: f64,
    /// What the inputs carry beside the rig's paths.
    pub signal: FakeSignal,
}

impl Default for FakeShape {
    fn default() -> Self {
        Self {
            inputs: 4,
            outputs: 2,
            sample_rate: 48_000,
            period: 256,
            clock_ppm: 0.0,
            signal: FakeSignal::Silence,
        }
    }
}

/// Input content of the simulated rig beside its paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakeSignal {
    /// Nothing: an input hears only what a path brings from an output.
    Silence,
    /// One sine per input, each its own frequency and level
    /// ([`ac2_audio::fake::tone_hz`], [`ac2_audio::fake::tone_dbfs`]).
    Tones,
}

impl FromStr for FakeSignal {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "silence" => Ok(Self::Silence),
            "tones" => Ok(Self::Tones),
            other => Err(format!("unknown signal {other} (silence or tones)")),
        }
    }
}

/// The fixed names of the rig's first inputs and outputs; the rest are numbered.
const RIG_INPUTS: [&str; 4] = ["Loop return", "Room mic", "Hall mic", "Line 4"];
const RIG_OUTPUTS: [&str; 2] = ["Out 1 (speaker + loop)", "Out 2"];

fn names(fixed: &[&str], count: u16, prefix: &str) -> Vec<String> {
    (0..usize::from(count))
        .map(|i| {
            fixed
                .get(i)
                .map_or_else(|| format!("{prefix} {}", i + 1), |s| (*s).to_owned())
        })
        .collect()
}

fn fake_config(shape: FakeShape) -> Result<FakeConfig, String> {
    const LOOP: u32 = 32;
    if shape.inputs < 3 || shape.outputs < 1 {
        return Err("the fake rig needs at least 3 inputs and 1 output".into());
    }
    // Delays are in frames: the paths' times (5 ms, 10 ms) hold at 48 kHz and scale by
    // 48 kHz / rate otherwise, which is all a load or clock harness needs of them.
    Ok(FakeConfig {
        sample_rate: shape.sample_rate,
        block_frames: shape.period,
        inputs: shape.inputs,
        outputs: shape.outputs,
        audio_clock_ppm: shape.clock_ppm,
        input_content: match shape.signal {
            FakeSignal::Silence => InputContent::Silence,
            FakeSignal::Tones => InputContent::Tones,
        },
        drive: FakeDrive::Thread(Pace::Realtime),
        paths: vec![
            FakePath::loopback(0, 0, LOOP),
            FakePath::acoustic(0, 1, LOOP + 240, vec![0.5], 1e-4)
                .distorting(FAKE_RIG_DISTORTION.to_vec()),
            FakePath::acoustic(0, 2, LOOP + 480, vec![0.25], 1e-5).reverberant(FAKE_RIG_HALL),
        ],
        input_names: Some(names(&RIG_INPUTS, shape.inputs, "Line")),
        output_names: Some(names(&RIG_OUTPUTS, shape.outputs, "Out")),
        ..FakeConfig::default()
    })
}

/// The simulated rig ([`FAKE_RIG`]) as itself, for a test that makes its device stall or
/// vanish (`FakeBackend::stall`, `vanish`) under a daemon running on a clone of it.
pub fn fake_rig() -> Result<FakeBackend, String> {
    FakeBackend::new(fake_config(FakeShape::default())?).map_err(|e| e.to_string())
}

/// The simulated rig on a device of `shape`.
///
/// A shaped rig is a harness's: it counts an xrun whenever the simulation falls a period
/// behind real time, so a load read on it is never taken on a fake that could not keep up.
pub fn fake_rig_shaped(shape: FakeShape) -> Result<FakeBackend, String> {
    FakeBackend::new(FakeConfig {
        late_xruns: true,
        ..fake_config(shape)?
    })
    .map_err(|e| e.to_string())
}

/// The simulated rig listed as an input-only and an output-only device, the way an OS lists
/// a built-in mic beside built-in speakers: a stream plays on it only when its output
/// device is chosen apart from its input device.
pub fn fake_rig_endpoints() -> Result<FakeBackend, String> {
    FakeBackend::new(FakeConfig {
        endpoints: ac2_audio::FakeEndpoints::Split,
        ..fake_config(FakeShape::default())?
    })
    .map_err(|e| e.to_string())
}

/// What a backend is, for the operator choosing one.
pub(crate) fn describe(kind: ac2_audio::BackendKind) -> String {
    match kind {
        ac2_audio::BackendKind::Jack => "JACK audio server (JACK2, or PipeWire's JACK): every \
                                         port on one clock, rate and buffer set by the server"
            .into(),
        ac2_audio::BackendKind::CoreAudio => "Core Audio (the HAL directly): one callback \
                                              per device serves input and output on its own \
                                              clock"
            .into(),
        ac2_audio::BackendKind::Fake => {
            "Simulated rig (no audio): out 1 returns on in 1 (loop) and in 2 (room)".into()
        }
        ac2_audio::BackendKind::Replay => "A recording played back (capture only)".into(),
        ac2_audio::BackendKind::Asio => "ASIO drivers: one driver serves input and output on \
                                         its own clock, rate and buffer set with its control \
                                         panel"
            .into(),
    }
}

/// Every backend a daemon started on `choice` offers. A platform has one real backend, and
/// the simulated rig is offered only when named, and alone.
pub fn backends(choice: BackendChoice) -> Result<Vec<Arc<dyn Backend>>, String> {
    Ok(vec![backend(choice)?])
}

/// [`backends`], the simulated rig on a device of `shape` when one is given. Any shape
/// given for a real backend is refused, the default one too: a harness line that lost its
/// `--backend fake` must not open a real device.
pub fn backends_shaped(
    choice: BackendChoice,
    shape: Option<FakeShape>,
) -> Result<Vec<Arc<dyn Backend>>, String> {
    match (choice, shape) {
        (BackendChoice::Fake, Some(s)) => Ok(vec![Arc::new(fake_rig_shaped(s)?)]),
        (_, None) => backends(choice),
        (_, Some(_)) => Err(format!(
            "--fake-* options need --backend fake; refused with --backend {choice}"
        )),
    }
}

/// Builds the backend `choice` names; a backend this platform does not have is refused
/// with what to use instead.
pub fn backend(choice: BackendChoice) -> Result<Arc<dyn Backend>, String> {
    match choice {
        BackendChoice::Fake => Ok(Arc::new(fake_rig()?)),
        #[cfg(target_os = "linux")]
        BackendChoice::Jack => Ok(Arc::new(ac2_audio::JackBackend::new(
            ac2_audio::JackConfig::default(),
        ))),
        #[cfg(target_os = "macos")]
        BackendChoice::CoreAudio => Ok(Arc::new(ac2_audio::CoreAudioBackend::new())),
        #[cfg(not(target_os = "macos"))]
        BackendChoice::CoreAudio => Err(format!(
            "Core Audio is macOS only; use --backend {}",
            BackendChoice::platform()
        )),
        #[cfg(not(target_os = "linux"))]
        BackendChoice::Jack => Err(format!(
            "JACK is supported on Linux only; use --backend {}",
            BackendChoice::platform()
        )),
        #[cfg(windows)]
        BackendChoice::Asio => Ok(Arc::new(ac2_audio::AsioBackend::new())),
        #[cfg(not(windows))]
        BackendChoice::Asio => Err(format!(
            "ASIO is supported on Windows only; use --backend {}",
            BackendChoice::platform()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_fake_builds() {
        for c in [
            BackendChoice::CoreAudio,
            BackendChoice::Jack,
            BackendChoice::Asio,
            BackendChoice::Fake,
        ] {
            assert_eq!(c.name().parse::<BackendChoice>(), Ok(c));
        }
        assert!("alsa".parse::<BackendChoice>().is_err());
        assert!("cpal".parse::<BackendChoice>().is_err());
        assert!(backend(BackendChoice::Fake).is_ok());
    }

    #[test]
    fn a_shaped_rig_runs_at_its_shape_and_only_on_the_fake() {
        let shape = FakeShape {
            inputs: 64,
            outputs: 8,
            sample_rate: 96_000,
            period: 128,
            clock_ppm: 50.0,
            signal: FakeSignal::Tones,
        };
        let c = fake_config(shape).expect("config");
        assert_eq!(
            (c.inputs, c.outputs, c.sample_rate, c.block_frames),
            (64, 8, 96_000, 128)
        );
        assert_eq!(c.audio_clock_ppm, 50.0);
        assert_eq!(c.input_content, InputContent::Tones);
        let names = c.input_names.expect("named");
        assert_eq!(
            (names[0].as_str(), names[63].as_str()),
            ("Loop return", "Line 64")
        );
        assert!(fake_rig_shaped(shape).is_ok());
        assert_eq!(
            fake_config(FakeShape::default()).expect("default").inputs,
            4
        );
        assert!(fake_rig_shaped(FakeShape { inputs: 2, ..shape }).is_err());
        assert!(backends_shaped(BackendChoice::platform(), Some(shape)).is_err());
        let default = backends_shaped(BackendChoice::platform(), Some(FakeShape::default()));
        assert!(
            default.is_err_and(|e| e.contains("--backend fake")),
            "a shape at its defaults is refused on a real backend too"
        );
        assert!(backends_shaped(BackendChoice::Fake, None).is_ok());
        assert_eq!("tones".parse::<FakeSignal>(), Ok(FakeSignal::Tones));
        assert!("noise".parse::<FakeSignal>().is_err());
    }

    #[test]
    fn one_real_backend_per_platform_and_the_simulated_rig_alone() {
        let kinds = |c| {
            backends(c)
                .expect("backends")
                .iter()
                .map(|b| b.kind())
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(BackendChoice::Fake), [ac2_audio::BackendKind::Fake]);
        let real = kinds(BackendChoice::platform());
        let platform = if cfg!(target_os = "linux") {
            ac2_audio::BackendKind::Jack
        } else if cfg!(windows) {
            ac2_audio::BackendKind::Asio
        } else {
            ac2_audio::BackendKind::CoreAudio
        };
        assert_eq!(real, [platform]);
        for other in [
            BackendChoice::CoreAudio,
            BackendChoice::Jack,
            BackendChoice::Asio,
        ]
        .into_iter()
        .filter(|c| *c != BackendChoice::platform())
        {
            match backend(other) {
                Err(e) => assert!(e.contains("--backend"), "{other}: {e}"),
                Ok(_) => panic!("{other}: another platform's backend is refused"),
            }
        }
    }
}
