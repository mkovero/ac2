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

impl DataRefusals {
    /// Either connection's refusal: a client missing either is not served in full.
    pub(crate) fn any(&self) -> Option<DataRefusal> {
        self.sync.get().or_else(|| self.data.get())
    }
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
        let r = DataRefusals::default();
        assert_eq!(r.any(), None);
        for limit in [0, 8, u8::MAX] {
            let why = DataRefusal::TooManyConnections { limit };
            r.data.set(why);
            assert_eq!(r.any(), Some(why));
            r.data.clear();
            assert_eq!(r.any(), None);
        }
        r.sync.set(DataRefusal::TooManyConnections { limit: 8 });
        assert!(matches!(
            ClientError::from(
                r.any()
                    .unwrap_or(DataRefusal::TooManyConnections { limit: 0 })
            ),
            ClientError::DataRefused { limit: 8 }
        ));
    }
}
