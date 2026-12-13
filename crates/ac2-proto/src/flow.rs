//! Flow control on the data socket: the daemon's ROUTER and one DEALER per client
//! connection (`docs/protocol.md` §5.8).
//!
//! A client states a byte window; the daemon keeps at most that many frame bytes in flight
//! towards it and the client returns credit for what it read. A frame that waits for credit
//! is replaced by the topic's newer one, so a slow link receives the newest frame of every
//! topic in turn and its delay stays the window divided by the link rate. Events,
//! keepalives and these notices travel outside the window in a bound of their own
//! ([`EVENT_BOUND`]): an event can be neither replaced nor dropped, and a keepalive must
//! reach a peer whose window frames fill.

use serde::{Deserialize, Serialize};

use crate::PROTO_VERSION;
use crate::ctrl::{CtrlError, check_version};
use crate::event::MAX_EVENT_BYTES;
use crate::frame::MAX_FRAME_BYTES;
use crate::topic::{Subscription, Topic};

/// Window a client states unless it chooses another, bytes. Four of the largest frames (an
/// impulse response view, ≈ 13 kB) fit, so a frame never waits for the one before it on a
/// fast link, and on a starved one (2 Mbit/s) the standing delay is ≈ 0.26 s.
pub const DATA_WINDOW_DEFAULT: u32 = 64 * 1024;
/// Smallest window the daemon honours: above the largest frame a stream sends, so every
/// topic fits the window on its own. A frame larger than the window still goes, alone.
pub const DATA_WINDOW_MIN: u32 = 20 * 1024;
/// Largest window the daemon honours. With [`FRAME_CHARGE_MIN`] it bounds the frames in
/// flight per peer, which sizes the daemon's send queue so it never refuses a credited one.
pub const DATA_WINDOW_MAX: u32 = 256 * 1024;
/// Least a frame costs of the window, bytes: a frame message of fewer bytes (a small delta)
/// is charged this much, on both ends, so a window never holds more than
/// `window ÷ FRAME_CHARGE_MIN` frames.
pub const FRAME_CHARGE_MIN: u32 = 64;
/// Events, keepalives and notices queued per peer, unacknowledged. Past it a peer's events
/// stop, and once it has room again it is sent `resync_required` before anything else.
pub const EVENT_BOUND: u32 = 256;
/// Bytes of events, keepalives and notices queued per peer, unacknowledged, beside
/// [`EVENT_BOUND`] and with the same outcome past it: a few of the largest events, so a slow
/// connection holds megabytes, never [`EVENT_BOUND`] times the largest event.
pub const EVENT_BYTES_BOUND: usize = 4 * crate::event::MAX_EVENT_BYTES;
/// First part of a notice: `[flow][msgpack notice]`.
pub const FLOW_TOPIC: &[u8] = b"flow";
/// Largest data request accepted, bytes. A request names at most one topic (at most
/// [`crate::topic::MAX_TOPIC_BYTES`]), so every legal one is a small fraction of this.
pub const MAX_DATA_REQUEST_BYTES: usize = 4096;
/// Largest part the daemon sends on a data connection, bytes: a frame's body (at most
/// [`MAX_FRAME_BYTES`] with every part) or an event's (at most [`MAX_EVENT_BYTES`]).
pub const MAX_DATA_PART_BYTES: usize = if MAX_FRAME_BYTES > MAX_EVENT_BYTES {
    MAX_FRAME_BYTES
} else {
    MAX_EVENT_BYTES
};
/// What a receiving socket's part bound allows beyond the largest legal part, bytes: room
/// for the transport's own framing of a part (CURVE seals each one in a box a few dozen
/// bytes larger), and on the daemon's ctrl socket for a request a little over
/// [`crate::MAX_CTRL_BYTES`] to still be read and answered `too_large`.
pub const TRANSPORT_SLACK_BYTES: usize = 64 << 10;

/// What a frame message of `bytes` (every part) costs of the window.
pub fn frame_charge(bytes: usize) -> u32 {
    u32::try_from(bytes)
        .unwrap_or(u32::MAX)
        .max(FRAME_CHARGE_MIN)
}

/// Whether a data-socket message whose first part is `topic` travels outside the window
/// (an event, a keepalive, a notice) rather than as a frame.
pub fn outside_window(topic: &[u8]) -> bool {
    topic == FLOW_TOPIC || matches!(Topic::parse(topic), Ok(Topic::Evt | Topic::Ka))
}

/// A message from a client on its data DEALER.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataRequest {
    /// Protocol version.
    pub v: u16,
    /// What it says.
    pub msg: DataUp,
}

impl DataRequest {
    /// `msg` at this build's version.
    pub fn new(msg: DataUp) -> Self {
        Self {
            v: PROTO_VERSION,
            msg,
        }
    }
}

/// What a client tells the daemon on its data DEALER.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DataUp {
    /// The window this connection grants, bytes (clamped to [`DATA_WINDOW_MIN`] …
    /// [`DATA_WINDOW_MAX`]); [`DATA_WINDOW_DEFAULT`] until stated.
    Window {
        /// Bytes.
        bytes: u32,
    },
    /// Receive the topics under `sub`; the newest frame of each goes to this connection at
    /// once, as a keyframe. Subscribing again to a subscription held changes nothing.
    Subscribe {
        /// Subscription.
        sub: Subscription,
    },
    /// Stop receiving `sub`.
    Unsubscribe {
        /// Subscription.
        sub: Subscription,
    },
    /// The next frame of `topic` to this connection goes as a keyframe (a delta chain
    /// broke); one request per topic per 250 ms is honoured.
    Keyframe {
        /// Topic.
        topic: Topic,
    },
    /// Read since the last credit: frame bytes (each frame at least
    /// [`FRAME_CHARGE_MIN`]) and messages outside the window.
    Credit {
        /// Frame bytes.
        bytes: u32,
        /// Events, keepalives and notices.
        events: u32,
    },
}

/// What the daemon tells one connection on `flow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowNotice {
    /// Events were dropped past [`EVENT_BOUND`]: take a new `state.snapshot`.
    ResyncRequired,
    /// The daemon holds no state for this connection (it was dropped as stalled): state the
    /// window and every subscription again.
    Rejoin,
    /// The rig's network was turned off on the rig (`server.network`): this connection
    /// closes next. Sent to network connections only, so an app can say so instead of
    /// "connection lost".
    NetworkOff,
    /// The daemon holds no state for this connection and serves it nothing, for `reason`;
    /// it weighs the connection again at its next `window`. Sent once per refused
    /// connection, so a client that hears nothing on its data connection can say why.
    Refused {
        /// Why.
        reason: DataRefusal,
    },
}

/// Why the daemon refused a data connection ([`FlowNotice::Refused`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DataRefusal {
    /// The connection's network key already holds `limit` data connections, every one heard
    /// from within the last few seconds: a live one is never pushed out for a new one.
    TooManyConnections {
        /// Data connections one key holds at most.
        limit: u8,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoticeBody {
    v: u16,
    msg: FlowNotice,
}

/// Encode a data request.
pub fn encode_data_request(r: &DataRequest) -> Result<Vec<u8>, CtrlError> {
    rmp_serde::to_vec_named(r).map_err(|e| CtrlError::Encode(e.to_string()))
}

/// Decode a data request; the version is checked before the body.
pub fn decode_data_request(b: &[u8]) -> Result<DataRequest, CtrlError> {
    if b.len() > MAX_DATA_REQUEST_BYTES {
        return Err(CtrlError::TooLarge {
            bytes: b.len(),
            id: None,
        });
    }
    check_version(b)?;
    rmp_serde::from_slice(b).map_err(|e| CtrlError::Malformed(e.to_string()))
}

/// A notice as its two parts, `[flow][body]`.
pub fn encode_notice(n: FlowNotice) -> Result<Vec<Vec<u8>>, CtrlError> {
    let body = rmp_serde::to_vec_named(&NoticeBody {
        v: PROTO_VERSION,
        msg: n,
    })
    .map_err(|e| CtrlError::Encode(e.to_string()))?;
    Ok(vec![FLOW_TOPIC.to_vec(), body])
}

/// Decode a notice's body (the part after `flow`).
pub fn decode_notice(body: &[u8]) -> Result<FlowNotice, CtrlError> {
    check_version(body)?;
    let b: NoticeBody =
        rmp_serde::from_slice(body).map_err(|e| CtrlError::Malformed(e.to_string()))?;
    Ok(b.msg)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::topic::Stream;
    use crate::units::MeasId;

    /// The largest request a client can state (a subscription to the longest topic) fits
    /// the bound with room to spare, and one over it is refused before it is decoded.
    #[test]
    fn every_request_fits_the_request_bound() {
        let mut largest = 0;
        for stream in Stream::ALL {
            let topic = Topic::Data {
                meas: MeasId(u32::MAX),
                stream,
            };
            for msg in [
                DataUp::Subscribe {
                    sub: Subscription::Topic(topic),
                },
                DataUp::Unsubscribe {
                    sub: Subscription::Topic(topic),
                },
                DataUp::Keyframe { topic },
                DataUp::Credit {
                    bytes: u32::MAX,
                    events: u32::MAX,
                },
            ] {
                let b = encode_data_request(&DataRequest::new(msg)).unwrap();
                largest = largest.max(b.len());
            }
        }
        assert!(largest * 8 < MAX_DATA_REQUEST_BYTES, "{largest} B");
        let mut big = encode_data_request(&DataRequest::new(DataUp::Window { bytes: 1 })).unwrap();
        big.resize(MAX_DATA_REQUEST_BYTES + 1, 0);
        assert!(matches!(
            decode_data_request(&big),
            Err(CtrlError::TooLarge { .. })
        ));
    }

    #[test]
    fn requests_round_trip() {
        let t = Topic::Data {
            meas: MeasId(3),
            stream: Stream::Tf,
        };
        for msg in [
            DataUp::Window { bytes: 65_536 },
            DataUp::Subscribe {
                sub: Subscription::Meas(MeasId(12)),
            },
            DataUp::Unsubscribe {
                sub: Subscription::AllData,
            },
            DataUp::Subscribe {
                sub: Subscription::Topic(Topic::Evt),
            },
            DataUp::Keyframe { topic: t },
            DataUp::Credit {
                bytes: 9_000,
                events: 3,
            },
        ] {
            let r = DataRequest::new(msg);
            let b = encode_data_request(&r).unwrap();
            assert_eq!(decode_data_request(&b).unwrap(), r);
        }
        let mut old = DataRequest::new(DataUp::Window { bytes: 1 });
        old.v = PROTO_VERSION - 1;
        let b = encode_data_request(&old).unwrap();
        assert!(matches!(
            decode_data_request(&b),
            Err(CtrlError::VersionMismatch { .. })
        ));
        for n in [
            FlowNotice::ResyncRequired,
            FlowNotice::Rejoin,
            FlowNotice::NetworkOff,
            FlowNotice::Refused {
                reason: DataRefusal::TooManyConnections { limit: 8 },
            },
        ] {
            let p = encode_notice(n).unwrap();
            assert_eq!(p[0], FLOW_TOPIC);
            assert_eq!(decode_notice(&p[1]).unwrap(), n);
        }
    }

    /// A refusal reason is decoded as strictly as the notice around it: a field it does
    /// not have, a `limit` that is not a byte (a bool, 256) and a `kind` that is not text
    /// are refused, as the Python decoder refuses them.
    #[test]
    fn a_refusal_reason_with_anything_else_is_refused() {
        #[derive(Serialize)]
        struct Body<L, K> {
            v: u16,
            msg: Msg<L, K>,
        }
        #[derive(Serialize)]
        struct Msg<L, K> {
            #[serde(rename = "type")]
            t: &'static str,
            reason: Reason<L, K>,
        }
        #[derive(Serialize)]
        struct Reason<L, K> {
            kind: K,
            limit: L,
            #[serde(skip_serializing_if = "Option::is_none")]
            x: Option<u8>,
        }
        fn body<L: Serialize, K: Serialize>(kind: K, limit: L, x: Option<u8>) -> Vec<u8> {
            rmp_serde::to_vec_named(&Body {
                v: PROTO_VERSION,
                msg: Msg {
                    t: "refused",
                    reason: Reason { kind, limit, x },
                },
            })
            .unwrap()
        }
        let kind = "too_many_connections";
        assert_eq!(
            decode_notice(&body(kind, 8u8, None)).unwrap(),
            FlowNotice::Refused {
                reason: DataRefusal::TooManyConnections { limit: 8 }
            }
        );
        for bad in [
            body(kind, 8u8, Some(1)),
            body(kind, true, None),
            body(kind, 256u16, None),
            body([kind], 8u8, None),
        ] {
            assert!(
                matches!(decode_notice(&bad), Err(CtrlError::Malformed(_))),
                "{:?}",
                decode_notice(&bad)
            );
        }
    }

    #[test]
    fn charges_and_classes() {
        assert_eq!(frame_charge(10), FRAME_CHARGE_MIN);
        assert_eq!(frame_charge(13_000), 13_000);
        assert!(outside_window(b"evt"));
        assert!(outside_window(b"ka"));
        assert!(outside_window(FLOW_TOPIC));
        assert!(!outside_window(b"d/1/tf"));
        assert!(!outside_window(b"stream/levels"));
    }
}
