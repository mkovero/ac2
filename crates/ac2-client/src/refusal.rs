//! The daemon's refusal of this client's data connections (`refused` notice).
//!
//! A refused connection is served nothing at all, so without the notice a client would only
//! see a wait run out and could not tell a refusal from an unreachable data port. The
//! refusal is held per connection until that connection is served anything (the daemon
//! weighs it again each time it states its window, and may admit it later), and every
//! wait that would otherwise run out on the missing traffic reports it instead.

use std::sync::atomic::{AtomicU16, Ordering};

use ac2_proto::DataRefusal;

use crate::error::ClientError;

/// The refusal of one data connection: 0 while none, else its code ([`code`]).
#[derive(Debug, Default)]
pub(crate) struct Refused(AtomicU16);

/// A refusal as one word, never 0: the connection's I/O and the waits read it from other
/// threads, and the reader of every message must not take a lock for it.
fn code(r: DataRefusal) -> u16 {
    match r {
        DataRefusal::TooManyConnections { limit } => 0x100 | u16::from(limit),
    }
}

impl Refused {
    /// The daemon refused this connection for `r`.
    pub(crate) fn set(&self, r: DataRefusal) {
        self.0.store(code(r), Ordering::Release);
    }

    /// The daemon served this connection something: it is admitted.
    pub(crate) fn clear(&self) {
        self.0.store(0, Ordering::Release);
    }

    /// The refusal standing, if any.
    pub(crate) fn get(&self) -> Option<DataRefusal> {
        match self.0.load(Ordering::Acquire) {
            0 => None,
            v => Some(DataRefusal::TooManyConnections {
                limit: u8::try_from(v & 0xff).unwrap_or(u8::MAX),
            }),
        }
    }
}

/// The refusals of a client's two data connections.
#[derive(Debug, Default)]
pub(crate) struct DataRefusals {
    /// The connection events and keepalives come on (read by the I/O thread).
    pub(crate) sync: Refused,
    /// The connection frames come on (read by each drain).
    pub(crate) data: Refused,
}

impl From<DataRefusal> for ClientError {
    fn from(r: DataRefusal) -> Self {
        match r {
            DataRefusal::TooManyConnections { limit } => Self::DataRefused { limit },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_until_served() {
        let r = Refused::default();
        assert_eq!(r.get(), None);
        for limit in [0, 8, u8::MAX] {
            let why = DataRefusal::TooManyConnections { limit };
            r.set(why);
            assert_eq!(r.get(), Some(why));
            r.clear();
            assert_eq!(r.get(), None);
        }
        assert!(matches!(
            ClientError::from(DataRefusal::TooManyConnections { limit: 8 }),
            ClientError::DataRefused { limit: 8 }
        ));
    }
    /// Refused, then served: the refusal is over at the next question, though no consumer
    /// drained in between, and the frame read to find that out reaches the next drain.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_refusal_ends_when_traffic_comes_without_a_drain() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use ac2_proto::frame::FrameData;
        use ac2_proto::units::MeasId;
        use ac2_proto::{CodedFrame, FlowNotice, Subscription, encode_key, encode_notice, samples};
        use ac2_zmq::{Context, SocketType};

        use crate::data::{DataState, Latest};
        use crate::mirror::Mirror;

        let ctx = Context::new().unwrap();
        let router = ctx.socket(SocketType::Router).unwrap();
        router.bind("inproc://refused-then-served").unwrap();
        let sock = ctx.socket(SocketType::Dealer).unwrap();
        sock.set_routing_id(b"app").unwrap();
        let monitor = sock.monitor().unwrap();
        sock.connect("inproc://refused-then-served").unwrap();
        let refusals = Arc::<DataRefusals>::default();
        let mut d = DataState::new(
            sock,
            monitor,
            1 << 20,
            Arc::default(),
            true,
            refusals.clone(),
        )
        .unwrap();
        d.subscribe(Subscription::Meas(MeasId(1))).unwrap();
        while router
            .recv_timeout(Duration::from_millis(100))
            .unwrap()
            .is_some()
        {}
        let send = |body: Vec<Vec<u8>>| {
            let mut parts = vec![b"app".to_vec()];
            parts.extend(body);
            router.send(&parts).unwrap();
        };
        // Each message is in the DEALER's queue before it is looked for.
        let queued = |d: &DataState| {
            assert!(d.socket().wait_readable(Duration::from_secs(5)).unwrap());
        };
        let view = Mirror::new(true).view();
        let why = DataRefusal::TooManyConnections { limit: 8 };

        send(encode_notice(FlowNotice::Refused { reason: why }).unwrap());
        queued(&d);
        let e = d
            .drain(&view, Instant::now(), 0, &mut Latest::default())
            .unwrap_err();
        assert!(matches!(e, ClientError::DataRefused { limit: 8 }), "{e}");
        assert_eq!(refusals.data.get(), Some(why));
        assert_eq!(
            d.refusal(&view, Instant::now(), 0),
            Some(why),
            "nothing came"
        );

        let mut fr = samples::chains()
            .into_iter()
            .find(|(n, _)| *n == "tf")
            .unwrap()
            .1[0]
            .clone();
        if let FrameData::Tf(t) = &mut fr.data {
            t.meas = MeasId(1);
        }
        send(encode_key(&CodedFrame::from_frame(&fr).unwrap()).unwrap());
        queued(&d);
        assert_eq!(d.refusal(&view, Instant::now(), 0), None);
        assert_eq!(refusals.data.get(), None);
        let mut out = Latest::default();
        d.drain(&view, Instant::now(), 0, &mut out).unwrap();
        assert_eq!(out.arrivals.len(), 1, "the frame the question read");

        send(encode_notice(FlowNotice::Refused { reason: why }).unwrap());
        queued(&d);
        assert_eq!(
            d.refusal(&view, Instant::now(), 0),
            None,
            "not drained: unseen"
        );
        d.drain(&view, Instant::now(), 0, &mut Latest::default())
            .unwrap_err();
        send(vec![b"ka".to_vec()]);
        queued(&d);
        assert_eq!(
            d.refusal(&view, Instant::now(), 0),
            None,
            "a keepalive serves"
        );
    }
}
