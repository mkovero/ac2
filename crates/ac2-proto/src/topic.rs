//! Data-socket topics and subscription prefixes.
//!
//! Topic strings: `d/<meas>/<stream>` (measurement streams), `stream/levels` and
//! `stream/preview` (input meters of the stream and of a device preview), `timing`,
//! `evt`, `ka`, `audio/<channel>` (raw capture, rig to rig) and `bins/<meas>/<stage>` (a
//! transfer's bins of one analysis stage) and `hold/<meas>/<kind>` (what its curve has been
//! at since the hold began). `tf/<meas>/group_delay` carries nothing: it asks for the group
//! delay in the measurement's `d/<meas>/tf`.
//! `<meas>` is the decimal [`MeasId`] without sign or leading zeros, so every topic has
//! exactly one spelling and ZMQ prefix matching on `d/<meas>/` selects one measurement.
//! `bins/` stands beside `d/`, so a subscription to every measurement stream does not take
//! the stage bins, which a view asks for stage by stage. `<stage>` is one digit: a topic is
//! never a byte prefix of another stage's. `hold/` stands beside `d/` for the same reason.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::units::MeasId;

/// Longest valid topic, bytes.
pub const MAX_TOPIC_BYTES: usize = 32;

/// Analysis stages a `bins/<meas>/<stage>` topic can name: one decimal digit.
pub const MAX_BIN_STAGES: u8 = 10;

/// A hold over a measurement's live curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldKind {
    /// The highest level of each column.
    Peak,
    /// The lowest and the highest level of each column.
    MinMax,
}

impl HoldKind {
    /// All holds.
    pub const ALL: [HoldKind; 2] = [Self::Peak, Self::MinMax];

    /// Topic segment.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::MinMax => "min_max",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A measurement's published stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    /// Transfer function.
    Tf,
    /// Impulse response view.
    Ir,
    /// Fractional-octave RTA.
    Rta,
    /// Narrowband spectrum.
    Spec,
    /// SPL meter.
    Spl,
    /// Rolling Leq windows of an SPL meter (once a second).
    Leq,
    /// 1/3-octave band Leq of an SPL meter's band meter (once a second).
    BandLeq,
    /// Input meters.
    Levels,
}

impl Stream {
    /// All streams.
    pub const ALL: [Stream; 8] = [
        Self::Tf,
        Self::Ir,
        Self::Rta,
        Self::Spec,
        Self::Spl,
        Self::Leq,
        Self::BandLeq,
        Self::Levels,
    ];

    /// Whether the daemon publishes the stream once a second by design (its values are
    /// per-second windows), rather than at the display rate: a reader judging a frame late
    /// waits longer for these.
    pub fn once_a_second(self) -> bool {
        match self {
            Self::Leq | Self::BandLeq => true,
            Self::Tf | Self::Ir | Self::Rta | Self::Spec | Self::Spl | Self::Levels => false,
        }
    }

    /// Topic segment.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tf => "tf",
            Self::Ir => "ir",
            Self::Rta => "rta",
            Self::Spec => "spec",
            Self::Spl => "spl",
            Self::Leq => "leq",
            Self::BandLeq => "band_leq",
            Self::Levels => "levels",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A data-socket topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Topic {
    /// `d/<meas>/<stream>`.
    Data {
        /// Measurement.
        meas: MeasId,
        /// Stream.
        stream: Stream,
    },
    /// `stream/levels`: meters of every input of the open stream.
    StreamLevels,
    /// `stream/preview`: meters of every input of the previewed device.
    PreviewLevels,
    /// `stream/gonio`: goniometer points of the open stream's pairs.
    StreamGonio,
    /// `preview/gonio`: goniometer points of the previewed device's pairs.
    PreviewGonio,
    /// `timing`: loopback timing monitor.
    Timing,
    /// `evt`: state events.
    Evt,
    /// `ka`: keepalive.
    Ka,
    /// `source/levels`: meters of this rig's own captured inputs with the timing mark the
    /// clocks between rigs are measured from, served only to a rig admitted to this one.
    SourceLevels,
    /// `audio/<channel>`: raw capture of one device input channel, one frame per device
    /// block, served only to a rig admitted to this one.
    Audio {
        /// Device input channel (zero-based).
        channel: u16,
    },
    /// `bins/<meas>/<stage>`: a transfer's bins of one analysis stage, sent only to apps.
    Bins {
        /// Measurement.
        meas: MeasId,
        /// Stage, below [`MAX_BIN_STAGES`].
        stage: u8,
    },
    /// `hold/<meas>/<kind>`: a hold over a measurement's live curve, sent only to apps.
    /// `min_max` is kept only while a client subscribes it; `peak` while the measurement's
    /// peak mode holds.
    Hold {
        /// Measurement.
        meas: MeasId,
        /// Which hold.
        hold: HoldKind,
    },
    /// `tf/<meas>/group_delay`: no frames of its own. While any client subscribes it, the
    /// measurement's `tf` frames carry their group delay
    /// ([`TfFrame::group_delay`](crate::frame::TfFrame::group_delay)).
    GroupDelay {
        /// Measurement.
        meas: MeasId,
    },
    /// `tf/<meas>/phase_turns`: no frames of its own. While any client subscribes it, the
    /// measurement's `tf` frames carry the whole turns that unwrap their phase
    /// ([`TfFrame::phase_turns`](crate::frame::TfFrame::phase_turns)).
    PhaseTurns {
        /// Measurement.
        meas: MeasId,
    },
    /// `tf/<meas>/median_coherence`: no frames of its own. While any client subscribes it,
    /// the measurement's `tf` frames carry their median coherence
    /// ([`TfMeta::coherence`](crate::frame::TfMeta::coherence)).
    MedianCoherence {
        /// Measurement.
        meas: MeasId,
    },
    /// `curve/<meas>/peaks`: no frames of its own. While any client subscribes it, the
    /// measurement's `tf`, `spec` or `rta` frames carry the peaks and dips of their curve
    /// ([`CurvePeaks`](crate::model::CurvePeaks)).
    Peaks {
        /// Measurement.
        meas: MeasId,
    },
}

/// A topic that does not parse.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid topic {0:?}")]
pub struct TopicError(pub String);

impl Topic {
    /// Wire bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_string().into_bytes()
    }

    /// Parse wire bytes.
    pub fn parse(b: &[u8]) -> Result<Self, TopicError> {
        let err = || TopicError(String::from_utf8_lossy(&b[..b.len().min(MAX_TOPIC_BYTES)]).into());
        if b.len() > MAX_TOPIC_BYTES {
            return Err(err());
        }
        let s = std::str::from_utf8(b).map_err(|_| err())?;
        match s {
            "timing" => return Ok(Self::Timing),
            "stream/levels" => return Ok(Self::StreamLevels),
            "source/levels" => return Ok(Self::SourceLevels),
            "stream/preview" => return Ok(Self::PreviewLevels),
            "stream/gonio" => return Ok(Self::StreamGonio),
            "preview/gonio" => return Ok(Self::PreviewGonio),
            "evt" => return Ok(Self::Evt),
            "ka" => return Ok(Self::Ka),
            _ => {}
        }
        if let Some(ch) = s.strip_prefix("audio/") {
            let canonical = !ch.is_empty()
                && ch.bytes().all(|c| c.is_ascii_digit())
                && (ch == "0" || !ch.starts_with('0'));
            let channel = ch
                .parse::<u16>()
                .ok()
                .filter(|_| canonical)
                .ok_or_else(err)?;
            return Ok(Self::Audio { channel });
        }
        let mut it = s.split('/');
        let (Some(root), Some(id), Some(last), None) = (it.next(), it.next(), it.next(), it.next())
        else {
            return Err(err());
        };
        let canonical = !id.is_empty()
            && id.bytes().all(|c| c.is_ascii_digit())
            && (id == "0" || !id.starts_with('0'));
        if !canonical {
            return Err(err());
        }
        let meas = MeasId(id.parse::<u32>().map_err(|_| err())?);
        match (root, last.as_bytes()) {
            ("d", _) => Ok(Self::Data {
                meas,
                stream: Stream::parse(last).ok_or_else(err)?,
            }),
            ("bins", &[d]) if d.is_ascii_digit() => Ok(Self::Bins {
                meas,
                stage: d - b'0',
            }),
            ("hold", _) => Ok(Self::Hold {
                meas,
                hold: HoldKind::parse(last).ok_or_else(err)?,
            }),
            ("tf", b"group_delay") => Ok(Self::GroupDelay { meas }),
            ("tf", b"phase_turns") => Ok(Self::PhaseTurns { meas }),
            ("tf", b"median_coherence") => Ok(Self::MedianCoherence { meas }),
            ("curve", b"peaks") => Ok(Self::Peaks { meas }),
            _ => Err(err()),
        }
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Data { meas, stream } => write!(f, "d/{}/{}", meas.0, stream.as_str()),
            Self::StreamLevels => f.write_str("stream/levels"),
            Self::SourceLevels => f.write_str("source/levels"),
            Self::PreviewLevels => f.write_str("stream/preview"),
            Self::StreamGonio => f.write_str("stream/gonio"),
            Self::PreviewGonio => f.write_str("preview/gonio"),
            Self::Timing => f.write_str("timing"),
            Self::Evt => f.write_str("evt"),
            Self::Ka => f.write_str("ka"),
            Self::Audio { channel } => write!(f, "audio/{channel}"),
            Self::Bins { meas, stage } => {
                // One digit is the whole stage field: a wider one would not parse back.
                debug_assert!(*stage < MAX_BIN_STAGES, "bin stage {stage}");
                write!(f, "bins/{}/{stage}", meas.0)
            }
            Self::Hold { meas, hold } => write!(f, "hold/{}/{}", meas.0, hold.as_str()),
            Self::GroupDelay { meas } => write!(f, "tf/{}/group_delay", meas.0),
            Self::PhaseTurns { meas } => write!(f, "tf/{}/phase_turns", meas.0),
            Self::MedianCoherence { meas } => write!(f, "tf/{}/median_coherence", meas.0),
            Self::Peaks { meas } => write!(f, "curve/{}/peaks", meas.0),
        }
    }
}

/// On the ctrl socket a topic goes as its string, the one spelling the data socket uses.
impl Serialize for Topic {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Topic {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(s.as_bytes()).map_err(serde::de::Error::custom)
    }
}

/// On the data socket a subscription goes as its prefix string.
impl Serialize for Subscription {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let p = self.prefix();
        s.serialize_str(std::str::from_utf8(&p).map_err(serde::ser::Error::custom)?)
    }
}

impl<'de> Deserialize<'de> for Subscription {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse_prefix(s.as_bytes()).map_err(serde::de::Error::custom)
    }
}

/// A data-socket subscription, as a prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subscription {
    /// Every measurement stream (`d/`).
    AllData,
    /// Every stream of one measurement (`d/<meas>/`).
    Meas(MeasId),
    /// The stream's and the preview's input meters and the stream's goniometer
    /// (`stream/`).
    InputMeters,
    /// Exactly one topic.
    Topic(Topic),
}

impl Subscription {
    /// Prefix bytes for `ZMQ_SUBSCRIBE`.
    pub fn prefix(&self) -> Vec<u8> {
        match self {
            Self::AllData => b"d/".to_vec(),
            Self::Meas(m) => format!("d/{}/", m.0).into_bytes(),
            Self::InputMeters => b"stream/".to_vec(),
            Self::Topic(t) => t.to_bytes(),
        }
    }

    /// Whether a received topic falls under this subscription (what ZMQ's prefix filter
    /// does, but on parsed topics so `ka` never matches a hypothetical `kaX`).
    pub fn matches(&self, topic: &Topic) -> bool {
        match (self, topic) {
            (Self::AllData, Topic::Data { .. }) => true,
            (Self::Meas(m), Topic::Data { meas, .. }) => m == meas,
            (
                Self::InputMeters,
                Topic::StreamLevels | Topic::PreviewLevels | Topic::StreamGonio,
            ) => true,
            (Self::Topic(t), other) => t == other,
            _ => false,
        }
    }

    /// The subscription whose [`Subscription::prefix`] is `b`: `d/`, `stream/`,
    /// `d/<meas>/` (canonical, as a topic spells it) or a whole topic.
    pub fn parse_prefix(b: &[u8]) -> Result<Self, TopicError> {
        match b {
            b"d/" => return Ok(Self::AllData),
            b"stream/" => return Ok(Self::InputMeters),
            _ => {}
        }
        if let Some(id) = b.strip_prefix(b"d/").and_then(|r| r.strip_suffix(b"/"))
            && !id.contains(&b'/')
        {
            // The measurement id spelled as a topic spells it: parse a topic of it.
            let mut t = b.to_vec();
            t.extend_from_slice(b"tf");
            if let Ok(Topic::Data { meas, .. }) = Topic::parse(&t) {
                return Ok(Self::Meas(meas));
            }
        }
        Topic::parse(b).map(Self::Topic)
    }

    /// The subscriptions a client needs before `state.snapshot` (Q5 step 1).
    pub fn sync_set() -> [Subscription; 2] {
        [Self::Topic(Topic::Evt), Self::Topic(Topic::Ka)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_canonical() {
        for s in Stream::ALL {
            for m in [0, 1, 12, u32::MAX] {
                let t = Topic::Data {
                    meas: MeasId(m),
                    stream: s,
                };
                assert_eq!(Topic::parse(&t.to_bytes()), Ok(t));
                assert!(Subscription::Meas(MeasId(m)).prefix().len() <= MAX_TOPIC_BYTES);
                assert!(
                    t.to_bytes()
                        .starts_with(&Subscription::Meas(MeasId(m)).prefix())
                );
            }
        }
        for t in [
            Topic::Evt,
            Topic::Ka,
            Topic::Timing,
            Topic::StreamLevels,
            Topic::PreviewLevels,
            Topic::StreamGonio,
            Topic::PreviewGonio,
            Topic::SourceLevels,
            Topic::Audio { channel: 0 },
            Topic::Audio { channel: u16::MAX },
            Topic::GroupDelay {
                meas: MeasId(u32::MAX),
            },
            Topic::PhaseTurns { meas: MeasId(0) },
            Topic::MedianCoherence { meas: MeasId(3) },
            Topic::Peaks { meas: MeasId(7) },
        ] {
            assert_eq!(Topic::parse(&t.to_bytes()), Ok(t));
        }
        for bad in ["audio/", "audio/01", "audio/65536", "audio/x", "audio/1/2"] {
            assert!(Topic::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(!Subscription::InputMeters.matches(&Topic::PreviewGonio));
        // A rig's own meters for another rig are not among an app's input meters.
        assert!(!Subscription::InputMeters.matches(&Topic::SourceLevels));
        assert!(
            !Topic::SourceLevels
                .to_bytes()
                .starts_with(&Subscription::InputMeters.prefix())
        );
        for t in [
            Topic::StreamLevels,
            Topic::PreviewLevels,
            Topic::StreamGonio,
        ] {
            assert!(
                t.to_bytes()
                    .starts_with(&Subscription::InputMeters.prefix())
            );
            assert!(Subscription::InputMeters.matches(&t));
            assert!(!Subscription::AllData.matches(&t));
        }
        assert!(Topic::parse(b"stream/").is_err());
        assert!(Topic::parse(b"stream/levelsx").is_err());
        for bad in [
            &b"d/01/tf"[..],
            b"d/+1/tf",
            b"d//tf",
            b"d/1/tf/",
            b"d/1/xx",
            b"tf/1/phase",
            b"tf/01/group_delay",
            b"curve/1/median_coherence",
            b"tf/1/peaks",
            b"curve/01/peaks",
            b"d/4294967296/tf",
            b"kaa",
            b"\xff",
            b"",
        ] {
            assert!(Topic::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn prefixes_parse_back() {
        let subs = [
            Subscription::AllData,
            Subscription::InputMeters,
            Subscription::Meas(MeasId(0)),
            Subscription::Meas(MeasId(12)),
            Subscription::Topic(Topic::Ka),
            Subscription::Topic(Topic::StreamGonio),
            Subscription::Topic(Topic::Data {
                meas: MeasId(4),
                stream: Stream::BandLeq,
            }),
        ];
        for s in subs {
            assert_eq!(Subscription::parse_prefix(&s.prefix()), Ok(s));
        }
        for bad in [&b"d/01/"[..], b"d//", b"d/1/x/", b"", b"stream", b"d"] {
            assert!(Subscription::parse_prefix(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn prefixes_do_not_collide() {
        let one = Subscription::Meas(MeasId(1)).prefix();
        let t12 = Topic::Data {
            meas: MeasId(12),
            stream: Stream::Tf,
        };
        assert!(!t12.to_bytes().starts_with(&one));
        assert!(!Subscription::Meas(MeasId(1)).matches(&t12));
        assert!(Subscription::AllData.matches(&t12));
        assert!(!Subscription::AllData.matches(&Topic::Ka));
    }
}
