//! Client errors.

use ac2_proto::{CtrlError, ErrorCode, ErrorDetail, ProtoError};
use thiserror::Error;

/// How far a request got that no reply came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Nowhere: no connection took it within the wait, and it is not sent any more.
    NotSent,
    /// On its way, or there: a read, which leaves nothing done.
    Read,
    /// On its way, or there: it may have been done, or still be.
    Act,
}

impl Asked {
    fn no_answer(self, op: &str, attempts: u32) -> String {
        match self {
            Self::NotSent => format!("no connection to the daemon: `{op}` was not sent"),
            Self::Read => format!("daemon did not answer `{op}` ({attempts} attempts)"),
            Self::Act => {
                format!("daemon did not answer `{op}` ({attempts} attempts); it may still be done")
            }
        }
    }
}

/// Everything a client call can fail with.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The ZeroMQ layer failed (socket setup, bind, connect).
    #[error("transport: {0}")]
    Zmq(#[from] ac2_zmq::Error),
    /// No reply within the deadline after every retry of the same request id.
    #[error("{}", .asked.no_answer(.op, *.attempts))]
    Timeout {
        /// Command name.
        op: &'static str,
        /// Tries with the same request id.
        attempts: u32,
        /// How far the request got.
        asked: Asked,
    },
    /// A file operation was waited for while the daemon was alive, and it fell silent.
    #[error(
        "the daemon fell silent ({} s without a keepalive) before it answered `{op}`",
        .silent.as_secs()
    )]
    Silent {
        /// Command name.
        op: &'static str,
        /// How long nothing had come from the daemon.
        silent: std::time::Duration,
    },
    /// A file operation was waited for and no keepalive came from the daemon since it
    /// answered hello: its ctrl port is reachable, its data port (which carries them) may
    /// not be.
    #[error(
        "no keepalive came from the daemon in {} s since it answered hello, so `{op}` was \
         not waited for further: is its data port reachable?",
        .waited.as_secs()
    )]
    NoKeepalives {
        /// Command name.
        op: &'static str,
        /// How long the wait went on without one.
        waited: std::time::Duration,
    },
    /// The daemon refused one of this client's data connections: its network key already
    /// holds `limit` live ones there. A later attempt passes once one of them ends or has
    /// been quiet a few seconds.
    #[error(
        "the daemon refused this client's data connection: {limit} connections with this key \
         are already live there (the app and every other ac2 run of this user share the key); \
         close one or wait a few seconds, then try again"
    )]
    DataRefused {
        /// Data connections one key holds at most.
        limit: u8,
    },
    /// The daemon restarted while a file operation was waited for: the work it was doing
    /// went with it.
    #[error(
        "the daemon restarted before it answered `{op}`: look whether it was done, then ask \
         again"
    )]
    Restarted {
        /// Command name.
        op: &'static str,
    },
    /// The daemon speaks another protocol version. There is no fallback.
    #[error(
        "protocol version mismatch: daemon speaks {daemon}, this program speaks {client} \
         (they are different ac2 builds; restart or update the daemon, e.g. \
         `systemctl --user restart ac2d` after installing the new build)"
    )]
    VersionMismatch {
        /// Daemon version (0 when the daemon did not say).
        daemon: u16,
        /// This build's version.
        client: u16,
    },
    /// The daemon refused the command with a typed error.
    #[error("{}: {}", code_name(.0.code), .0.msg)]
    Daemon(ProtoError),
    /// A request could not be encoded.
    #[error("encode: {0}")]
    Encode(CtrlError),
    /// The reply body does not belong to the command.
    #[error("unexpected `{got}` reply to `{op}`")]
    UnexpectedReply {
        /// Command name.
        op: &'static str,
        /// Reply body name.
        got: &'static str,
    },
    /// `grid.get` answered with a grid whose id differs from the one asked for.
    #[error("grid.get({asked:016x}) returned grid {got:016x}")]
    GridMismatch {
        /// Requested id.
        asked: u64,
        /// Id of the returned definition.
        got: u64,
    },
    /// The client's I/O thread has stopped.
    #[error("client is closed")]
    Closed,
    /// A local socket's directory is not closed to other users (a socket there could be
    /// anyone's, answering in the daemon's place), or its path is too long for the socket
    /// address.
    #[error("{0}")]
    SocketDir(ac2_paths::socket_dir::SocketDirError),
    /// Remote mode without a pairing for the host: no client key pair yet, or no pinned
    /// daemon key for it.
    #[error(
        "not paired with {host}: {missing}; run `ac2 auth pair {host} --server-key <the key \
         ac2d logs at startup>` (or pair in the app's connect dialog), then authorize this \
         client on the daemon host"
    )]
    NotPaired {
        /// The host as given.
        host: String,
        /// What is missing, with its file.
        missing: String,
    },
    /// Key material is missing or malformed.
    #[error("keys: {0}")]
    Keys(String),
    /// A session archive could not be packed, checked or read.
    #[error("{0}")]
    Archive(ac2_archive::ArchiveError),
    /// A state snapshot sent as a transfer did not arrive whole or did not decode.
    #[error("state snapshot transfer: {0}")]
    Snapshot(String),
    /// A local file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// File.
        path: std::path::PathBuf,
        /// Cause.
        source: std::io::Error,
    },
    /// The daemon refused this client's key: CURVE passed, but its `authorized_clients`
    /// does not list the key, so it answers nothing until the key is authorized there,
    /// which applies to the next try at once.
    #[error(
        "the daemon has not authorized this client (fingerprint {fingerprint}): on the daemon \
         host, run `ac2 auth add <name> --refused {fingerprint} --role viewer` (or give the key \
         '{key}'; `--role operator` to drive the rig), then try again"
    )]
    NotAuthorized {
        /// This client's key fingerprint, as the daemon logs the refused key.
        fingerprint: String,
        /// This client's public key (Z85), the line's second word.
        key: String,
    },
    /// An argument was invalid before anything was sent.
    #[error("invalid: {0}")]
    Invalid(String),
    /// The request is over the ctrl message limit: not sent, as the daemon would refuse it.
    /// A file goes up in chunks instead (`sessions::upload_file`).
    #[error(
        "`{op}` is {bytes} bytes, over the {max}-byte ctrl message limit: not sent",
        max = ac2_proto::MAX_CTRL_BYTES
    )]
    TooLarge {
        /// Command name.
        op: &'static str,
        /// Encoded size, bytes.
        bytes: usize,
    },
}

impl ClientError {
    /// The daemon's error code, when the daemon refused the command.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Daemon(e) => Some(e.code),
            Self::VersionMismatch { .. } => Some(ErrorCode::VersionMismatch),
            _ => None,
        }
    }

    /// Whether the daemon refused the command because it is still restoring its session.
    pub fn is_restoring(&self) -> bool {
        matches!(self, Self::Daemon(e) if e.detail == Some(ErrorDetail::Restoring))
    }
}

/// Wire name of an error code (`lease_required`, …).
pub fn code_name(c: ErrorCode) -> &'static str {
    match c {
        ErrorCode::Invalid => "invalid",
        ErrorCode::NotFound => "not_found",
        ErrorCode::Conflict => "conflict",
        ErrorCode::LeaseRequired => "lease_required",
        ErrorCode::Refused => "refused",
        ErrorCode::ResyncRequired => "resync_required",
        ErrorCode::Unsupported => "unsupported",
        ErrorCode::Internal => "internal",
        ErrorCode::VersionMismatch => "version_mismatch",
        ErrorCode::TooLarge => "too_large",
    }
}
