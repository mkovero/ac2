//! Small helpers: clocks, randomness, typed errors.

use std::time::{SystemTime, UNIX_EPOCH};

use ac2_proto::model::{RemoteInput, output_source, output_source_name};
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError};

/// Why a file could not be written, short where the operator's remedy is the same whatever
/// the path: a full disk reads `disk full`, not `No space left on device (os error 28)`.
pub(crate) fn io_reason(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::StorageFull => "disk full".into(),
        ErrorKind::QuotaExceeded => "disk quota exceeded".into(),
        ErrorKind::ReadOnlyFilesystem => "read-only file system".into(),
        ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}

/// Daemon wall clock, Unix nanoseconds.
pub(crate) fn wall_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // The OS RNG failing means the platform is unusable for key material anyway; fall back
    // to a time-derived value so ids stay distinct (tokens are never derived from this path
    // silently: it is logged).
    if let Err(e) = getrandom::fill(&mut b) {
        tracing::error!("OS random source failed ({e}); using a clock-derived value");
        let t = wall_ns().to_le_bytes();
        for (i, v) in b.iter_mut().enumerate() {
            *v = t[i % t.len()] ^ (i as u8).wrapping_mul(151);
        }
    }
    b
}

/// A random u64 (incarnation, seeds).
pub(crate) fn random_u64() -> u64 {
    u64::from_le_bytes(random_bytes::<8>())
}

/// A random u128 (lease tokens).
pub(crate) fn random_u128() -> u128 {
    u128::from_le_bytes(random_bytes::<16>())
}

/// A typed protocol error.
pub(crate) fn perr(code: ErrorCode, msg: impl Into<String>) -> ProtoError {
    ProtoError {
        code,
        msg: msg.into(),
        detail: None,
    }
}

/// [`ErrorCode::Invalid`]: the arguments are wrong.
pub(crate) fn invalid(msg: impl Into<String>) -> ProtoError {
    perr(ErrorCode::Invalid, msg)
}

/// [`ErrorCode::Refused`]: the daemon will not do it as things stand.
pub(crate) fn refused(msg: impl Into<String>) -> ProtoError {
    perr(ErrorCode::Refused, msg)
}

/// [`ErrorCode::NotFound`]: the entity named does not exist.
pub(crate) fn missing(msg: impl Into<String>) -> ProtoError {
    perr(ErrorCode::NotFound, msg)
}

/// [`ErrorCode::Internal`]: the daemon's own fault.
pub(crate) fn internal(msg: impl Into<String>) -> ProtoError {
    perr(ErrorCode::Internal, msg)
}

/// A typed protocol error with detail.
pub(crate) fn perr_detail(
    code: ErrorCode,
    msg: impl Into<String>,
    detail: ErrorDetail,
) -> ProtoError {
    ProtoError {
        code,
        msg: msg.into(),
        detail: Some(detail),
    }
}

/// Lower-case hex of `b`.
pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A run's or a generator's outputs (zero-based): at least one, none twice, each an output
/// of the open stream (`opened` outputs; `None` with no stream open: any may be stored).
pub(crate) fn check_outputs(outputs: &[u16], opened: Option<u16>) -> Result<(), ProtoError> {
    if outputs.is_empty() {
        return Err(invalid("no output channels"));
    }
    for (i, &o) in outputs.iter().enumerate() {
        let name = output_source_name(o);
        if outputs[..i].contains(&o) {
            return Err(invalid(format!("{name} listed twice")));
        }
        if opened.is_some_and(|n| o >= n) {
            return Err(invalid(format!("{name} is not an output of the stream")));
        }
    }
    Ok(())
}

/// Another rig's input as a recording's channel and a run across the rigs name it:
/// `pupu In 1`; an output that rig opened as a source by its output, `pupu out 5`.
pub(crate) fn remote_label(r: &RemoteInput) -> String {
    match output_source(r.channel) {
        Some(n) => format!("{} {}", r.rig_name, output_source_name(n)),
        None => format!("{} In {}", r.rig_name, r.channel + 1),
    }
}

#[cfg(test)]
mod io_reason_tests {
    use super::io_reason;
    use std::io::{Error, ErrorKind};

    #[test]
    fn a_full_disk_reads_disk_full() {
        assert_eq!(io_reason(&Error::from(ErrorKind::StorageFull)), "disk full");
        #[cfg(target_os = "linux")]
        assert_eq!(io_reason(&Error::from_raw_os_error(28)), "disk full");
        assert_eq!(
            io_reason(&Error::from(ErrorKind::ReadOnlyFilesystem)),
            "read-only file system"
        );
        assert_eq!(io_reason(&Error::other("odd")), "odd");
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use ac2_proto::model::OUT_BASE;
    use ac2_proto::units::RigId;

    #[test]
    fn outputs_are_refused_by_the_number_the_operator_reads() {
        let e = |o: &[u16], n| check_outputs(o, n).expect_err("refused").msg;
        assert_eq!(e(&[], None), "no output channels");
        assert_eq!(e(&[4, 4], None), "out 5 listed twice");
        assert_eq!(e(&[0, 4], Some(4)), "out 5 is not an output of the stream");
        assert!(check_outputs(&[0, 4], Some(5)).is_ok());
        assert!(check_outputs(&[40], None).is_ok());
    }

    #[test]
    fn another_rigs_output_source_is_named_by_its_output() {
        let label = |channel| {
            remote_label(&RemoteInput {
                slot: 0,
                rig: RigId(2),
                rig_name: "pupu".into(),
                channel,
            })
        };
        assert_eq!(label(OUT_BASE + 4), "pupu out 5");
        assert_eq!(label(4), "pupu In 5");
    }
}
