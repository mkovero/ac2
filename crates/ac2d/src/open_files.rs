//! The process's limit of open files, raised at its start.
//!
//! Every connection takes one, and anyone who reaches the network port can open one without a
//! key. At the usual soft limit, 1024 on Linux and 256 on macOS, enough of them leave none
//! to save a session with. The soft limit is that low for programs that use `select`; this
//! one does not, and the hard limit is what the system lets it have.

/// Open files asked for: macOS takes no more than this (`OPEN_MAX`), and it is more than a
/// machine can hold open for the 5 s a connection may stay silent without a flood of over
/// 2000 a second.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const WANTED: libc::rlim_t = 10_240;

/// Raises the soft limit to [`WANTED`], or to the hard limit where that is lower. A limit
/// that stays as it was is logged, not an error: the daemon works with it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn raise_open_files() {
    let mut l = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `l` is a valid, writable rlimit; the call writes only within it.
    #[allow(unsafe_code)]
    let read = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut l) };
    let had = l.rlim_cur;
    let want = WANTED.min(l.rlim_max);
    if read == 0 && had >= want {
        return;
    }
    l.rlim_cur = want;
    // SAFETY: `l` is a valid rlimit, only read by the call.
    #[allow(unsafe_code)]
    let set = read == 0 && unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const l) } == 0;
    if set {
        tracing::debug!("open files: up to {want} (was {had})");
    } else {
        let e = std::io::Error::last_os_error();
        tracing::warn!("the limit of {had} open files could not be raised: {e}");
    }
}

/// Windows has no such limit to raise.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn raise_open_files() {}
