//! Async client for the ac2 daemon: connect, call, subscribe, mirrored state.
//!
//! - [`Client::connect`] opens the ctrl DEALER and two data SUBs (one for `evt` + `ka`, one for
//!   measurement frames), says `hello` and refuses another protocol version.
//! - [`Client::call`] sends a typed [`ac2_proto::Command`] with a fresh request id, waits with
//!   a deadline and resends the *same* id on timeout (the daemon deduplicates ids, so a
//!   retry of an acting command never executes twice; a read's runs again). An edit names
//!   the entity's token it was made on in the command itself (`base`).
//!   A file operation (`file.save`, `file.download_begin`, …), which the daemon answers
//!   when its disk work is done, is waited for as long as the daemon is alive instead
//!   ([`Client::call_waiting`]).
//! - The mirror ([`Client::view`], [`Client::watch`]) follows the Q5 sync procedure: see
//!   [`mirror`].
//! - [`Client::subscribe`] / [`Client::latest`] give the newest frame per topic by draining the
//!   data socket, with frame age and STALE; [`Client::grid`] caches `grid.get`.
//! - [`Client::acquire_lease`] returns a [`StimulusLease`] refreshed in the background and
//!   released on drop.
//!
//! libzmq sockets are confined to one I/O thread per client (and the data DEALER behind a
//! mutex, drained by its consumer, which so paces what the daemon sends it).
#![deny(unsafe_code)]

mod body;
mod client;
pub mod data;
pub mod endpoint;
mod error;
mod io;
pub mod keys;
mod lease;
pub mod mirror;
mod refusal;
pub mod sessions;
mod snapshot;
pub mod spl_log;

pub use body::body_name;
pub use client::{Client, ClientConfig, DEAD_AFTER, Retry, SentCall};
pub use data::{Arrival, Latest, TopicFrame, frame_age};
pub use endpoint::{Endpoints, RemoteAddr};
pub use error::{Asked, ClientError, code_name};
pub use keys::{KeyDir, PinStatus, fingerprint};
pub use lease::{LeaseLost, OnDrop, StimulusLease};
pub use mirror::{MirrorView, Phase};
