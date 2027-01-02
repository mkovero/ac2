//! The rig entity: settings that belong to the daemon's machine rather than to a session,
//! where cues go, how sending fares and the state of every cue.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use super::{ArtnetFade, ArtnetSocket, ArtnetTarget, DmxLevel, LevelsSettings, RigCue, SacnTarget};
use crate::units::{Dbfs, Rev, WallNs};

/// One of the rig's DMX outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DmxOutput {
    /// Art-Net (`rig.artnet_target`).
    Artnet,
    /// sACN, E1.31 (`rig.sacn_target`).
    Sacn,
}

/// How sending to one kind of receiver (OSC, Art-Net, sACN) fares.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputStatus {
    /// Packets sent since the daemon started.
    pub sent: u64,
    /// The latest send error, as the operating system said it; `None` once a send works.
    pub last_error: Option<String>,
}

/// The rig entity: settings that belong to the daemon's machine rather than to a session,
/// and the monitor running on them (never deleted).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rig {
    /// Rev at which these settings were last committed; `osc.target`, `artnet.target`,
    /// `sacn.target`, `artnet.fade`, `rig.monitor_at_start`, `rig.resume_stream_at_start` and
    /// `levels.set` name it as their `base`.
    pub rev: Rev,
    /// Where OSC cues go (an IP literal and port); `None`: nowhere.
    #[serde(with = "opt_addr")]
    pub osc_target: Option<SocketAddr>,
    /// Where the Art-Net universe goes; `None`: nowhere.
    pub artnet_target: Option<ArtnetTarget>,
    /// How long the DMX channels take to move to a new cue frame (0: they jump), on every
    /// DMX output (Art-Net and sACN carry the same frame).
    pub artnet_fade: ArtnetFade,
    /// Where the sACN universe goes; `None`: nowhere.
    pub sacn_target: Option<SacnTarget>,
    /// At start the daemon reopens the last stream's device capture-only, so the rig
    /// measurements meter with no client connected.
    pub monitor_at_start: bool,
    /// In force this run: at start the daemon reopens the stream a client had open when
    /// it stopped, outputs and all, with the generator disarmed, so the restored
    /// measurements run with no client connected.
    pub resume_stream_at_start: bool,
    /// The stream a restart reopens, as the rig settings file holds it: as it opened
    /// (backend, devices, rate and buffer resolved, never a default), kept on disk from
    /// the moment it opened. `None`: a restart reopens nothing (the setting off on disk,
    /// the stream closed by a client, a recording replayed, or nothing opened since the
    /// setting was turned on). Changes without moving [`Self::rev`].
    pub resume_stream: Option<super::StreamConfig>,
    /// The latest change of the two above could not be written, in the system's words: the
    /// file still holds [`Self::resume_stream`] (and the setting as before), and the daemon
    /// writes it again every second until it can. Changes without moving [`Self::rev`].
    pub resume_not_stored: Option<String>,
    /// What the monitor at start opens and meters (the rig meters, the audio configuration)
    /// was changed and could not be written, in the system's words: the file still holds
    /// what was before, and the daemon writes it again until it can. Changes without moving
    /// [`Self::rev`].
    pub monitor_not_stored: Option<String>,
    /// This run's resume at start. Changes without moving [`Self::rev`].
    pub resume_progress: ResumeProgress,
    /// The programme meters' ballistic, correlator window, over threshold and correlation
    /// gate: the daemon computes these quantities, so it owns the choice and every client
    /// reads the same bar.
    pub levels: LevelsSettings,
    /// The host's time zone, read from the OS at start and once a minute: the band
    /// meter's day and night follow it, and the logs name it.
    pub zone: super::TimeZone,
    /// Sending OSC.
    pub osc: OutputStatus,
    /// Sending Art-Net.
    pub artnet: OutputStatus,
    /// How the Art-Net socket is bound: on Art-Net's port, or not.
    pub artnet_socket: ArtnetSocket,
    /// Sending sACN.
    pub sacn: OutputStatus,
    /// The cue universe's channels above 0, in channel order: what the cues' current states
    /// make (whether or not a target is set).
    pub dmx: Vec<DmxLevel>,
    /// Every cued subject's state.
    pub cues: Vec<RigCue>,
    /// State files the daemon did not read when it started, so that it started and metered
    /// anyway: found damaged (a power cut, a full disk, a hand edit), or written by another
    /// format version (a deploy across a format change); set aside or left out. For the
    /// daemon's lifetime.
    pub damaged_files: Vec<DamagedFile>,
}

/// A state file the daemon did not read at start ([`Rig::damaged_files`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamagedFile {
    /// What the file held.
    pub kind: StateFile,
    /// Why it was not read.
    pub cause: SetAsideCause,
    /// The file as found, on the daemon host.
    pub path: String,
    /// Where it was moved; `None`: left where it was (overwritten by the next write).
    pub set_aside_as: Option<String>,
    /// What was wrong with it (for [`SetAsideCause::Damaged`]), and what the daemon did
    /// instead.
    pub reason: String,
    /// Rig settings from which no max level was read (by any cause): the max level
    /// this start began at. A fact of the start, not the level now: the operator may have
    /// set another since. `None` for every other file, and when a level was read.
    pub start_max_level: Option<Dbfs>,
    /// When the daemon found it.
    pub at: WallNs,
}

/// Why a state file was not read at start ([`DamagedFile::cause`]). A file of another
/// format version is whole: it is kept for the build that wrote it, or for a converter,
/// and what it held is lost to this run only, which the operator must hear in other words
/// than for a torn file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SetAsideCause {
    /// Torn, garbage, or holding what this build refuses.
    Damaged,
    /// Written by another format version of that file, which this build does not read.
    OtherVersion {
        /// The format version the file was written by (one beyond `u32` reads as
        /// `u32::MAX`).
        found: u32,
        /// The one format version of that file this build reads.
        reads: u32,
    },
}

/// Where this run's resume at start stands ([`Rig::resume_progress`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResumeProgress {
    /// Nothing pending: the setting off, nothing stored, or the stream reopened.
    #[default]
    Idle,
    /// The stored stream did not open as stored yet: tried again for up to `window_s`
    /// after the daemon's start, never later. A span, not a time of day, so that no viewer
    /// reads it against a clock other than the daemon's.
    Waiting {
        /// How long after the daemon's start the attempts run, in seconds.
        window_s: u32,
        /// Why the last attempt did not open it, in the backend's words.
        error: String,
    },
    /// Given up for this run: the stored stream did not open as stored (or the rig
    /// settings could not be written, so a close would not be kept). The stored stream is
    /// kept for the next start.
    NotResumed {
        /// Why, in the backend's or the system's words.
        error: String,
        /// The monitor at start's capture-only open stands in.
        capture_only: bool,
    },
}

/// Which of the daemon's state files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateFile {
    /// The autosave's manifest (the measurements and traces).
    Autosave,
    /// One trace's data in the autosave.
    Trace,
    /// An SPL meter's log (autosave or rig logs).
    SplLog,
    /// An SPL meter's band log.
    BandLog,
    /// The working state (`working.json`: origin, unsaved changes).
    Working,
    /// The rig settings (`rig.json`: rig meters, monitor at start, max level, cue targets).
    RigSettings,
    /// The rig meters' logs' manifest.
    RigLogs,
    /// The calibration store.
    Calibrations,
    /// The server key pair.
    ServerKey,
    /// The clients allowed to connect over the network.
    AuthorizedClients,
    /// The daemon's identity (`rig-id`).
    RigId,
    /// The network setting (`network.json`).
    NetworkSettings,
    /// A room plan of the plan library (`plans/<name>.json`).
    Plan,
}

/// `Option<SocketAddr>` as `"ip:port"` text: msgpack has no address type, and the text
/// reads the same in every client language.
pub(crate) mod opt_addr {
    use std::net::SocketAddr;

    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(
        a: &Option<SocketAddr>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match a {
            Some(a) => s.serialize_some(&a.to_string()),
            None => s.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<SocketAddr>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|s| s.parse().map_err(D::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CueState, CueSubject, DmxChannel, PeakQuantity, PortAddress};
    use crate::units::MeasId;

    #[test]
    fn rig_round_trips_with_its_addresses_as_text() {
        let rig = Rig {
            rev: Rev(7),
            osc_target: Some("192.168.1.20:9000".parse().expect("valid")),
            artnet_target: Some(ArtnetTarget {
                addr: "192.168.1.255:6454".parse().expect("valid"),
                universe: PortAddress::from_parts(0, 0, 1).expect("valid"),
            }),
            artnet_fade: ArtnetFade::new(2.5).expect("valid"),
            sacn_target: Some(crate::model::SacnTarget {
                dest: crate::model::SacnDest::Unicast {
                    addr: std::net::Ipv4Addr::new(192, 168, 1, 60),
                },
                universe: crate::model::SacnUniverse::new(1).expect("valid"),
                priority: crate::model::SacnPriority::DEFAULT,
            }),
            monitor_at_start: true,
            resume_stream_at_start: true,
            resume_stream: Some(crate::model::StreamConfig {
                backend: None,
                input_device: crate::model::DeviceSelector::Default,
                output_device: crate::model::DeviceSelector::Default,
                input_channels: vec![0, 1],
                spare_inputs: 0,
                output_channels: 2,
                sample_rate_hz: Some(48_000),
                buffer_frames: None,
                loopback: None,
                remote_inputs: Vec::new(),
                link_offset: None,
                stimulus_outputs: Vec::new(),
            }),
            resume_not_stored: Some("Read-only file system (os error 30)".into()),
            monitor_not_stored: Some("Read-only file system (os error 30)".into()),
            resume_progress: ResumeProgress::Waiting {
                window_s: 120,
                error: "no such device".into(),
            },
            levels: LevelsSettings {
                ballistic: crate::model::Ballistic::Type2,
                ..LevelsSettings::default()
            },
            damaged_files: Vec::new(),
            zone: crate::model::TimeZone {
                name: None,
                utc_offset_s: -12_600,
            },
            osc: OutputStatus {
                sent: 3,
                last_error: Some("unreachable".into()),
            },
            artnet: OutputStatus {
                sent: 9,
                last_error: None,
            },
            artnet_socket: ArtnetSocket::NotConforming {
                from_port: 40_000,
                reason: crate::model::ArtnetBindFailure::PortTaken,
                os_error: "Address in use".into(),
            },
            sacn: OutputStatus::default(),
            dmx: vec![DmxLevel {
                channel: DmxChannel::new(12).expect("valid"),
                value: 255,
            }],
            cues: vec![RigCue {
                meas: MeasId(2),
                subject: CueSubject::Peak {
                    quantity: PeakQuantity::LcPeak,
                },
                state: CueState::Near,
            }],
        };
        let b = rmp_serde::to_vec_named(&rig).expect("valid");
        assert_eq!(rmp_serde::from_slice::<Rig>(&b).expect("valid"), rig);
        let v: rmpv_like::Value = rmp_serde::from_slice(&b).expect("valid");
        assert_eq!(v.osc_target.as_deref(), Some("192.168.1.20:9000"));
        assert_eq!(v.artnet_target.addr, "192.168.1.255:6454");
    }

    /// Just the address fields, decoded as the text they are on the wire.
    mod rmpv_like {
        #[derive(serde::Deserialize)]
        pub struct Value {
            pub osc_target: Option<String>,
            pub artnet_target: Target,
        }
        #[derive(serde::Deserialize)]
        pub struct Target {
            pub addr: String,
        }
    }
}
